use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::platform::AppPaths;

/// 默认配置只提供一个内置 `DIRECT` 节点，确保首次启动无需订阅即可运行。
const DEFAULT_MIHOMO_CONFIG: &str = include_str!("../config/mihomo/default.yaml");

fn default_mihomo_version() -> String {
    // 版本由构建脚本从随包内核 manifest 注入，避免在运行时代码中重复维护。
    env!("PURE_CLASH_DEFAULT_MIHOMO_VERSION").to_owned()
}

/// 规范化用户指定的界面字体名：去首尾空白，空串或含控制字符时视为回退系统默认。
pub(crate) fn normalize_font_family(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

/// 系统代理默认绕过列表：按目标平台原生语法覆盖回环与常见私网网段，
/// Windows 使用 WinINet 通配符与 `<local>`，Linux 使用 GIO/KDE 原生支持的 CIDR 与 `::1`。
pub(crate) fn default_system_proxy_bypass() -> Vec<String> {
    let defaults: &[&str] = if cfg!(target_os = "windows") {
        &[
            "localhost",
            "127.*",
            "10.*",
            "172.16.*",
            "172.17.*",
            "172.18.*",
            "172.19.*",
            "172.20.*",
            "172.21.*",
            "172.22.*",
            "172.23.*",
            "172.24.*",
            "172.25.*",
            "172.26.*",
            "172.27.*",
            "172.28.*",
            "172.29.*",
            "172.30.*",
            "172.31.*",
            "192.168.*",
            "<local>",
        ]
    } else {
        &[
            "localhost",
            "127.0.0.0/8",
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "::1",
        ]
    };
    defaults.iter().map(|entry| (*entry).to_owned()).collect()
}

/// TUN 路由排除的一键常用局域网 CIDR 预设（RFC 1918 私网 + IPv6 ULA），
/// 默认列表仍保持空以不改变既有 TUN 路由行为，由用户按需显式填入。
pub(crate) const COMMON_LAN_TUN_EXCLUDES: [&str; 4] =
    ["192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12", "fc00::/7"];

/// TUN 路由排除输入解析错误；由界面层按当前语言转换为可读提示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TunExcludeParseError {
    Empty,
    InvalidCidr(String),
}

/// 解析用户输入的 TUN 路由排除条目（对应 Mihomo `tun.route-exclude-address`）。
///
/// 支持分号、逗号或空白分隔一次输入多项；合法 CIDR 规范化保留，裸 IPv4/IPv6 自动补全
/// `/32` 或 `/128` 以满足 Mihomo `netip.ParsePrefix` 要求，域名及其他非法输入直接拒绝。
pub(crate) fn parse_tun_route_exclude_entries(
    raw: &str,
) -> std::result::Result<Vec<String>, TunExcludeParseError> {
    use std::net::IpAddr;

    let mut entries = Vec::new();
    for token in raw.split(|ch: char| ch == ';' || ch == ',' || ch.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = if let Some((ip_str, prefix_str)) = trimmed.split_once('/') {
            let ip: IpAddr = ip_str
                .parse()
                .map_err(|_| TunExcludeParseError::InvalidCidr(trimmed.to_owned()))?;
            let max_prefix = match ip {
                IpAddr::V4(_) => 32,
                IpAddr::V6(_) => 128,
            };
            let prefix: u8 = prefix_str
                .parse()
                .ok()
                .filter(|&bits| bits <= max_prefix)
                .ok_or_else(|| TunExcludeParseError::InvalidCidr(trimmed.to_owned()))?;
            format!("{ip}/{prefix}")
        } else {
            let ip: IpAddr = trimmed
                .parse()
                .map_err(|_| TunExcludeParseError::InvalidCidr(trimmed.to_owned()))?;
            let prefix = match ip {
                IpAddr::V4(_) => 32,
                IpAddr::V6(_) => 128,
            };
            format!("{ip}/{prefix}")
        };
        if !entries
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&normalized))
        {
            entries.push(normalized);
        }
    }
    if entries.is_empty() {
        return Err(TunExcludeParseError::Empty);
    }
    Ok(entries)
}

/// 系统代理绕过输入解析错误；由界面层按当前语言转换为可读提示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BypassParseError {
    Empty,
    TooLong(String),
    InvalidChars(String),
}

/// 解析用户输入的系统代理绕过条目：支持按分号、逗号或空白一次添加多项，
/// 拒绝控制字符、引号与反斜杠，避免破坏 Windows 注册表或 Linux GSettings/KDE 语法。
pub(crate) fn parse_system_proxy_bypass_entries(
    raw: &str,
) -> std::result::Result<Vec<String>, BypassParseError> {
    let mut entries = Vec::new();
    for token in raw.split(|ch: char| ch == ';' || ch == ',' || ch.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > 255 {
            return Err(BypassParseError::TooLong(trimmed.to_owned()));
        }
        if trimmed
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\'' | '"' | '\\'))
        {
            return Err(BypassParseError::InvalidChars(trimmed.to_owned()));
        }
        if !entries
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            entries.push(trimmed.to_owned());
        }
    }
    if entries.is_empty() {
        return Err(BypassParseError::Empty);
    }
    Ok(entries)
}

/// 应用支持的界面语言；JSON 使用稳定的 BCP-47 风格标识保存。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Language {
    /// 简体中文，也是首次启动时的默认语言。
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    /// 美式英文。
    #[serde(rename = "en-US")]
    English,
}

impl Language {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Chinese => "zh-CN",
            Self::English => "en-US",
        }
    }

    pub(crate) fn toggled(self) -> Self {
        match self {
            Self::Chinese => Self::English,
            Self::English => Self::Chinese,
        }
    }
}

/// 应用支持的界面主题预设；每套预设均配对提供浅色与深色两份配色。
///
/// 未知值反序列化时自动回退为 `Default`，避免版本回退或手工编辑导致配置加载失败。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ThemePreset {
    /// 圣诞主题（暖雪浅色 / 夜杉深色）。
    Christmas,
    /// 新春主题（宣纸朱砂浅色 / 宫灯绛夜深色）。
    Spring,
    /// 默认原生配色；放在末尾以承接 `#[serde(other)]` 未知预设回退。
    #[default]
    #[serde(other)]
    Default,
}

/// 应用支持的明暗模式，JSON 中使用小写字符串保存。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Theme {
    /// 深色主题。
    Dark,
    /// 浅色主题，也是首次启动时的默认值。
    #[default]
    Light,
}

impl Theme {
    pub(crate) fn is_dark(self) -> bool {
        self == Self::Dark
    }

    pub(crate) fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// TUN 虚拟网卡使用的协议栈；JSON 与 Mihomo YAML 均以小写名称保存，默认使用 `mips`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TunStack {
    /// Mihomo 自研 IP 协议栈，v1.19.32 起为上游内核默认值。
    #[default]
    Mips,
    /// 系统协议栈处理 TCP、gVisor 处理 UDP。
    Mixed,
    /// 使用操作系统原生协议栈。
    System,
    /// 使用用户态 gVisor 协议栈。
    Gvisor,
}

impl TunStack {
    pub(crate) fn all() -> [Self; 4] {
        [Self::Mips, Self::Mixed, Self::System, Self::Gvisor]
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Mips => "mips",
            Self::Mixed => "mixed",
            Self::System => "system",
            Self::Gvisor => "gvisor",
        }
    }

    /// 忽略大小写解析 Mihomo 配置中的 `tun.stack`；未知值返回 None。
    pub(crate) fn from_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mips" => Some(Self::Mips),
            "mixed" => Some(Self::Mixed),
            "system" => Some(Self::System),
            "gvisor" => Some(Self::Gvisor),
            _ => None,
        }
    }
}

/// 用户自定义的入站监听项。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CustomListener {
    /// 唯一标识，避免编辑时按索引漂移。
    pub(crate) id: String,
    /// 监听名称（如 `http-in`, `socks-in`）。
    pub(crate) name: String,
    /// 监听类型：`mixed`、`http`、`socks`。
    #[serde(rename = "type")]
    pub(crate) listener_type: String,
    /// 监听端口（1024~65535）。
    pub(crate) port: u16,
    /// 是否允许局域网接入；false 绑定 `127.0.0.1`（默认，兼容旧配置），true 绑定 `0.0.0.0`。
    #[serde(default)]
    pub(crate) allow_lan: bool,
    /// 规则路由模式：如 `rule`、`global`、`direct`；None 则使用全局模式。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) rule: Option<String>,
    /// 指定出口代理或策略组（如 `DIRECT`、`GLOBAL`）；可选。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) proxy: Option<String>,
}

impl CustomListener {
    /// 返回写入 Mihomo `listeners[].listen` 的显式绑定地址；Mihomo 省略此字段会默认 `0.0.0.0`。
    pub(crate) fn listen_addr(&self) -> &'static str {
        if self.allow_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        }
    }
}

/// 订阅/导入配置的元数据；YAML 内容按 id 存放在 config/profiles/ 目录。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProfileMeta {
    /// 随机生成的安全文件名；不使用用户输入，避免路径穿越。
    pub(crate) id: String,
    /// 界面显示名称。
    pub(crate) name: String,
    /// 订阅地址；本地导入的配置为 None。
    pub(crate) url: Option<String>,
    /// 添加时间（UNIX 秒）。
    pub(crate) added_at: u64,
    /// 最近一次内容更新时间（UNIX 秒）。
    pub(crate) updated_at: u64,
    /// 自动更新间隔（分钟）；0 表示不自动更新（默认，兼容旧配置）。
    #[serde(default)]
    pub(crate) update_interval_minutes: u64,
    /// 最近一次自动更新尝试（UNIX 秒，无论成败）；失败也记录以顺延到期，
    /// 避免失败订阅每分钟到期被反复重试。
    #[serde(default)]
    pub(crate) last_auto_attempt_at: u64,
}

/// Pure Clash 主配置；新增字段必须提供默认值以兼容旧版配置文件。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AppConfig {
    /// 启动时使用的 Mihomo 内核版本，默认取随包内核 manifest 的版本。
    #[serde(default = "default_mihomo_version")]
    pub(crate) mihomo_version: String,
    /// 上次启动版本所携带的内核版本，用于区分“跟随随包版本”和未来的手动选择。
    /// 旧配置缺少该字段时为 None，首次读取后会补写当前随包版本。
    #[serde(default)]
    pub(crate) bundled_mihomo_version: Option<String>,
    /// 界面明暗模式，可选值为 `dark` 或 `light`，默认为 `light`。
    pub(crate) theme: Theme,
    /// 界面主题预设，每套预设自带深浅两份配色，默认为 `default`。
    #[serde(default)]
    pub(crate) theme_preset: ThemePreset,
    /// 界面语言，可选值为 `zh-CN` 或 `en-US`，默认为 `zh-CN`。
    pub(crate) language: Language,
    /// 自定义界面字体家族名；`None` 表示自动跟随平台默认无衬线字体。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) font_family: Option<String>,
    /// 强制为每条连接匹配发起进程（注入 `find-process-mode: always`）；
    /// 关闭时不注入，使用内核默认行为。开关以此文件为唯一事实来源。
    pub(crate) find_process_always: bool,
    /// TUN 虚拟网卡协议栈；以此文件为唯一事实来源，默认 `mips`，开启 TUN 时写入运行时配置。
    pub(crate) tun_stack: TunStack,
    /// TUN 路由排除网段列表（仅支持 IP/CIDR，开启 TUN 时注入 Mihomo `tun.route-exclude-address`）；
    /// 默认为空列表，不改变既有 TUN 路由策略。
    #[serde(default)]
    pub(crate) tun_route_exclude_address: Vec<String>,
    /// 是否在启动与内核就绪后自动开启系统代理；随用户在界面手动开启/关闭而持久化。
    #[serde(default)]
    pub(crate) system_proxy: bool,
    /// 系统代理模式下绕过本机代理的域名、IP 与网段列表（仅作用于系统代理，不影响 TUN）。
    /// 旧配置缺少该字段时自动填入默认局域网/回环绕过列表；显式清空为空数组则原样保留。
    #[serde(default = "default_system_proxy_bypass")]
    pub(crate) system_proxy_bypass: Vec<String>,
    /// 自定义入站监听列表；支持为各端口单独设置协议类型与规则模式。
    #[serde(default)]
    pub(crate) listeners: Vec<CustomListener>,
    /// 订阅与导入的配置列表，按用户拖动后的展示顺序保存；新配置追加到末尾。
    pub(crate) profiles: Vec<ProfileMeta>,
    /// 当前激活的配置 id；None 表示使用内置默认配置。
    pub(crate) active_profile: Option<String>,
    /// 手动节点选择：键为完整分组名，值为完整节点名（包括 GLOBAL）；默认空映射。
    /// 跨重启及订阅更新复用同名分组，节点消失时临时使用该组第一项。
    pub(crate) selected_nodes: std::collections::BTreeMap<String, String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            mihomo_version: default_mihomo_version(),
            bundled_mihomo_version: Some(default_mihomo_version()),
            theme: Theme::default(),
            theme_preset: ThemePreset::default(),
            language: Language::default(),
            font_family: None,
            find_process_always: false,
            tun_stack: TunStack::default(),
            tun_route_exclude_address: Vec::new(),
            system_proxy: false,
            system_proxy_bypass: default_system_proxy_bypass(),
            listeners: Vec::new(),
            profiles: Vec::new(),
            active_profile: None,
            selected_nodes: Default::default(),
        }
    }
}

impl AppConfig {
    /// 将当前配置立即写回 `config/app.json`。
    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        let mut json = serde_json::to_string_pretty(self).context("无法序列化应用配置")?;
        json.push('\n');
        crate::platform::file::atomic_write(path, json.as_bytes())
            .with_context(|| format!("无法写入应用配置：{}", path.display()))
    }
}

/// 启动时完成目录初始化后交给应用实体维护的配置状态。
pub(crate) struct LoadedConfig {
    /// 从磁盘读取或按默认值创建的主配置对象。
    pub(crate) config: AppConfig,
    /// 当前平台的程序、配置、数据和内核目录集合。
    pub(crate) paths: AppPaths,
    /// 启动时完成离线安装并校验后的 Geo 数据版本信息。
    pub(crate) geodata_info: crate::mihomo::geodata::GeodataInfo,
}

/// 按当前平台目录策略初始化配置、数据目录和主配置文件。
pub(crate) fn load_or_create() -> Result<LoadedConfig> {
    load_or_create_with_paths(AppPaths::from_current_exe()?)
}

#[cfg(test)]
fn load_or_create_in(app_dir: &Path) -> Result<LoadedConfig> {
    load_or_create_with_paths(AppPaths::portable(app_dir))
}

fn load_or_create_with_paths(paths: AppPaths) -> Result<LoadedConfig> {
    let config_path = &paths.config_file;

    fs::create_dir_all(&paths.config_dir)
        .with_context(|| format!("无法创建配置目录：{}", paths.config_dir.display()))?;
    fs::create_dir_all(&paths.data_dir)
        .with_context(|| format!("无法创建数据目录：{}", paths.data_dir.display()))?;
    fs::create_dir_all(&paths.mihomo_config_dir).with_context(|| {
        format!(
            "无法创建 Mihomo 配置目录：{}",
            paths.mihomo_config_dir.display()
        )
    })?;
    fs::create_dir_all(&paths.mihomo_data_dir).with_context(|| {
        format!(
            "无法创建 Mihomo 数据目录：{}",
            paths.mihomo_data_dir.display()
        )
    })?;
    fs::create_dir_all(&paths.profiles_dir)
        .with_context(|| format!("无法创建配置订阅目录：{}", paths.profiles_dir.display()))?;

    // Geo 规则库随安装包分发，首次启动只从本地只读资源复制到 Mihomo 数据目录。
    // 初始化失败时直接中止，避免后续订阅校验退化为依赖用户网络的隐式下载。
    let geodata_info =
        crate::mihomo::geodata::ensure_bundled(&paths).context("无法初始化随包 Geo 数据")?;

    if !paths.default_mihomo_config_file.exists() {
        // 默认文件只在缺失时生成，后续启动不得覆盖用户已经编辑的 YAML。
        crate::platform::file::atomic_write(
            &paths.default_mihomo_config_file,
            DEFAULT_MIHOMO_CONFIG.as_bytes(),
        )
        .with_context(|| {
            format!(
                "无法创建默认 Mihomo 配置：{}",
                paths.default_mihomo_config_file.display()
            )
        })?;
    }

    let mut config = if config_path.exists() {
        let content = fs::read_to_string(config_path)
            .with_context(|| format!("无法读取应用配置：{}", config_path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("应用配置格式无效：{}", config_path.display()))?
    } else {
        let config = AppConfig::default();
        config.save(config_path)?;
        config
    };

    // 随包内核升级时，仍跟随旧随包版本或已经失效的选择自动迁移到当前版本。
    // marker 引入前项目没有内核选择界面，因此旧 schema 可安全视为跟随随包版本。
    let bundled_version = default_mihomo_version();
    let follows_bundled = config
        .bundled_mihomo_version
        .as_deref()
        .is_none_or(|previous| config.mihomo_version == previous);
    let selected_available = crate::kernel::is_available(&paths, &config.mihomo_version);
    let mut config_changed = false;
    if (follows_bundled || !selected_available) && config.mihomo_version != bundled_version {
        config.mihomo_version.clone_from(&bundled_version);
        config_changed = true;
    }
    if config.bundled_mihomo_version.as_deref() != Some(&bundled_version) {
        config.bundled_mihomo_version = Some(bundled_version);
        config_changed = true;
    }
    // 归一化手工编辑写入的字体名称（去首尾空白，过滤空串或控制字符），避免界面状态与实际生效字体不一致。
    let normalized_font = normalize_font_family(config.font_family.as_deref());
    if config.font_family != normalized_font {
        config.font_family = normalized_font;
        config_changed = true;
    }
    if config_changed {
        config.save(config_path)?;
    }

    Ok(LoadedConfig {
        config,
        paths,
        geodata_info,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("系统时间应晚于 UNIX_EPOCH")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "pure-clash-config-{name}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn creates_directories_and_default_config() {
        let root = test_dir("create");
        let loaded = load_or_create_in(&root).expect("应完成首次配置初始化");

        assert_eq!(loaded.config.theme, Theme::Light);
        assert_eq!(loaded.config.language, Language::Chinese);
        assert_eq!(
            loaded.config.mihomo_version,
            env!("PURE_CLASH_DEFAULT_MIHOMO_VERSION")
        );
        assert!(root.join("config/app.json").is_file());
        assert!(root.join("data").is_dir());
        assert!(root.join("config/mihomo/default.yaml").is_file());
        assert!(root.join("data/mihomo").is_dir());
        assert_eq!(
            fs::read_to_string(root.join("config/mihomo/default.yaml"))
                .expect("应读取默认 Mihomo 配置"),
            DEFAULT_MIHOMO_CONFIG
        );

        let persisted: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root.join("config/app.json")).expect("应读取默认配置文件"),
        )
        .expect("默认配置文件应是有效 JSON");
        assert_eq!(
            persisted["mihomo_version"],
            env!("PURE_CLASH_DEFAULT_MIHOMO_VERSION")
        );

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn loads_theme_and_defaults_missing_fields() {
        let root = test_dir("load");
        fs::create_dir_all(root.join("config")).expect("应创建测试配置目录");
        fs::write(root.join("config/app.json"), r#"{"theme":"light"}"#).expect("应写入测试配置");

        let loaded = load_or_create_in(&root).expect("应读取已有配置");
        assert_eq!(loaded.config.theme, Theme::Light);
        assert_eq!(loaded.config.language, Language::Chinese);
        assert_eq!(
            loaded.config.mihomo_version,
            env!("PURE_CLASH_DEFAULT_MIHOMO_VERSION")
        );

        fs::write(root.join("config/app.json"), r#"{"language":"en-US"}"#).expect("应写入英文配置");
        let english = load_or_create_in(&root).expect("应读取英文语言配置");
        assert_eq!(english.config.language, Language::English);

        fs::write(root.join("config/app.json"), "{}\n").expect("应写入缺省字段配置");
        let defaulted = load_or_create_in(&root).expect("缺少字段时应使用默认值");
        assert_eq!(defaulted.config.theme, Theme::Light);
        assert_eq!(
            defaulted.config.mihomo_version,
            env!("PURE_CLASH_DEFAULT_MIHOMO_VERSION")
        );

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn saves_config_changes_immediately() {
        let root = test_dir("save");
        let mut loaded = load_or_create_in(&root).expect("应完成配置初始化");
        let custom_kernel = root
            .join("kernel/test-version")
            .join(crate::platform::kernel_binary_name());
        fs::create_dir_all(custom_kernel.parent().unwrap()).expect("应创建自定义内核目录");
        fs::write(&custom_kernel, b"custom-kernel").expect("应创建自定义内核文件");
        loaded.config.theme = Theme::Light;
        loaded.config.language = Language::English;
        loaded.config.mihomo_version = "test-version".to_owned();
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应立即保存配置变更");

        let reloaded = load_or_create_in(&root).expect("应重新读取已保存配置");
        assert_eq!(reloaded.config.theme, Theme::Light);
        assert_eq!(reloaded.config.language, Language::English);
        assert_eq!(reloaded.config.mihomo_version, "test-version");

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn system_proxy_state_survives_config_save_and_legacy_defaults() {
        let empty_config: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(!empty_config.system_proxy);
        assert!(!AppConfig::default().system_proxy);

        let mut config = AppConfig::default();
        config.system_proxy = true;
        let root = test_dir("system-proxy-config");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("app.json");
        config.save(&file).unwrap();
        let restored: AppConfig = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        assert!(restored.system_proxy);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tun_stack_defaults_to_mips_and_survives_config_save() {
        let empty_config: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(empty_config.tun_stack, TunStack::Mips);
        assert_eq!(AppConfig::default().tun_stack, TunStack::Mips);

        let root = test_dir("tun-stack-config");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("app.json");
        for stack in TunStack::all() {
            let mut config = AppConfig::default();
            config.tun_stack = stack;
            config.save(&file).unwrap();
            let raw = fs::read_to_string(&file).unwrap();
            let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(json["tun_stack"], stack.as_str());
            let restored: AppConfig = serde_json::from_str(&raw).unwrap();
            assert_eq!(restored.tun_stack, stack);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn selected_nodes_survive_config_save_and_legacy_defaults() {
        // 旧配置无需迁移；按完整名称保存，中文与特殊字符都必须无损回读。
        let mut config: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(config.selected_nodes.is_empty());
        config
            .selected_nodes
            .insert("GLOBAL".into(), "香港 / 01".into());
        config
            .selected_nodes
            .insert("代理选择".into(), "日本 #2".into());
        let root = test_dir("selected-nodes");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("app.json");
        config.save(&file).unwrap();
        let restored: AppConfig = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(restored.selected_nodes, config.selected_nodes);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migrates_legacy_bundled_kernel_version_but_preserves_installed_custom_version() {
        let root = test_dir("kernel-migration");
        fs::create_dir_all(root.join("config")).expect("应创建测试配置目录");
        fs::write(
            root.join("config/app.json"),
            r#"{"mihomo_version":"1.18.0"}"#,
        )
        .expect("应写入旧 schema 配置");

        let migrated = load_or_create_in(&root).expect("应迁移旧随包内核版本");
        let bundled = env!("PURE_CLASH_DEFAULT_MIHOMO_VERSION");
        assert_eq!(migrated.config.mihomo_version, bundled);
        assert_eq!(
            migrated.config.bundled_mihomo_version.as_deref(),
            Some(bundled)
        );

        let mut following = migrated.config.clone();
        following.mihomo_version = "previous-bundled".to_owned();
        following.bundled_mihomo_version = Some("previous-bundled".to_owned());
        following.save(&root.join("config/app.json")).unwrap();
        let upgraded = load_or_create_in(&root).expect("应迁移仍跟随上次随包版本的配置");
        assert_eq!(upgraded.config.mihomo_version, bundled);

        let custom_version = "custom-version";
        let custom_kernel = root
            .join("kernel")
            .join(custom_version)
            .join(crate::platform::kernel_binary_name());
        fs::create_dir_all(custom_kernel.parent().unwrap()).expect("应创建自定义内核目录");
        fs::write(custom_kernel, b"custom-kernel").expect("应创建自定义内核文件");
        let mut custom = upgraded.config;
        custom.mihomo_version = custom_version.to_owned();
        custom.save(&root.join("config/app.json")).unwrap();

        let reloaded = load_or_create_in(&root).expect("应保留仍可用的自定义内核");
        assert_eq!(reloaded.config.mihomo_version, custom_version);
        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn preserves_existing_default_mihomo_config() {
        let root = test_dir("preserve-mihomo");
        let config_dir = root.join("config/mihomo");
        fs::create_dir_all(&config_dir).expect("应创建 Mihomo 测试配置目录");
        let custom = "mode: direct\n";
        fs::write(config_dir.join("default.yaml"), custom).expect("应写入用户配置");

        load_or_create_in(&root).expect("应完成配置初始化");
        assert_eq!(
            fs::read_to_string(config_dir.join("default.yaml")).expect("应读取用户配置"),
            custom
        );

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn theme_preset_roundtrips_and_falls_back_on_unknown_values() {
        let root = test_dir("theme-preset");
        let mut loaded = load_or_create_in(&root).expect("应完成配置初始化");
        assert_eq!(loaded.config.theme_preset, ThemePreset::Default);

        loaded.config.theme = Theme::Dark;
        loaded.config.theme_preset = ThemePreset::Christmas;
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应保存主题预设与深浅模式");

        let reloaded = load_or_create_in(&root).expect("应重新读取主题预设");
        assert_eq!(reloaded.config.theme, Theme::Dark);
        assert_eq!(reloaded.config.theme_preset, ThemePreset::Christmas);

        loaded.config.theme = Theme::Light;
        loaded.config.theme_preset = ThemePreset::Spring;
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应保存新春主题预设");
        let spring = load_or_create_in(&root).expect("应重新读取新春主题预设");
        assert_eq!(spring.config.theme, Theme::Light);
        assert_eq!(spring.config.theme_preset, ThemePreset::Spring);

        // 模拟未来版本主题或未知值，确认回退到默认预设且不影响配置加载。
        fs::write(
            &loaded.paths.config_file,
            r#"{"theme":"dark","theme_preset":"future-aurora"}"#,
        )
        .expect("应写入未知主题预设");
        let fallback = load_or_create_in(&root).expect("未知主题预设应安全回退");
        assert_eq!(fallback.config.theme, Theme::Dark);
        assert_eq!(fallback.config.theme_preset, ThemePreset::Default);

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn system_proxy_bypass_defaults_validates_and_preserves_empty_list() {
        let root = test_dir("proxy-bypass");
        fs::create_dir_all(root.join("config")).expect("应创建配置目录");
        // 旧版配置未包含该字段时应自动补齐默认局域网绕过项。
        fs::write(root.join("config/app.json"), "{}\n").expect("应写入旧版配置");
        let mut loaded = load_or_create_in(&root).expect("应读取旧版配置");
        assert!(
            loaded
                .config
                .system_proxy_bypass
                .contains(&"localhost".to_owned())
        );
        if cfg!(target_os = "windows") {
            assert!(
                loaded
                    .config
                    .system_proxy_bypass
                    .contains(&"<local>".to_owned())
            );
        } else {
            assert!(
                loaded
                    .config
                    .system_proxy_bypass
                    .contains(&"127.0.0.0/8".to_owned())
            );
        }

        let parsed =
            parse_system_proxy_bypass_entries("*.bing.com; *.BING.com, 192.168.10.* \n 10.0.0.0/8")
                .expect("应解析多分隔符输入");
        assert_eq!(parsed, vec!["*.bing.com", "192.168.10.*", "10.0.0.0/8"]);
        assert!(parse_system_proxy_bypass_entries("   ;; , ").is_err());
        assert!(parse_system_proxy_bypass_entries("bad'quote.com").is_err());

        // 用户显式清空绕过列表后重新加载不应被默认值覆盖。
        loaded.config.system_proxy_bypass.clear();
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应保存空绕过列表");
        let reloaded = load_or_create_in(&root).expect("应重新读取空绕过列表");
        assert!(reloaded.config.system_proxy_bypass.is_empty());

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn tun_route_exclude_parses_cidrs_normalizes_bare_ips_and_rejects_domains() {
        let parsed = parse_tun_route_exclude_entries(
            "192.168.0.0/16; 10.0.0.1, 2001:db8::1 \n fc00::/7 192.168.0.0/16",
        )
        .expect("应解析 IPv4/IPv6 CIDR 并为裸 IP 自动补全掩码");
        assert_eq!(
            parsed,
            vec![
                "192.168.0.0/16",
                "10.0.0.1/32",
                "2001:db8::1/128",
                "fc00::/7",
            ]
        );
        assert_eq!(
            parse_tun_route_exclude_entries("  ; , "),
            Err(TunExcludeParseError::Empty)
        );
        assert_eq!(
            parse_tun_route_exclude_entries("*.bing.com"),
            Err(TunExcludeParseError::InvalidCidr("*.bing.com".to_owned()))
        );
        assert_eq!(
            parse_tun_route_exclude_entries("192.168.1.0/33"),
            Err(TunExcludeParseError::InvalidCidr(
                "192.168.1.0/33".to_owned()
            ))
        );
        assert_eq!(
            parse_tun_route_exclude_entries("fc00::/129"),
            Err(TunExcludeParseError::InvalidCidr("fc00::/129".to_owned()))
        );

        let root = test_dir("tun-exclude");
        let mut loaded = load_or_create_in(&root).expect("应完成配置初始化");
        assert!(loaded.config.tun_route_exclude_address.is_empty());

        loaded.config.tun_route_exclude_address = parsed.clone();
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应保存 TUN 路由排除配置");
        let reloaded = load_or_create_in(&root).expect("应重新读取 TUN 路由排除配置");
        assert_eq!(reloaded.config.tun_route_exclude_address, parsed);

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn font_family_persists_and_defaults_to_none() {
        assert_eq!(normalize_font_family(None), None);
        assert_eq!(normalize_font_family(Some("   ")), None);
        assert_eq!(normalize_font_family(Some("Bad\nFont")), None);
        assert_eq!(
            normalize_font_family(Some("  Sarasa UI SC  ")),
            Some("Sarasa UI SC".to_owned())
        );

        let root = test_dir("font-family");
        let mut loaded = load_or_create_in(&root).expect("应完成配置初始化");
        assert_eq!(loaded.config.font_family, None);

        loaded.config.font_family = Some("  Noto Sans CJK SC  ".to_owned());
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应保存自定义字体配置");
        let reloaded = load_or_create_in(&root).expect("应重新读取自定义字体配置");
        assert_eq!(
            reloaded.config.font_family.as_deref(),
            Some("Noto Sans CJK SC")
        );

        loaded.config.font_family = Some("   ".to_owned());
        loaded
            .config
            .save(&loaded.paths.config_file)
            .expect("应保存空白字体配置");
        let cleared = load_or_create_in(&root).expect("空白字体配置应归一化为 None");
        assert_eq!(cleared.config.font_family, None);

        fs::remove_dir_all(root).expect("应清理测试目录");
    }

    #[test]
    fn app_paths_use_platform_neutral_relative_layout() {
        let root = PathBuf::from(r"C:\Pure Clash");
        let paths = AppPaths::portable(&root);
        assert_eq!(paths.config_file, root.join("config/app.json"));
        assert_eq!(paths.data_dir, root.join("data"));
        assert_eq!(
            paths.default_mihomo_config_file,
            root.join("config/mihomo/default.yaml")
        );
        assert_eq!(paths.mihomo_data_dir, root.join("data/mihomo"));
        assert_eq!(paths.kernel_dir, root.join("kernel"));
        assert!(paths.config_display().contains("config"));
        assert!(paths.data_display().contains("data"));
    }
}
