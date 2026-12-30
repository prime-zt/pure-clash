use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, IntoElement, PathPromptOptions, Render,
    SharedString, Styled, Window, div, prelude::*, px, rgb,
};
use rust_i18n::t;

use crate::{
    assets::{
        ICON_EYE, ICON_EYE_OFF, ICON_FILE_CODE, ICON_GIT_BRANCH, ICON_INFO, ICON_LAYOUT,
        ICON_MESSAGE, ICON_SETTINGS,
    },
    config::{
        AppConfig, BypassParseError, COMMON_LAN_TUN_EXCLUDES, CustomListener, Language,
        LoadedConfig, ProfileMeta, ThemePreset, TunExcludeParseError, TunStack,
        default_system_proxy_bypass, parse_system_proxy_bypass_entries,
        parse_tun_route_exclude_entries,
    },
    kernel::is_available,
    mihomo::{
        MihomoProcess,
        config::NodeEndpoint,
        config::ensure_baseline,
        config::merge_runtime,
        config::read_node_endpoints,
        config::read_proxy_group_order,
        config::save_baseline,
        config::validate_kernel_config,
        config::validate_listeners,
        config::write_runtime,
        controller::{
            ConnectionItem, ConnectionsSnapshot, Controller, GroupSnapshot, Mode, NodeSnapshot,
        },
        geodata::{GeodataInfo, UpdateOutcome},
    },
    platform::{
        AppPaths, AutoStartStatus, SystemProxySnapshot, autostart_status, capture_system_proxy,
        restore_system_proxy, set_autostart, set_system_proxy_endpoints,
    },
    profile,
    startup::StartupMode,
    theme::{FontWeightExt, Palette, ThemeDecor, ThemeSpec},
    ui::TextInput,
};

impl PureClash {
    /// 应用当前版本；与 Cargo 包版本保持一致，供更新检查比较。
    pub(crate) const CURRENT_VERSION: &'static str = env!("CARGO_PKG_VERSION");
}

/// 超过该节点数的代理分组默认折叠，避免大订阅进入代理页时一次性布局全部节点。
const PROXY_AUTO_COLLAPSE_NODES: usize = 30;

/// 未手动操作时允许自动展开的节点总量上界；超出后其余分组默认折叠。
const PROXY_AUTO_EXPAND_NODE_BUDGET: usize = 120;

/// 代理节点卡片一行展示的列数。
const PROXY_NODE_COLUMNS: u16 = 3;

/// 展开分组单页渲染的节点数上限；大分组通过“显示更多”分页浏览，
/// 让单次布局量有硬上界，同时滚动只保留页面一层。
const PROXY_NODE_PAGE_SIZE: usize = 30;

mod about;
mod connections;
mod frame;
mod header;
mod overview;
mod profiles;
mod proxies;
mod settings;
mod shell;
mod sidebar;
#[cfg(target_os = "windows")]
mod tray_popover;

pub(crate) use shell::AppShell;

#[cfg(target_os = "linux")]
use frame::linux_client_side_decorations;
use frame::render_titlebar;
use header::render_page;
use proxies::group_auto_expanded;
use sidebar::render_sidebar;

/// 应用侧边栏中的基础页面，覆盖日常代理管理的最小闭环。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Overview,
    Proxies,
    Connections,
    Profiles,
    Settings,
    About,
}

impl Page {
    fn all() -> [Self; 5] {
        [
            Self::Overview,
            Self::Proxies,
            Self::Connections,
            Self::Profiles,
            Self::Settings,
        ]
    }

    fn label(self) -> SharedString {
        match self {
            Self::Overview => tr("page.overview"),
            Self::Proxies => tr("page.proxies"),
            Self::Connections => tr("page.connections"),
            Self::Profiles => tr("page.profiles"),
            Self::Settings => tr("page.settings"),
            Self::About => tr("page.about"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Overview => ICON_LAYOUT,
            Self::Proxies => ICON_GIT_BRANCH,
            Self::Connections => ICON_MESSAGE,
            Self::Profiles => ICON_FILE_CODE,
            Self::Settings => ICON_SETTINGS,
            Self::About => ICON_INFO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyMode {
    Rule,
    Global,
    Direct,
}

impl ProxyMode {
    fn label(self) -> SharedString {
        match self {
            Self::Rule => tr("mode.rule"),
            Self::Global => tr("mode.global"),
            Self::Direct => tr("mode.direct"),
        }
    }

    fn detail(self) -> SharedString {
        match self {
            Self::Rule => tr("mode.rule_detail"),
            Self::Global => tr("mode.global_detail"),
            Self::Direct => tr("mode.direct_detail"),
        }
    }

    fn from_controller(mode: Mode) -> Self {
        match mode {
            Mode::Rule => Self::Rule,
            Mode::Global => Self::Global,
            Mode::Direct => Self::Direct,
        }
    }

    fn to_controller(self) -> Mode {
        match self {
            Self::Rule => Mode::Rule,
            Self::Global => Mode::Global,
            Self::Direct => Mode::Direct,
        }
    }
}

/// 内核运行状态；Starting 表示进程已拉起，正在等待 controller 就绪。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoreState {
    Stopped,
    Starting,
    Running,
}

/// 开关的可见状态；Starting 表示授权/内核初始化尚未完成，不等同于已开启。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwitchState {
    Off,
    Starting,
    On,
}

impl From<bool> for SwitchState {
    fn from(enabled: bool) -> Self {
        if enabled { Self::On } else { Self::Off }
    }
}

impl SwitchState {
    fn label(self) -> SharedString {
        tr(match self {
            Self::Off => "status.off",
            Self::Starting => "status.starting",
            Self::On => "status.on",
        })
    }
}

/// 停机后不得显示旧状态，内核启动阶段不得提前显示 TUN 已开启。
fn tun_visible_state(core_state: CoreState, state: SwitchState) -> SwitchState {
    match core_state {
        CoreState::Stopped => SwitchState::Off,
        CoreState::Starting if state != SwitchState::Off => SwitchState::Starting,
        _ => state,
    }
}

/// Windows 没有常驻提权服务，登录恢复 TUN 必须允许 UAC；Linux 登录阶段只允许
/// 访问已安装服务，避免桌面刚登录就弹出 polkit。
fn startup_allows_interactive_elevation(startup_mode: StartupMode) -> bool {
    cfg!(target_os = "windows") || !startup_mode.is_autostart()
}

/// 应用外壳用于刷新平台托盘的完整文案快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TrayTexts {
    pub(super) tooltip: String,
    pub(super) open: String,
    pub(super) quit: String,
}

/// 连接页单次渲染的最大行数；超出部分提示条数，避免超大订阅拖慢布局。
const CONNECTIONS_RENDER_LIMIT: usize = 200;
/// 实时连接与流量的轮询间隔；与内核 dashboard 的默认推送节奏一致。
const CONNECTIONS_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
/// 托盘悬浮卡片速率趋势图保留的最近采样点数（每秒 1 点，即最近 60 秒）。
const TRAFFIC_HISTORY_CAPACITY: usize = 60;

/// 单秒实时速率采样点，供托盘悬浮窗绘制实时速率趋势图。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TrafficSample {
    pub(super) down: u64,
    pub(super) up: u64,
}
/// Provider 可在 controller 就绪后才完成加载，也可独立于客户端订阅更新。
const PROXIES_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
/// 订阅自动更新调度器的检查间隔；到期判断是墙钟比较，跳频只影响响应速度。
const PROFILE_UPDATE_TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

pub(crate) struct PureClash {
    page: Page,
    /// 启动时读取并在应用内持续维护的主配置对象。
    config: AppConfig,
    /// 当前平台的程序、配置、数据和内核目录集合。
    paths: AppPaths,
    /// 仅表示配置所选版本的内核文件存在，不代表 Mihomo 进程已经运行。
    kernel_available: bool,
    /// 当前由应用持有的真实 Mihomo 子进程，释放时会自动停止。
    mihomo_process: Option<MihomoProcess>,
    core_state: CoreState,
    /// 每次启动或停止都递增；后台返回的旧启动结果必须立即回收，不能覆盖新状态。
    core_start_generation: u64,
    /// UAC 尚未返回时合并配置重启请求，避免并发弹出多个授权窗口。
    core_restart_pending: bool,
    /// 最近一次内核启停错误，直接展示在运行状态卡片中。
    mihomo_error: Option<String>,
    system_proxy: bool,
    /// 本地基线中持久化的 TUN 期望值，决定下一次内核是否请求 TUN 权限。
    tun_configured: bool,
    /// TUN 授权与初始化全过程的状态；只有 controller 确认后才进入 On。
    tun_state: SwitchState,
    /// 专用 DIRECT 入口通过本机转发检查后，才允许订阅使用它重试。
    subscription_direct_ready: bool,
    /// 登录自启状态始终来自平台配置，不复制到 `app.json`，避免与系统启动管理器分叉。
    autostart_enabled: bool,
    /// macOS 等尚未实现平台注册的平台显示禁用态，不能响应开关操作。
    autostart_available: bool,
    /// Linux 登录自启阶段为 false，避免弹 polkit；Windows 允许恢复已配置 TUN
    /// 所必需的 UAC。无交互启动失败时会关闭 TUN 配置并回退普通内核。
    interactive_elevation_allowed: bool,
    /// 运行模式；与 controller 同步，未运行时保持上次已知值。
    mode: ProxyMode,
    /// 模式切换串行执行，避免异步请求乱序覆盖已保存的选择。
    mode_switching: bool,
    /// 节点切换与配置更新互斥，防止旧请求结果写入新配置。
    node_switching: bool,
    /// 模式或节点操作失败时，在代理页提示用户。
    proxy_error: Option<String>,
    /// controller 返回的真实策略组快照；内核未运行时为空。
    groups: Vec<GroupSnapshot>,
    /// 代理页节点搜索框实体；支持按节点名称或协议类型实时模糊筛选。
    proxies_search: Entity<TextInput>,
    /// 监听代理搜索框输入变更：重置临时折叠状态并即时刷新分组列表。
    _proxies_search_observer: gpui::Subscription,
    /// 搜索筛选期间用户手动折叠的分组名；修改关键词或清空搜索时自动重置，不覆盖常规折叠状态。
    proxies_search_collapsed: std::collections::HashSet<String>,
    /// 缓存配置中的分组顺序；后台同步只读 controller，不重复解析整份 YAML。
    proxy_group_order: Option<Vec<String>>,
    /// 运行配置请求失败边沿标记；与连接轮询独立，避免一条请求吞掉另一条日志。
    runtime_state_failing: bool,
    /// 连接轮询失败边沿标记：只在失败开始与恢复时各记一条日志。
    connections_failing: bool,
    /// controller 轮询到的活跃连接（按建立时间序）；内核停止时清空。
    connections: Vec<ConnectionItem>,
    /// 连接页搜索框实体；支持按进程、目标、节点名称实时模糊筛选。
    connections_search: Entity<TextInput>,
    /// 监听搜索框输入变更以即时刷新连接列表，不等待下一秒连接轮询。
    _connections_search_observer: gpui::Subscription,
    /// 连接页当前表头排序；默认按下载流量从高到低，`None` 表示按建立时间倒序。
    connection_sort: Option<crate::app::connections::ConnectionSort>,
    /// 实时上传/下载速度与会话累计字节数；由相邻连接快照差分得出。
    traffic_down_speed: u64,
    traffic_up_speed: u64,
    /// 最近 60 秒实时速率环形缓冲，主窗口关闭时也在后台持续更新。
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    traffic_history: std::collections::VecDeque<TrafficSample>,
    download_total: u64,
    upload_total: u64,
    /// 延迟测试进行中的节点名集合；测速按钮据此显示忙态。
    delay_testing: std::collections::HashSet<String>,
    /// 手动测速覆盖的节点延迟（毫秒）；优先于 /proxies 自带的历史值。
    node_delays: std::collections::HashMap<String, u64>,
    /// 手动测速失败的节点（超时/拒绝）；下次成功测速或停内核时清除。
    node_delay_failures: std::collections::HashSet<String>,
    /// 订阅/导入配置的元数据；内容按 id 存放在 profiles 目录。
    profiles: Vec<ProfileMeta>,
    /// 当前激活的配置 id；None 表示使用内置默认配置。
    active_profile: Option<String>,
    /// 本地基线；controller 地址与 secret 的唯一来源。
    baseline: Option<crate::mihomo::config::LocalBaseline>,
    /// 配置页内联表单。
    profile_form_open: bool,
    profile_form_name: Entity<TextInput>,
    profile_form_url: Entity<TextInput>,
    /// 行内链接编辑使用独立输入实体，避免覆盖添加表单尚未提交的链接。
    profile_edit_url: Entity<TextInput>,
    /// 配置页后台任务忙态提示；非空时禁用相关操作。
    profile_busy: Option<String>,
    profile_error: Option<String>,
    /// 正在自动更新的配置 id；与手动操作（profile_busy）互斥。
    /// 自动更新静默执行，不占用 profile_busy 以免打扰界面。
    auto_update_in_flight: Option<String>,
    /// 行内编辑链接与更新间隔的配置下标；None 表示未在编辑。
    editing_profile_index: Option<usize>,
    /// 行内编辑自动更新间隔的输入框。
    profile_form_interval: Entity<TextInput>,
    /// 登录自启、系统代理与 TUN 的操作失败提示，展示在设置页与概览页。
    integration_error: Option<String>,
    /// 设置页“系统代理绕过”面板是否展开；默认收起以保持设置页紧凑。
    proxy_bypass_open: bool,
    /// 设置页添加系统代理绕过条目的输入框。
    proxy_bypass_input: Entity<TextInput>,
    _proxy_bypass_input_observer: gpui::Subscription,
    /// 系统代理绕过条目的输入校验或保存错误提示。
    proxy_bypass_error: Option<String>,
    /// 设置页“TUN 路由排除”面板是否展开；默认收起以保持设置页紧凑。
    tun_exclude_open: bool,
    /// 设置页添加 TUN 路由排除网段的输入框。
    tun_exclude_input: Entity<TextInput>,
    _tun_exclude_input_observer: gpui::Subscription,
    /// TUN 路由排除条目的输入校验或配置保存错误提示。
    tun_exclude_error: Option<String>,
    /// 设置页“界面字体”选择器是否展开；默认收起以保持设置页紧凑。
    font_picker_open: bool,
    /// 字体选择器搜索框实体，实时筛选系统已安装字体列表。
    font_search_input: Entity<TextInput>,
    _font_search_observer: gpui::Subscription,
    /// 首次展开字体选择器时懒加载并缓存的系统字体列表，避免启动期额外扫描开销。
    available_fonts: Option<Vec<String>>,
    /// 当前已安装 Geo 数据的官方提交与更新时间。
    geodata_info: GeodataInfo,
    /// 设置页手动更新 Geo 数据的后台忙态。
    geodata_updating: bool,
    /// 最近一次 Geo 数据更新结果，仅在设置页展示。
    geodata_status: Option<SharedString>,
    /// 代理页数据拉取中。
    proxies_loading: bool,
    /// 节点展示是否按延迟升序；默认保持内核返回的配置顺序，仅影响当前会话界面。
    node_sort_by_delay: bool,
    /// 分组手动折叠状态（组名 → 是否展开）；未记录的组按节点数自动决定。
    group_expanded: std::collections::HashMap<String, bool>,
    /// 分组已翻页渲染的节点数（组名 → 数量）；未记录的组只渲染首页。
    group_page: std::collections::HashMap<String, usize>,
    /// 节点接入信息（协议/服务器/端口），来自 runtime.yaml，按节点名索引。
    node_endpoints: std::collections::HashMap<String, NodeEndpoint>,
    /// 概览页服务器地址是否明文展示；默认打码，眼睛图标切换。
    server_visible: bool,
    /// 每次启动仅在首次打开主窗口时自动检查，关闭再打开不重复请求。
    startup_update_checked: bool,
    /// 关于页检查更新是否进行中。
    update_checking: bool,
    /// 检查发现新版本时置位；手动重查失败时保留已知更新标志。
    update_available: bool,
    /// 关于页检查更新的结果状态；静默检查失败时保持 None。
    update_status: Option<crate::app::about::UpdateStatus>,
    /// 当前版本之后的全部正式 release 说明，按版本号从新到旧排列。
    update_releases: Vec<crate::app::about::ReleaseInfo>,
    /// 关于页中已展开的新版本 tag 集合；拉取成功后默认只展开最新版本。
    expanded_update_releases: std::collections::HashSet<String>,
    /// 应用内更新安装包下载与安装确认状态。
    update_download: crate::app::about::UpdateDownloadState,
    /// 下载任务代次，用于过滤过期下载回调。
    update_download_generation: u64,
    /// 自定义监听添加表单的输入状态。
    listener_form_name: Entity<TextInput>,
    listener_form_port: Entity<TextInput>,
    listener_form_type: String,
    listener_form_allow_lan: bool,
    listener_form_rule: Option<String>,
}

impl PureClash {
    pub(crate) fn new(
        loaded_config: LoadedConfig,
        startup_mode: StartupMode,
        cx: &mut Context<Self>,
    ) -> Self {
        let LoadedConfig {
            mut config,
            paths,
            geodata_info,
        } = loaded_config;
        // 启动时以 AppConfig 指定的版本确定当前内核路径和可用状态。
        let kernel_available = is_available(&paths, &config.mihomo_version);
        log_info!(
            "app",
            "Pure Clash v{} 启动（{}，内核 {}，{}）",
            Self::CURRENT_VERSION,
            if startup_mode.is_autostart() {
                "登录自启"
            } else {
                "交互启动"
            },
            config.mihomo_version,
            std::env::consts::OS,
        );

        // 本地基线提供 controller 地址与 secret；失败时仅禁用在线功能。
        let mut baseline = match ensure_baseline(&paths) {
            Ok(baseline) => Some(baseline),
            Err(error) => {
                log_error!("core", "初始化本地基线失败：{error:#}");
                None
            }
        };
        // 强制进程名开关、TUN 协议栈与自定义监听以 app.json 为唯一事实来源：启动时对齐到基线，
        // 后续 runtime 生成便与界面状态一致。
        if let Some(baseline) = baseline.as_mut() {
            let mut baseline_dirty = false;
            if baseline.find_process_always != config.find_process_always {
                baseline.find_process_always = config.find_process_always;
                baseline_dirty = true;
            }
            if baseline.tun_stack != config.tun_stack {
                baseline.tun_stack = config.tun_stack;
                baseline_dirty = true;
            }
            if baseline.tun_route_exclude_address != config.tun_route_exclude_address {
                baseline.tun_route_exclude_address = config.tun_route_exclude_address.clone();
                baseline_dirty = true;
            }
            if baseline.listeners != config.listeners {
                baseline.listeners = config.listeners.clone();
                baseline_dirty = true;
            }
            if baseline_dirty {
                if let Err(error) = save_baseline(&paths, baseline) {
                    log_error!("core", "同步应用配置到本地基线失败：{error:#}");
                }
            }
        }

        // 校验持久化的激活配置：标识非法或内容缺失时回退到内置默认配置。
        if let Some(active_id) = config.active_profile.clone()
            && (!profile::is_valid_profile_id(&active_id)
                || !profile::profile_yaml_path(&paths, &active_id).is_file())
        {
            config.active_profile = None;
        }
        let active_profile = config.active_profile.clone();
        let runtime_error = profile::sync_runtime_file(
            &paths,
            baseline.as_ref(),
            &config.mihomo_version,
            active_profile.as_deref(),
        )
        .err()
        .map(|error| {
            log_error!("core", "同步运行时配置失败：{error:#}");
            concise_error(&format!("{error:#}"), 200)
        });
        let runtime_ready = runtime_error.is_none();

        // 上次异常退出可能遗留系统代理托管，启动时按记录恢复用户原有设置。
        if let Some(snapshot) = load_system_proxy_state(&paths) {
            match restore_system_proxy(&snapshot) {
                Ok(()) => {
                    clear_system_proxy_state(&paths);
                    log_info!(
                        "proxy",
                        "检测到上次托管的系统代理，启动时已恢复用户原有设置"
                    );
                }
                Err(error) => log_error!("proxy", "启动自愈恢复系统代理设置失败：{error:#}"),
            }
        }

        let proxies_search = cx.new(|cx| TextInput::new(t!("proxy.search_placeholder"), cx));
        // 仅在搜索文本实际变化时重置搜索期折叠覆盖，避免点击输入框或移动光标误展开已折叠分组。
        let mut last_proxies_search = String::new();
        let _proxies_search_observer = cx.observe(&proxies_search, move |this, input, cx| {
            let current = input.read(cx).content();
            if current != last_proxies_search {
                last_proxies_search.clear();
                last_proxies_search.push_str(current);
                this.proxies_search_collapsed.clear();
                cx.notify();
            }
        });
        let connections_search =
            cx.new(|cx| TextInput::new(t!("connections.search_placeholder"), cx));
        let _connections_search_observer = cx.observe(&connections_search, |_, _, cx| cx.notify());
        let profile_form_name = cx.new(|cx| TextInput::new(t!("profiles.name_placeholder"), cx));
        let profile_form_url = cx.new(|cx| TextInput::new(t!("profiles.url_placeholder"), cx));
        let profile_edit_url = cx.new(|cx| TextInput::new(t!("profiles.url_placeholder"), cx));
        let profile_form_interval =
            cx.new(|cx| TextInput::new(t!("profiles.interval_placeholder"), cx));
        let listener_form_name = cx.new(|cx| TextInput::new(t!("settings.listener_name"), cx));
        let listener_form_port = cx.new(|cx| TextInput::new("7891", cx));
        let proxy_bypass_input =
            cx.new(|cx| TextInput::new(t!("settings.proxy_bypass_placeholder"), cx));
        let mut last_proxy_bypass_input = String::new();
        let _proxy_bypass_input_observer =
            cx.observe(&proxy_bypass_input, move |this, input, cx| {
                let current = input.read(cx).content();
                if current != last_proxy_bypass_input {
                    last_proxy_bypass_input.clear();
                    last_proxy_bypass_input.push_str(current);
                    if this.proxy_bypass_error.take().is_some() {
                        cx.notify();
                    }
                }
            });
        let tun_exclude_input =
            cx.new(|cx| TextInput::new(t!("settings.tun_exclude_placeholder"), cx));
        let mut last_tun_exclude_input = String::new();
        let _tun_exclude_input_observer = cx.observe(&tun_exclude_input, move |this, input, cx| {
            let current = input.read(cx).content();
            if current != last_tun_exclude_input {
                last_tun_exclude_input.clear();
                last_tun_exclude_input.push_str(current);
                if this.tun_exclude_error.take().is_some() {
                    cx.notify();
                }
            }
        });
        let font_search_input =
            cx.new(|cx| TextInput::new(t!("settings.font_search_placeholder"), cx));
        let _font_search_observer = cx.observe(&font_search_input, |_, _, cx| cx.notify());
        let profiles = config.profiles.clone();
        let (autostart_enabled, autostart_available) = match autostart_status() {
            Ok(AutoStartStatus::Enabled) => (true, true),
            Ok(AutoStartStatus::Disabled) => (false, true),
            Ok(AutoStartStatus::Unavailable) => (false, false),
            Err(error) => {
                // 读取失败不代表平台不支持，保留可操作开关让用户可以直接重试写入。
                log_warn!("autostart", "读取登录自启状态失败：{error:#}");
                (false, true)
            }
        };
        let tun_configured = baseline
            .as_ref()
            .is_some_and(|baseline| baseline.tun_enable);

        let mut app = Self {
            page: Page::Overview,
            config,
            paths,
            kernel_available,
            mihomo_process: None,
            core_state: CoreState::Stopped,
            core_start_generation: 0,
            core_restart_pending: false,
            mihomo_error: None,
            system_proxy: false,
            // 配置期望与真实运行状态分离；只有 controller 确认后才显示 TUN 开启。
            tun_configured,
            tun_state: SwitchState::Off,
            subscription_direct_ready: false,
            autostart_enabled,
            autostart_available,
            // Windows 登录恢复 TUN 必须允许 UAC；Linux 已安装服务可在 false 时静默
            // 启动，服务不可用则回退普通内核，不在登录阶段弹 polkit。
            interactive_elevation_allowed: startup_allows_interactive_elevation(startup_mode),
            // controller 尚未就绪时也展示上次保存的选择。
            mode: ProxyMode::from_controller(baseline.as_ref().map_or(Mode::Rule, |b| b.mode)),
            mode_switching: false,
            node_switching: false,
            proxy_error: None,
            groups: Vec::new(),
            proxies_search,
            _proxies_search_observer,
            proxies_search_collapsed: std::collections::HashSet::new(),
            proxy_group_order: None,
            runtime_state_failing: false,
            connections_failing: false,
            connections: Vec::new(),
            connections_search,
            _connections_search_observer,
            connection_sort: Some(crate::app::connections::ConnectionSort::default()),
            traffic_down_speed: 0,
            traffic_up_speed: 0,
            traffic_history: std::collections::VecDeque::with_capacity(TRAFFIC_HISTORY_CAPACITY),
            download_total: 0,
            upload_total: 0,
            delay_testing: std::collections::HashSet::new(),
            node_delays: std::collections::HashMap::new(),
            node_delay_failures: std::collections::HashSet::new(),
            profiles,
            active_profile,
            baseline,
            profile_form_open: false,
            profile_form_name,
            profile_form_url,
            profile_edit_url,
            profile_busy: None,
            profile_error: runtime_error,
            auto_update_in_flight: None,
            editing_profile_index: None,
            profile_form_interval,
            integration_error: None,
            proxy_bypass_open: false,
            proxy_bypass_input,
            _proxy_bypass_input_observer,
            proxy_bypass_error: None,
            tun_exclude_open: false,
            tun_exclude_input,
            _tun_exclude_input_observer,
            tun_exclude_error: None,
            font_picker_open: false,
            font_search_input,
            _font_search_observer,
            available_fonts: None,
            geodata_info,
            geodata_updating: false,
            geodata_status: None,
            proxies_loading: false,
            node_sort_by_delay: false,
            group_expanded: std::collections::HashMap::new(),
            group_page: std::collections::HashMap::new(),
            node_endpoints: std::collections::HashMap::new(),
            server_visible: false,
            startup_update_checked: false,
            update_checking: false,
            update_available: false,
            update_status: None,
            update_releases: Vec::new(),
            expanded_update_releases: std::collections::HashSet::new(),
            update_download: crate::app::about::UpdateDownloadState::Idle,
            update_download_generation: 0,
            listener_form_name,
            listener_form_port,
            listener_form_type: "http".to_owned(),
            listener_form_allow_lan: false,
            listener_form_rule: None,
        };
        // 开机即按上次记录的激活配置启动内核；失败时只在界面提示，不阻断打开。
        // 新 runtime 未经校验或未能原子提交时不得沿用磁盘上的旧文件启动。
        if runtime_ready {
            app.start_core(cx);
        }
        app.spawn_connection_poll(cx);
        app.spawn_proxy_poll(cx);
        app.spawn_profile_update_scheduler(cx);
        app
    }

    /// 内核是否处于运行状态（controller 已就绪）。
    fn mihomo_running(&self) -> bool {
        matches!(self.core_state, CoreState::Running)
    }

    /// TUN 只有在内核运行且 controller 已确认时才算真正开启；持久配置本身
    /// 不能用于状态展示，避免启动中或启动失败时出现虚假开启。
    fn tun_running(&self) -> bool {
        self.tun_switch_state() == SwitchState::On
    }

    /// 所有页面和托盘共用同一个可见状态，避免启动过程中显示为关闭。
    fn tun_switch_state(&self) -> SwitchState {
        tun_visible_state(self.core_state, self.tun_state)
    }

    /// 内核是否允许接受启停操作。
    fn core_operable(&self) -> bool {
        self.core_state != CoreState::Starting
    }

    /// 内核已经运行或正在异步启动；替换 runtime/Geo 数据时两种状态都必须重启。
    fn core_active(&self) -> bool {
        self.core_state != CoreState::Stopped
    }

    /// 生成当前语言下的托盘状态文案；托盘所有权由应用级 AppShell 持有。
    pub(super) fn tray_texts(&self) -> TrayTexts {
        let core = match self.core_state {
            CoreState::Running => t!("tray.running"),
            CoreState::Starting => t!("app.core_starting"),
            CoreState::Stopped => t!("tray.stopped"),
        };
        let system_proxy = if self.system_proxy {
            t!("tray.on")
        } else {
            t!("tray.off")
        };
        let tun = match self.tun_switch_state() {
            SwitchState::On => t!("tray.on"),
            SwitchState::Starting => t!("status.starting"),
            SwitchState::Off => t!("tray.off"),
        };
        TrayTexts {
            tooltip: t!(
                "tray.tooltip",
                core = core,
                system_proxy = system_proxy,
                tun = tun
            )
            .into_owned(),
            open: t!("tray.menu_open").into_owned(),
            quit: t!("tray.menu_quit").into_owned(),
        }
    }

    pub(super) fn palette(&self) -> Palette {
        Palette::for_theme(self.config.theme_preset, self.config.theme)
    }

    pub(super) fn theme_decor(&self) -> ThemeDecor {
        ThemeSpec::of(self.config.theme_preset).decor
    }

    fn select_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Settings {
            self.refresh_autostart_status();
        }
        self.page = page;
        cx.notify();
    }

    /// 后台自启等用户打开窗口后再检查；失败也算已尝试，避免反复请求。
    fn check_startup_updates(&mut self, cx: &mut Context<Self>) {
        if self.startup_update_checked {
            return;
        }
        self.startup_update_checked = true;
        self.check_for_updates(true, cx);
    }

    /// 关于页检查更新：查询仓库正式发布列表，与当前版本比对并拉取所有新版本说明。
    ///
    /// 首次打开窗口静默检查，也可通过按钮手动重查；发现新版本时在侧栏显示 NEW 标志，
    /// 并在关于页逐个展示当前版本之后的全部新版本 release 文档。
    fn check_for_updates(&mut self, silent: bool, cx: &mut Context<Self>) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        // 系统代理已开启且未走 TUN 时优先通过本机代理查询 GitHub，失败后直连兜底。
        let proxy = (self.system_proxy && self.mihomo_running() && !self.tun_running())
            .then(|| {
                self.baseline
                    .as_ref()
                    .map(|baseline| format!("http://127.0.0.1:{}", baseline.mixed_port))
            })
            .flatten();
        let current_version = crate::app::about::effective_current_version().into_owned();
        // 重查期间保留已知更新和已拉取的版本说明，网络失败不能让侧栏标志消失。
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::app::about::check_updates(&current_version, proxy.as_deref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.update_checking = false;
                match result {
                    Ok(outcome) => {
                        let count = outcome.newer_releases.len();
                        this.update_available = count > 0;
                        this.update_releases = outcome.newer_releases;
                        // 每次成功拉取新版本列表后默认只展开最新版本，其余版本保持折叠。
                        this.expanded_update_releases.clear();
                        if let Some(latest_release) = this.update_releases.first() {
                            this.expanded_update_releases
                                .insert(latest_release.tag.clone());
                            // 若远端出现了比本地已下载或已失败记录更新的版本，清除旧状态避免误导。
                            let stale_download = match &this.update_download {
                                crate::app::about::UpdateDownloadState::ReadyToInstall {
                                    version,
                                    ..
                                }
                                | crate::app::about::UpdateDownloadState::Failed {
                                    version, ..
                                } => version != &latest_release.version,
                                _ => false,
                            };
                            if stale_download {
                                this.update_download = crate::app::about::UpdateDownloadState::Idle;
                            }
                        } else if !matches!(
                            this.update_download,
                            crate::app::about::UpdateDownloadState::Downloading { .. }
                        ) {
                            this.update_download = crate::app::about::UpdateDownloadState::Idle;
                        }
                        this.update_status = Some(if count > 0 {
                            let latest = this.update_releases[0].version.clone();
                            log_info!(
                                "update",
                                "发现新版本 v{latest}（共 {count} 个更新版本，当前 v{}）",
                                crate::app::about::effective_current_version()
                            );
                            crate::app::about::UpdateStatus::Available { latest, count }
                        } else if outcome.latest_version.is_some() {
                            crate::app::about::UpdateStatus::UpToDate
                        } else {
                            crate::app::about::UpdateStatus::NoRelease
                        });
                    }
                    Err(_) if silent => {
                        cx.notify();
                        return;
                    }
                    Err(error) => {
                        log_warn!("update", "检查应用更新失败：{error:#}");
                        let raw = format!("{error:#}");
                        let redacted = crate::logging::redact(&raw);
                        this.update_status = Some(crate::app::about::UpdateStatus::Failed(
                            concise_error(&redacted, 160),
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 切换关于页中指定新版本 release 说明的展开/折叠状态。
    pub(super) fn toggle_update_release_expanded(&mut self, tag: String, cx: &mut Context<Self>) {
        if !self.expanded_update_releases.remove(&tag) {
            self.expanded_update_releases.insert(tag);
        }
        cx.notify();
    }

    /// 开始后台下载最新版本安装包，实时把进度同步到左侧边栏，完成后弹窗提醒安装。
    pub(super) fn start_update_download(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.update_download,
            crate::app::about::UpdateDownloadState::Downloading { .. }
        ) {
            return;
        }
        let Some(latest) = self.update_releases.first() else {
            return;
        };
        let Some(asset) = latest.installer_asset.clone() else {
            return;
        };
        let version = latest.version.clone();
        let total = asset.size;
        let expected_sha256 = asset.sha256.clone();
        let requires_elevation = asset.kind.requires_elevation();
        let updates_dir = self.paths.data_dir.join("updates");
        let proxy = (self.system_proxy && self.mihomo_running() && !self.tun_running())
            .then(|| {
                self.baseline
                    .as_ref()
                    .map(|baseline| format!("http://127.0.0.1:{}", baseline.mixed_port))
            })
            .flatten();

        self.update_download_generation = self.update_download_generation.wrapping_add(1);
        let generation = self.update_download_generation;
        self.update_download = crate::app::about::UpdateDownloadState::Downloading {
            version: version.clone(),
            downloaded: 0,
            total,
        };
        log_info!(
            "update",
            "开始下载应用更新 v{version}（{}，{}）",
            asset.name,
            format_bytes(asset.size)
        );
        cx.notify();

        enum DownloadEvent {
            Progress { downloaded: u64, total: u64 },
            Finished(anyhow::Result<std::path::PathBuf>),
        }

        let (sender, receiver) = async_channel::unbounded();
        cx.background_executor()
            .spawn(async move {
                let mut emit = |downloaded, total| {
                    let _ = sender.send_blocking(DownloadEvent::Progress { downloaded, total });
                };
                let result = crate::app::about::download_installer_asset(
                    &asset,
                    &updates_dir,
                    proxy.as_deref(),
                    &mut emit,
                );
                let _ = sender.send_blocking(DownloadEvent::Finished(result));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.update_download_generation != generation {
                            return false;
                        }
                        match event {
                            DownloadEvent::Progress { downloaded, total } => {
                                if let crate::app::about::UpdateDownloadState::Downloading {
                                    downloaded: current_downloaded,
                                    total: current_total,
                                    ..
                                } = &mut this.update_download
                                {
                                    *current_downloaded = downloaded;
                                    *current_total = total;
                                    cx.notify();
                                }
                                true
                            }
                            DownloadEvent::Finished(Ok(installer_path)) => {
                                // 若下载期间重新检查发现最新版本已变化或不再需要更新，放弃弹出过期安装框。
                                let still_latest = this
                                    .update_releases
                                    .first()
                                    .is_some_and(|release| release.version == version);
                                if !still_latest {
                                    log_info!(
                                        "update",
                                        "下载完成时目标版本 v{version} 已过期，跳过安装提示"
                                    );
                                    this.update_download =
                                        crate::app::about::UpdateDownloadState::Idle;
                                    cx.notify();
                                    return false;
                                }
                                log_info!(
                                    "update",
                                    "应用更新 v{version} 下载并校验完成：{}",
                                    installer_path.display()
                                );
                                this.update_download =
                                    crate::app::about::UpdateDownloadState::ReadyToInstall {
                                        version: version.clone(),
                                        installer_path,
                                        size: total,
                                        sha256: expected_sha256.clone(),
                                        requires_elevation,
                                        prompt_open: true,
                                        launching: false,
                                        install_error: None,
                                    };
                                cx.notify();
                                // 下载期间若主窗口已最小化/关闭到托盘，自动拉起窗口以便用户看到确认弹窗。
                                cx.defer(|cx| crate::app::shell::AppShell::open_global(cx));
                                false
                            }
                            DownloadEvent::Finished(Err(error)) => {
                                log_error!("update", "下载应用更新 v{version} 失败：{error:#}");
                                let raw = format!("{error:#}");
                                let redacted = crate::logging::redact(&raw);
                                this.update_download =
                                    crate::app::about::UpdateDownloadState::Failed {
                                        version: version.clone(),
                                        error: concise_error(&redacted, 180),
                                    };
                                cx.notify();
                                false
                            }
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn open_update_install_prompt(&mut self, cx: &mut Context<Self>) {
        if let crate::app::about::UpdateDownloadState::ReadyToInstall {
            prompt_open,
            install_error,
            ..
        } = &mut self.update_download
        {
            *prompt_open = true;
            *install_error = None;
            cx.notify();
        }
    }

    pub(super) fn dismiss_update_install_prompt(&mut self, cx: &mut Context<Self>) {
        if let crate::app::about::UpdateDownloadState::ReadyToInstall {
            prompt_open,
            launching,
            ..
        } = &mut self.update_download
            && !*launching
        {
            *prompt_open = false;
            cx.notify();
        }
    }

    /// 用户确认安装：防双击重入，先复验文件完整性，再拉起平台更新器并经统一路径安全停核退出。
    pub(super) fn confirm_install_update(&mut self, cx: &mut Context<Self>) {
        let (version, installer_path, size, sha256) = match &mut self.update_download {
            crate::app::about::UpdateDownloadState::ReadyToInstall {
                version,
                installer_path,
                size,
                sha256,
                launching,
                install_error,
                ..
            } => {
                if *launching {
                    return;
                }
                *launching = true;
                *install_error = None;
                (
                    version.clone(),
                    installer_path.clone(),
                    *size,
                    sha256.clone(),
                )
            }
            _ => return,
        };

        // 安装前再次校验大小与 SHA-256，防止“稍后安装”期间文件被杀毒清理、损坏或替换。
        if let Err(error) = crate::app::about::verify_installer_file(&installer_path, size, &sha256)
        {
            log_warn!(
                "update",
                "安装前复验 v{version} 更新包失败，切换为可重新下载状态：{error:#}"
            );
            let raw = format!("{error:#}");
            let redacted = crate::logging::redact(&raw);
            self.update_download = crate::app::about::UpdateDownloadState::Failed {
                version,
                error: concise_error(&redacted, 180),
            };
            cx.notify();
            return;
        }

        match crate::platform::launch_update_installer(&installer_path, &self.paths.log_dir) {
            Ok(()) => {
                log_info!(
                    "update",
                    "用户确认安装 v{version}，已拉起更新安装程序，正在退出 Pure Clash"
                );
                cx.notify();
                // 延迟到当前实体 update 结束后执行统一退出（恢复系统代理 + 回收内核 + 退出进程），
                // 避免在实体回调中重入 AppShell。
                cx.defer(|cx| crate::app::shell::AppShell::quit_global(cx));
            }
            Err(error) => {
                log_error!("update", "启动更新安装程序失败：{error:#}");
                let raw = format!("{error:#}");
                let redacted = crate::logging::redact(&raw);
                if let crate::app::about::UpdateDownloadState::ReadyToInstall {
                    launching,
                    install_error,
                    ..
                } = &mut self.update_download
                {
                    *launching = false;
                    *install_error = Some(concise_error(&redacted, 180));
                }
                cx.notify();
            }
        }
    }

    /// 设置页显式更新三份 Geo 数据；下载与哈希计算全部放到后台线程。
    ///
    /// 更新模块先固定官方 release 分支提交，再完整下载并原子提交同一快照。
    /// 运行中的 Mihomo 会在成功切换后重启，确保新规则库立即生效。
    fn update_geodata(&mut self, cx: &mut Context<Self>) {
        if self.geodata_updating {
            return;
        }
        self.geodata_updating = true;
        self.geodata_status = None;
        let paths = self.paths.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::mihomo::geodata::update_from_official(&paths) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.geodata_updating = false;
                match result {
                    Ok(UpdateOutcome::UpToDate(info)) => {
                        this.geodata_info = info;
                        this.geodata_status = Some(tr("settings.geodata_up_to_date"));
                    }
                    Ok(UpdateOutcome::Updated(info)) => {
                        let revision = short_revision(&info.revision);
                        let restart_required = this.core_active();
                        this.geodata_info = info;
                        log_info!(
                            "geodata",
                            "Geo 数据已更新到 {revision}{}",
                            if restart_required {
                                "，重启内核生效"
                            } else {
                                ""
                            }
                        );
                        this.geodata_status = Some(SharedString::from(if restart_required {
                            t!("settings.geodata_updated_reloaded", revision = revision)
                                .into_owned()
                        } else {
                            t!("settings.geodata_updated", revision = revision).into_owned()
                        }));
                        if restart_required {
                            this.restart_core(cx);
                        }
                    }
                    Err(error) => {
                        log_error!("geodata", "更新 Geo 数据失败：{error:#}");
                        this.geodata_status = Some(SharedString::from(
                            t!(
                                "settings.geodata_update_failed",
                                error = concise_error(&format!("{error:#}"), 180)
                            )
                            .into_owned(),
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 展开或收起设置页中的界面字体选择器；首次展开时懒加载系统已安装字体列表。
    pub(super) fn toggle_font_picker(&mut self, cx: &mut Context<Self>) {
        self.font_picker_open = !self.font_picker_open;
        if self.font_picker_open && self.available_fonts.is_none() {
            self.available_fonts = Some(crate::platform::list_ui_font_families(cx));
        }
        cx.notify();
    }

    /// 清空字体选择器中的搜索词。
    pub(super) fn clear_font_search(&mut self, cx: &mut Context<Self>) {
        self.font_search_input
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        cx.notify();
    }

    /// 设置自定义界面字体并即时生效；`None` 表示恢复自动默认，落盘失败时完整回滚。
    pub(super) fn set_font_family(&mut self, family: Option<String>, cx: &mut Context<Self>) {
        let normalized = crate::config::normalize_font_family(family.as_deref());
        if self.config.font_family == normalized {
            return;
        }
        let previous = std::mem::replace(&mut self.config.font_family, normalized);
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.font_family = previous;
            log_warn!("app", "保存界面字体配置失败：{error:#}");
            return;
        }
        crate::platform::set_ui_font_family(self.config.font_family.as_deref(), cx);
        log_info!(
            "app",
            "界面字体已切换为 {}",
            self.config.font_family.as_deref().unwrap_or("自动默认")
        );
        cx.notify();
    }

    /// 切换主题预设并立即持久化；写入失败时完整回滚，保留当前明暗模式。
    fn set_theme_preset(&mut self, preset: ThemePreset, cx: &mut Context<Self>) {
        if self.config.theme_preset == preset {
            return;
        }
        let previous = self.config.theme_preset;
        self.config.theme_preset = preset;

        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.theme_preset = previous;
            log_warn!("app", "保存主题预设配置失败：{error:#}");
            return;
        }

        cx.notify();
    }

    /// 标题栏和设置页共用同一主题状态，确保两个入口始终同步。
    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let previous = self.config.theme;
        self.config.theme = previous.toggled();

        if let Err(error) = self.config.save(&self.paths.config_file) {
            // 写入失败时恢复旧值，避免界面状态与磁盘配置不一致。
            self.config.theme = previous;
            log_warn!("app", "保存主题配置失败：{error:#}");
            return;
        }

        cx.notify();
    }

    /// 语言切换立即更新全局 locale 和主配置，保存失败时完整回滚。
    fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.set_language(self.config.language.toggled(), cx);
    }

    /// 登录自启开关直接修改平台配置；只有系统调用成功后才更新界面状态。
    fn toggle_autostart(&mut self, cx: &mut Context<Self>) {
        if !self.autostart_available {
            return;
        }
        let enabled = !self.autostart_enabled;
        match set_autostart(enabled) {
            Ok(()) => {
                self.autostart_enabled = enabled;
                log_info!(
                    "autostart",
                    "登录自启已{}",
                    if enabled { "开启" } else { "关闭" }
                );
                self.integration_error = None;
            }
            Err(error) => {
                log_error!("autostart", "设置登录自启失败：{error:#}");
                self.integration_error = Some(
                    t!(
                        "app.autostart_failed",
                        error = concise_error(&format!("{error:#}"), 160)
                    )
                    .into_owned(),
                );
            }
        }
        cx.notify();
    }

    /// 每次进入设置页重新读取平台注册，外部启动管理器的修改不会被缓存状态覆盖。
    fn refresh_autostart_status(&mut self) {
        match autostart_status() {
            Ok(AutoStartStatus::Enabled) => {
                self.autostart_enabled = true;
                self.autostart_available = true;
            }
            Ok(AutoStartStatus::Disabled) => {
                self.autostart_enabled = false;
                self.autostart_available = true;
            }
            Ok(AutoStartStatus::Unavailable) => {
                self.autostart_enabled = false;
                self.autostart_available = false;
            }
            Err(error) => {
                // 短暂读取失败时保留上次状态，避免把已启用误画成关闭。
                log_warn!("autostart", "刷新登录自启状态失败：{error:#}");
            }
        }
    }

    /// 用户明确打开窗口后，Linux 后续启用 TUN 可以弹出 polkit；登录自启本身
    /// 已经启动普通内核或通过现有服务启动 TUN，不在这里补发内核启动。
    fn allow_interactive_elevation(&mut self) {
        self.interactive_elevation_allowed = true;
    }

    fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        if language == self.config.language {
            return;
        }

        let previous = self.config.language;
        self.config.language = language;
        rust_i18n::set_locale(language.code());

        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.language = previous;
            rust_i18n::set_locale(previous.code());
            log_warn!("app", "保存语言配置失败：{error:#}");
            return;
        }

        // 更新结果文案绑定生成时的 locale，切换语言后清空以避免混合显示。
        self.geodata_status = None;
        // 输入框占位文案在实体创建时固定，语言切换后按新 locale 更新。
        self.profile_form_name = cx.new(|cx| TextInput::new(t!("profiles.name_placeholder"), cx));
        self.profile_form_url = cx.new(|cx| TextInput::new(t!("profiles.url_placeholder"), cx));
        self.proxies_search.update(cx, |input, cx| {
            input.set_placeholder(t!("proxy.search_placeholder"), cx);
        });
        self.connections_search.update(cx, |input, cx| {
            input.set_placeholder(t!("connections.search_placeholder"), cx);
        });
        self.proxy_bypass_input.update(cx, |input, cx| {
            input.set_placeholder(t!("settings.proxy_bypass_placeholder"), cx);
        });
        self.tun_exclude_input.update(cx, |input, cx| {
            input.set_placeholder(t!("settings.tun_exclude_placeholder"), cx);
        });
        self.font_search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("settings.font_search_placeholder"), cx);
        });
        cx.notify();
    }

    fn toggle_core(&mut self, cx: &mut Context<Self>) {
        if self.mihomo_running() {
            log_info!("core", "用户请求停止内核");
            // 系统代理指向本机内核端口，停内核前先恢复用户原有代理设置。
            self.disable_system_proxy();
            self.stop_core();
            // TUN 由内核承载，内核停止即失效；同步回退避免界面与下次启动
            // 仍显示/启用已停止的 TUN。
            if let Err(error) = self.revert_tun(cx) {
                log_error!("tun", "停止内核时回退 TUN 配置失败：{error:#}");
                self.integration_error = Some(concise_error(&format!("{error:#}"), 180));
            }
        } else {
            self.start_core(cx);
        }
        cx.notify();
    }

    /// 启动内核：Windows 在独立线程完成配置校验与 UAC，避免重入 GPUI 更新回调。
    ///
    /// `ShellExecuteExW(runas)` 会运行嵌套消息循环；若在 GPUI 实体更新回调里同步
    /// 调用，连接轮询等前台任务可能重入 `App` 并触发 `RefCell already borrowed`。
    /// Linux 的 pdeathsig 与创建进程的线程生命周期绑定，仍保持当前线程启动。
    fn start_core(&mut self, cx: &mut Context<Self>) {
        if !self.core_operable() || self.mihomo_process.is_some() {
            return;
        }
        let reservation = if let Some(baseline) = self.baseline.as_mut() {
            match profile::prepare_subscription_direct_startup(
                &self.paths,
                baseline,
                &self.config.mihomo_version,
                self.active_profile.as_deref(),
            ) {
                Ok(reservation) => reservation,
                Err(error) => {
                    log_error!("core", "准备订阅直连入口失败：{error:#}");
                    // 重启路径不会提前关闭系统代理；启动中止时必须恢复，避免残留指向死端口。
                    self.disable_system_proxy();
                    self.mihomo_error = Some(
                        t!(
                            "app.core_start_failed",
                            error = concise_error(&format!("{error:#}"), 180)
                        )
                        .into_owned(),
                    );
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        self.subscription_direct_ready = false;
        self.core_start_generation = self.core_start_generation.wrapping_add(1);
        let generation = self.core_start_generation;
        self.core_state = CoreState::Starting;
        self.tun_state = if self.tun_configured {
            SwitchState::Starting
        } else {
            SwitchState::Off
        };
        self.mihomo_error = None;
        cx.notify();

        let paths = self.paths.clone();
        let version = self.config.mihomo_version.clone();
        let config_file = self.paths.runtime_mihomo_config_file.clone();
        // TUN 需要系统网络权限；UAC/polkit 弹窗即用户的显式授权。
        let elevated = self.tun_configured;
        let allow_interactive_elevation = self.interactive_elevation_allowed;
        log_info!(
            "core",
            "发起内核启动（版本 {}{}，runtime {}）",
            version,
            if elevated { "，提权/TUN" } else { "" },
            config_file.display()
        );
        // Mihomo 需要自行绑定端口；释放到绑定之间仍可能被抢占，启动后还要检查实际转发。
        drop(reservation);

        #[cfg(target_os = "windows")]
        {
            let (sender, receiver) = async_channel::bounded(1);
            let thread = std::thread::Builder::new()
                .name("pure-clash-kernel-start".to_owned())
                .spawn(move || {
                    let result = MihomoProcess::start(
                        &paths,
                        &version,
                        &config_file,
                        elevated,
                        allow_interactive_elevation,
                    );
                    // 应用已退出时接收端会关闭；result 的 Drop 会回收已启动的内核。
                    let _ = sender.send_blocking(result);
                });
            if let Err(error) = thread {
                self.finish_core_start(
                    generation,
                    Err(anyhow::anyhow!("无法创建内核启动线程：{error}")),
                    cx,
                );
                return;
            }
            cx.spawn(async move |this, cx| {
                let result = receiver
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("内核启动线程未返回结果")));
                let _ = this.update(cx, |this, cx| {
                    this.finish_core_start(generation, result, cx);
                });
            })
            .detach();
        }

        #[cfg(not(target_os = "windows"))]
        {
            let result = MihomoProcess::start(
                &paths,
                &version,
                &config_file,
                elevated,
                allow_interactive_elevation,
            );
            self.finish_core_start(generation, result, cx);
        }
    }

    /// 提交一次内核启动结果；过期结果会随 `MihomoProcess::Drop` 立即终止。
    fn finish_core_start(
        &mut self,
        generation: u64,
        result: anyhow::Result<MihomoProcess>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.core_start_generation || self.core_state != CoreState::Starting {
            drop(result);
            if self.core_restart_pending && self.core_state == CoreState::Starting {
                // 等旧启动线程完整返回并回收进程后，再按最新 runtime 发起唯一一次启动。
                self.core_restart_pending = false;
                self.core_state = CoreState::Stopped;
                self.start_core(cx);
            }
            return;
        }
        match result {
            Ok(process) => {
                let pid = process.pid();
                log_info!(
                    "core",
                    "内核进程已创建（pid {}）",
                    pid.map(|pid| pid.to_string())
                        .unwrap_or_else(|| "未知".into())
                );
                self.mihomo_process = Some(process);
                self.mihomo_error = None;
                self.spawn_readiness_probe(generation, cx);
            }
            Err(error) => {
                self.mihomo_process = None;
                self.core_state = CoreState::Stopped;
                self.tun_state = SwitchState::Off;
                // 提权启动被拒绝（用户取消 UAC/polkit）或校验失败时，回退关闭 TUN
                // 并以普通权限重新拉起内核，保证用户始终有可用代理。
                if self.tun_configured {
                    log_warn!(
                        "tun",
                        "TUN 内核启动失败，回退关闭 TUN 并重启普通内核：{error:#}"
                    );
                    let fallback_message = tun_reverted_error(&error);
                    if let Err(revert_error) = self.revert_tun(cx) {
                        log_error!("tun", "回退 TUN 配置失败：{revert_error:#}");
                        // 无法回退重启普通内核，释放托管中的系统代理以免流量落到死端口。
                        self.disable_system_proxy();
                        self.integration_error = Some(concise_error(
                            &format!("{fallback_message}；回退配置失败：{revert_error:#}"),
                            220,
                        ));
                    } else {
                        self.integration_error = Some(fallback_message);
                        self.start_core(cx);
                    }
                    cx.notify();
                    return;
                }
                let detail = concise_error(&format!("{error:#}"), 240);
                // 失败详情写入日志前由日志层统一脱敏（URL 只留 host、token 掩码），
                // 界面仍展示完整原因。
                log_error!("core", "启动 Mihomo 失败：{error:#}");
                self.disable_system_proxy();
                self.mihomo_error = Some(t!("app.core_start_failed", error = detail).into_owned());
            }
        }
        cx.notify();
    }

    /// 内核就绪后核对 TUN 是否真实生效。
    ///
    /// 内核在缺少系统网络权限或平台 TUN 能力时会静默降级继续运行，界面不能
    /// 假装 TUN 已开启：未生效时自动回退关闭并重启内核，明确提示原因。
    fn verify_tun_effective(&mut self, generation: u64, cx: &mut Context<Self>) {
        if !self.tun_configured {
            return;
        }
        let Some(controller) = self.controller() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let background = cx.background_executor().clone();
            let result = async {
                // Windows 首次创建 Wintun 网卡可能超过 3 秒；初始化中返回的
                // tun.enable=false 不能立即判为失败。用单调时钟给足 30 秒，
                // 避免按次数重试时把每次 HTTP 超时叠加成数分钟；其他平台保持 3 秒。
                // 不记录完整响应，避免配置中的敏感字段进入日志。
                let started = std::time::Instant::now();
                let timeout = std::time::Duration::from_secs(if cfg!(target_os = "windows") {
                    30
                } else {
                    3
                });
                let mut attempt = 0;
                let mut last_log = std::time::Duration::ZERO;
                let mut last_error = None;
                log_info!("tun", "开始确认 TUN 状态（启动代次 {generation}，等待窗口 {} 秒，间隔 300ms）", timeout.as_secs());
                while started.elapsed() < timeout {
                    // 每轮检查代次：停止或切换配置后及时结束旧探针，避免等待期内
                    // 多个探针对新内核重复请求或写入误导日志。
                    let active = this.update(cx, |this, _| {
                        generation == this.core_start_generation && this.tun_state == SwitchState::Starting
                    }).unwrap_or(false);
                    if !active { return Ok(()); }
                    attempt += 1;
                    let controller = controller.clone();
                    let snapshot = background.spawn(async move { controller.configs() }).await;
                    let active = this.update(cx, |this, _| {
                        generation == this.core_start_generation && this.tun_state == SwitchState::Starting
                    }).unwrap_or(false);
                    if !active { return Ok(()); }
                    let elapsed = started.elapsed();
                    let log_progress = attempt == 1 || elapsed.saturating_sub(last_log) >= std::time::Duration::from_secs(5);
                    match snapshot {
                        Ok(config) => {
                            // 持续等待每 5 秒留一条进度，成功/错误恢复立即记录。
                            let recovered = last_error.take().is_some();
                            if config.tun_enabled || log_progress || recovered {
                                log_info!("tun", "TUN 状态检查 #{attempt}（代次 {generation}，累计 {}ms）：tun.enable={}", elapsed.as_millis(), config.tun_enabled);
                                last_log = elapsed;
                            }
                            if config.tun_enabled {
                                return Ok(());
                            }
                        }
                        Err(error) => {
                            let error = format!("{error:#}");
                            if log_progress || last_error.as_ref() != Some(&error) {
                                log_warn!("tun", "TUN 状态检查 #{attempt}（代次 {generation}，累计 {}ms）请求失败：{error}", elapsed.as_millis());
                                last_log = elapsed;
                            }
                            last_error = Some(error);
                        }
                    }
                    // 不在窗口尾部多等一次完整间隔；正在进行的 HTTP 请求仍受
                    // controller 的 3 秒超时约束，最坏总时长约为窗口加一次请求。
                    let remaining = timeout.saturating_sub(started.elapsed());
                    if !remaining.is_zero() {
                        background.timer(remaining.min(std::time::Duration::from_millis(300))).await;
                    }
                }
                log_warn!("tun", "TUN 确认窗口结束（代次 {generation}，累计 {}ms），Windows 初始化错误请检查 log/tun-kernel.log", started.elapsed().as_millis());
                anyhow::bail!("Mihomo controller 未确认 TUN 已生效")
            }.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.core_start_generation || this.tun_state != SwitchState::Starting {
                    return;
                }
                let Err(error) = result else {
                    // 只有 controller 明确返回开启，界面和托盘才显示 TUN 已生效。
                    log_info!("tun", "controller 确认 TUN 已生效");
                    this.tun_state = SwitchState::On;
                    this.verify_subscription_direct(generation, cx);
                    cx.notify();
                    return;
                };
                if !this.tun_configured {
                    return;
                }
                // 即使回退文件写入失败，也结束过渡态，允许用户重试。
                this.tun_state = SwitchState::Off;
                // 回退事务会校验并原子写入关闭 TUN 的配置，运行中自动重启内核。
                log_warn!("tun", "controller 未确认 TUN 生效，自动回退关闭：{error:#}");
                let message = tun_reverted_error(&error);
                // 挂在 integration_error 上：内核重启成功的就绪探针会清掉 mihomo_error。
                this.integration_error = Some(match this.revert_tun(cx) {
                    Ok(()) => message,
                    Err(revert_error) => {
                        log_error!("tun", "回退 TUN 配置失败：{revert_error:#}");
                        concise_error(&format!("{message}；回退配置失败：{revert_error:#}"), 220)
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn verify_subscription_direct(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(baseline) = self.baseline.as_ref() else {
            return;
        };
        let controller = Controller::new(baseline);
        let proxy = baseline.subscription_direct_proxy_url();
        cx.spawn(async move |this, cx| {
            let background = cx.background_executor().clone();
            let started = std::time::Instant::now();
            loop {
                let active = this
                    .update(cx, |this, _| {
                        generation == this.core_start_generation && this.tun_running()
                    })
                    .unwrap_or(false);
                if !active {
                    return;
                }
                let controller = controller.clone();
                let proxy = proxy.clone();
                let result = background
                    .spawn(async move { controller.check_subscription_direct(&proxy) })
                    .await;
                if result.is_ok() || started.elapsed() >= std::time::Duration::from_secs(3) {
                    let _ = this.update(cx, |this, cx| {
                        if generation != this.core_start_generation || !this.tun_running() {
                            return;
                        }
                        this.subscription_direct_ready = result.is_ok();
                        if let Err(error) = result {
                            // 专用入口失败不关闭已工作的 TUN，但禁止把普通系统请求当成直连重试。
                            log_warn!("profile", "订阅直连入口检查失败：{error:#}");
                            this.integration_error =
                                Some(t!("profiles.direct_unavailable").into_owned());
                        }
                        cx.notify();
                    });
                    return;
                }
                background
                    .timer(std::time::Duration::from_millis(100))
                    .await;
            }
        })
        .detach();
    }

    /// 后台轮询 controller `/version`；就绪后拉取运行模式与代理组。
    fn spawn_readiness_probe(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(controller) = self.controller() else {
            self.core_state = CoreState::Running;
            self.restore_system_proxy_if_configured();
            return;
        };
        cx.spawn(async move |this, cx| {
            let background = cx.background_executor().clone();
            let probe = {
                let timer = background.clone();
                background.spawn(async move {
                    for _ in 0..50 {
                        if controller.version().is_ok() {
                            return Ok(());
                        }
                        timer.timer(std::time::Duration::from_millis(100)).await;
                    }
                    Err(anyhow::anyhow!("等待 Mihomo controller 超时"))
                })
            };
            let result = probe.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.core_start_generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        log_info!("core", "controller 就绪，内核进入运行状态");
                        this.core_state = CoreState::Running;
                        this.mihomo_error = None;
                        this.fetch_runtime_state(cx);
                        this.verify_tun_effective(generation, cx);
                        this.restore_system_proxy_if_configured();
                    }
                    Err(error) => {
                        // 内核未能就绪：先恢复代理设置再回收进程，避免流量断在死端口上。
                        log_error!("core", "等待 Mihomo controller 就绪超时：{error:#}");
                        this.disable_system_proxy();
                        this.stop_core();
                        // TUN 开启时最常见的失败原因是缺少系统授权或平台 TUN 能力，
                        // 自动回退到无 TUN 的配置并重新拉起内核，保证用户有可用代理。
                        let mut fallback_error = None;
                        if this.tun_configured {
                            // 回退事务会校验并原子写入关闭 TUN 的配置，再拉起普通内核。
                            match this.revert_tun(cx) {
                                Ok(()) => this.start_core(cx),
                                Err(revert_error) => {
                                    log_error!("tun", "TUN 回退配置失败：{revert_error:#}");
                                    fallback_error = Some(concise_error(
                                        &format!("TUN 回退配置失败：{revert_error:#}"),
                                        180,
                                    ));
                                }
                            }
                        }
                        let start_error = t!(
                            "app.core_start_failed",
                            error = concise_error(&format!("{error:#}"), 160)
                        )
                        .into_owned();
                        this.integration_error = Some(match fallback_error {
                            Some(fallback_error) => {
                                concise_error(&format!("{start_error}；{fallback_error}"), 240)
                            }
                            None => start_error,
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// controller 客户端；基线缺失时在线功能不可用。
    fn controller(&self) -> Option<Controller> {
        self.baseline.as_ref().map(Controller::new)
    }

    /// 后台拉取运行模式与代理组；内核未运行时忽略。
    fn fetch_runtime_state(&mut self, cx: &mut Context<Self>) {
        self.sync_runtime_state(true, cx);
    }

    /// 首次加载、手动刷新及配置切换重读文件；后台轮询沿用配置元数据。
    fn sync_runtime_state(&mut self, refresh_metadata: bool, cx: &mut Context<Self>) {
        if !self.mihomo_running() || self.proxies_loading || self.node_switching {
            return;
        }
        let Some(controller) = self.controller() else {
            return;
        };
        let runtime_config = self.paths.runtime_mihomo_config_file.clone();
        let refresh_metadata = refresh_metadata || self.proxy_group_order.is_none();
        let selections = self.config.selected_nodes.clone();
        let generation = self.core_start_generation;
        self.proxies_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let snapshot = cx.background_executor().spawn(async move {
                // 客户端持久化不依赖内核 cache.db，普通内核和 Linux TUN 服务均适用。
                controller.restore_proxy_selections(&selections)?;
                let config = controller.configs()?;
                let proxies = controller.proxies(config.mode)?;
                let metadata = refresh_metadata.then(|| {
                    (
                        read_proxy_group_order(&runtime_config),
                        // 节点接入信息（协议/服务器/端口）来自 runtime.yaml，供概览页展示。
                        read_node_endpoints(&runtime_config),
                    )
                });
                Ok::<_, anyhow::Error>((config, proxies, metadata))
            });
            let result = snapshot.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.core_start_generation || !this.mihomo_running() {
                    return;
                }
                this.proxies_loading = false;
                match result {
                    Ok((config, mut proxies, metadata)) => {
                        if let Some((order, endpoints)) = metadata {
                            this.proxy_group_order = Some(order);
                            this.node_endpoints = endpoints;
                        }
                        // controller 返回无序映射，分组仍按订阅定义顺序展示。
                        order_groups(
                            &mut proxies.groups,
                            this.proxy_group_order.as_deref().unwrap_or_default(),
                        );
                        this.mode = ProxyMode::from_controller(config.mode);
                        this.groups = proxies.groups;
                        if this.runtime_state_failing {
                            this.runtime_state_failing = false;
                            // 只清理由本次同步恢复的错误，不覆盖用户其他操作的提示。
                            if this.proxy_error.as_deref()
                                == Some(t!("proxy.nodes_restore_failed").as_ref())
                            {
                                this.proxy_error = None;
                            }
                            log_info!("controller", "controller 运行配置请求恢复正常");
                        }
                    }
                    Err(error) => {
                        this.proxy_error = Some(t!("proxy.nodes_restore_failed").into_owned());
                        // 轮询失败只做边沿记录：从成功转入失败记一条 warn，
                        // 恢复时记一条 info，避免刷屏。
                        if !this.runtime_state_failing {
                            this.runtime_state_failing = true;
                            log_warn!("controller", "拉取 controller 状态失败：{error:#}");
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 持续同步分组成员和已选节点，避免界面停留在 provider 加载前的 COMPATIBLE 快照。
    fn spawn_proxy_poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROXIES_POLL_INTERVAL).await;
                if this
                    .update(cx, |this, cx| {
                        // 复用代理加载互斥与启动代次校验；恢复记忆节点不能与用户操作竞态。
                        if this.mihomo_running() && !this.profile_actions_locked() {
                            this.sync_runtime_state(false, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// 实时连接与流量轮询：内核运行期间每秒拉取一次 /connections 快照。
    ///
    /// 任务随应用常驻，内核停止时只跳过拉取，无需在启停路径上管理生命周期；
    /// 应用实体释放后循环自动退出。网速由相邻快照的累计字节数差分得出。
    fn spawn_connection_poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(CONNECTIONS_POLL_INTERVAL)
                    .await;
                let target = this
                    .update(cx, |this, _| {
                        this.mihomo_running()
                            .then(|| {
                                this.controller()
                                    .map(|controller| (this.core_start_generation, controller))
                            })
                            .flatten()
                    })
                    .ok()
                    .flatten();
                let Some((generation, controller)) = target else {
                    continue;
                };
                let snapshot = cx
                    .background_executor()
                    .spawn(async move { controller.connections() })
                    .await;
                let applied = this.update(cx, |this, cx| {
                    // 快照返回时内核可能已停止或切换到新代次；丢弃过期快照，避免误判新内核崩溃或产生虚假流量尖峰。
                    if this.mihomo_running() && this.core_start_generation == generation {
                        match snapshot {
                            Ok(data) => {
                                if this.connections_failing {
                                    this.connections_failing = false;
                                    log_info!("controller", "controller 连接轮询恢复正常");
                                }
                                this.apply_connections(data);
                            }
                            Err(error) => {
                                // controller 短暂不可达时只清零流量；若受管进程也已
                                // 退出，则立即撤销所有依赖内核的真实运行状态。
                                let process_running = this
                                    .mihomo_process
                                    .as_mut()
                                    .is_some_and(MihomoProcess::is_running);
                                if process_running {
                                    if !this.connections_failing {
                                        this.connections_failing = true;
                                        log_warn!(
                                            "controller",
                                            "连接轮询失败（内核进程仍在运行）：{error:#}"
                                        );
                                    }
                                    this.clear_live_traffic();
                                } else {
                                    log_error!(
                                        "core",
                                        "受管内核进程意外退出，自动恢复系统代理并停止内核"
                                    );
                                    this.disable_system_proxy();
                                    this.stop_core();
                                    this.integration_error =
                                        Some(t!("app.core_stopped_unexpectedly").into_owned());
                                }
                            }
                        }
                    }
                    cx.notify();
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 应用连接快照并差分出实时网速；内核重启后累计值变小，差分自然归零。
    fn apply_connections(&mut self, snapshot: ConnectionsSnapshot) {
        self.traffic_down_speed = snapshot.download_total.saturating_sub(self.download_total);
        self.traffic_up_speed = snapshot.upload_total.saturating_sub(self.upload_total);
        self.push_traffic_sample(self.traffic_down_speed, self.traffic_up_speed);
        self.download_total = snapshot.download_total;
        self.upload_total = snapshot.upload_total;
        self.connections = snapshot.connections;
    }

    /// 记录当前秒速率采样，超出上限时淘汰最早样本。
    fn push_traffic_sample(&mut self, down: u64, up: u64) {
        if self.traffic_history.len() >= TRAFFIC_HISTORY_CAPACITY {
            self.traffic_history.pop_front();
        }
        self.traffic_history.push_back(TrafficSample { down, up });
    }

    /// controller 不可达时清空实时数据；下次成功快照会重新建立基准。
    fn clear_live_traffic(&mut self) {
        self.traffic_down_speed = 0;
        self.traffic_up_speed = 0;
        self.push_traffic_sample(0, 0);
        self.connections.clear();
    }

    /// 关闭单条连接：先乐观移除，失败时提示；下一拍轮询会带回真实状态。
    fn close_connection(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(controller) = self.controller() else {
            return;
        };
        self.connections.retain(|connection| connection.id != id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.close_connection(&id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    log_warn!("controller", "关闭单个连接失败：{error:#}");
                    this.integration_error = Some(concise_error(&format!("{error:#}"), 160));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 关闭全部连接。
    fn close_all_connections(&mut self, cx: &mut Context<Self>) {
        let Some(controller) = self.controller() else {
            return;
        };
        self.connections.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.close_all_connections() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    log_warn!("controller", "关闭全部连接失败：{error:#}");
                    this.integration_error = Some(concise_error(&format!("{error:#}"), 160));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 点击连接页表头切换排序列与方向（列默认方向 -> 反向 -> 恢复时间倒序）。
    fn toggle_connection_sort(
        &mut self,
        column: crate::app::connections::ConnectionSortColumn,
        cx: &mut Context<Self>,
    ) {
        self.connection_sort =
            crate::app::connections::ConnectionSort::toggled(self.connection_sort, column);
        cx.notify();
    }

    /// 清空代理页节点搜索筛选关键词，并恢复原有分组折叠状态。
    fn clear_proxies_search(&mut self, cx: &mut Context<Self>) {
        self.proxies_search_collapsed.clear();
        self.proxies_search
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        cx.notify();
    }

    /// 清空连接页搜索筛选关键词。
    fn clear_connections_search(&mut self, cx: &mut Context<Self>) {
        self.connections_search
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        cx.notify();
    }

    /// 节点当前展示的延迟：手动测速结果优先，其次取 /proxies 自带的历史值。
    /// 返回 `Some(None)` 表示最近一次手动测速失败（超时/拒绝）。
    fn node_delay(&self, node: &NodeSnapshot) -> Option<Option<u64>> {
        if self.delay_testing.contains(&node.name) {
            return None;
        }
        if self.node_delay_failures.contains(&node.name) {
            return Some(None);
        }
        Some(Some(
            self.node_delays.get(&node.name).copied().or(node.delay)?,
        ))
    }

    /// 对策略组内全部节点测速：结果覆盖历史缓存，未返回的节点按失败处理。
    fn test_group_delay(&mut self, name: String, cx: &mut Context<Self>) {
        let group_key = format!("group:{name}");
        if !self.mihomo_running() || self.delay_testing.contains(&group_key) {
            return;
        }
        let Some(group) = self.groups.iter().find(|group| group.name == name) else {
            return;
        };
        let nodes: Vec<String> = group.nodes.iter().map(|node| node.name.clone()).collect();
        if nodes.is_empty() {
            return;
        }
        let Some(controller) = self.controller() else {
            return;
        };
        let generation = self.core_start_generation;
        self.delay_testing.insert(group_key.clone());
        for node in &nodes {
            self.delay_testing.insert(node.clone());
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.group_delay(&name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.delay_testing.remove(&group_key);
                for node in &nodes {
                    this.delay_testing.remove(node);
                }
                if this.core_start_generation != generation || !this.mihomo_running() {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(delays) => {
                        for node in &nodes {
                            match delays.get(node) {
                                Some(delay) => {
                                    this.node_delays.insert(node.clone(), *delay);
                                    this.node_delay_failures.remove(node);
                                }
                                // 本轮未返回即失败；失败状态让节点显示超时而非旧值。
                                None => {
                                    this.node_delays.remove(node);
                                    this.node_delay_failures.insert(node.clone());
                                }
                            }
                        }
                    }
                    Err(error) => {
                        log_debug!("proxy", "分组延迟测试失败：{error:#}");
                        this.integration_error = Some(concise_error(&format!("{error:#}"), 160));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 对单个节点测速。
    fn test_node_delay(&mut self, name: String, cx: &mut Context<Self>) {
        if !self.mihomo_running() || self.delay_testing.contains(&name) {
            return;
        }
        let Some(controller) = self.controller() else {
            return;
        };
        let generation = self.core_start_generation;
        self.delay_testing.insert(name.clone());
        let node_name = name.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.proxy_delay(&name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.delay_testing.remove(&node_name);
                if this.core_start_generation != generation || !this.mihomo_running() {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(delay) => {
                        this.node_delays.insert(node_name.clone(), delay);
                        this.node_delay_failures.remove(&node_name);
                    }
                    Err(_) => {
                        this.node_delays.remove(&node_name);
                        this.node_delay_failures.insert(node_name);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 分组当前是否展开：用户手动切换优先，未手动操作过的组走自动折叠规则。
    fn group_expanded(&self, group: &GroupSnapshot) -> bool {
        self.group_expanded
            .get(&group.name)
            .copied()
            .unwrap_or_else(|| group_auto_expanded(&self.groups, &group.name))
    }

    /// 搜索筛选期间分组默认展开，便于直接查看匹配结果；用户手动收起记录在独立集合中。
    fn group_expanded_in_search(&self, group: &GroupSnapshot) -> bool {
        !self.proxies_search_collapsed.contains(&group.name)
    }

    /// 搜索筛选期间点击分组标题切换临时折叠，不影响常规模式下的 `group_expanded`。
    fn toggle_group_expanded_in_search(&mut self, name: String, cx: &mut Context<Self>) {
        if !self.proxies_search_collapsed.remove(&name) {
            self.proxies_search_collapsed.insert(name);
        }
        cx.notify();
    }

    /// 点击分组标题切换折叠；手动状态跨刷新保留，切换配置后按组名继续生效。
    fn toggle_group_expanded(&mut self, name: String, cx: &mut Context<Self>) {
        if let Some(group) = self.groups.iter().find(|group| group.name == name) {
            let expanded = !self.group_expanded(group);
            self.group_expanded.insert(name, expanded);
            cx.notify();
        }
    }

    /// 分组当前渲染的节点数：默认首页，点过“显示更多”后按页累加。
    fn group_rendered_count(&self, group: &GroupSnapshot) -> usize {
        self.group_page
            .get(&group.name)
            .copied()
            .map_or(PROXY_NODE_PAGE_SIZE, |count| count.min(group.nodes.len()))
    }

    /// “显示更多”翻页：在当前渲染数上加一页，封顶到节点总数。
    fn show_more_nodes(&mut self, name: String, cx: &mut Context<Self>) {
        if let Some(group) = self.groups.iter().find(|group| group.name == name) {
            let next =
                (self.group_rendered_count(group) + PROXY_NODE_PAGE_SIZE).min(group.nodes.len());
            self.group_page.insert(name, next);
            cx.notify();
        }
    }

    /// 重启内核并重新拉取状态；配置切换后的真实生效路径。
    fn restart_core(&mut self, cx: &mut Context<Self>) {
        if self.core_state == CoreState::Starting && self.mihomo_process.is_none() {
            // UAC/校验线程无法安全强制取消；使其结果过期，并把多次重启合并为一次。
            self.core_start_generation = self.core_start_generation.wrapping_add(1);
            self.core_restart_pending = true;
            cx.notify();
            return;
        }
        log_info!("core", "重启内核以应用新配置");
        self.stop_core();
        self.start_core(cx);
        cx.notify();
    }

    /// 回收 Mihomo 子进程；托盘退出和窗口内停止按钮共用同一条路径。
    ///
    /// 注意：配置切换（restart_core）也走这里，系统代理保持托管不中断，
    /// 仅在真实停机路径（手动停止/退出/内核失联）由调用方恢复代理设置。
    pub(crate) fn stop_core(&mut self) {
        // 让仍在 UAC/校验线程中的启动结果失效；结果返回后由 Drop 自动回收。
        self.core_start_generation = self.core_start_generation.wrapping_add(1);
        self.core_restart_pending = false;
        let stop_result = self.mihomo_process.take().map(|mut process| process.stop());

        self.core_state = CoreState::Stopped;
        self.tun_state = SwitchState::Off;
        self.subscription_direct_ready = false;
        if let Some(Err(error)) = stop_result {
            let detail = concise_error(&format!("{error:#}"), 240);
            log_error!("core", "停止 Mihomo 失败：{error:#}");
            self.mihomo_error = Some(t!("app.core_stop_failed", error = detail).into_owned());
        } else {
            log_info!("core", "内核已停止");
            self.mihomo_error = None;
        }

        // 内核停止后在线数据不再有效；TUN 的回退由真实停机路径（toggle_core/
        // 启动失败回退）显式调用 revert_tun，配置切换重启不在此处处理。
        self.groups.clear();
        self.proxy_group_order = None;
        self.proxies_loading = false;
        self.connections.clear();
        self.traffic_down_speed = 0;
        self.traffic_up_speed = 0;
        self.traffic_history.clear();
        self.download_total = 0;
        self.upload_total = 0;
        self.delay_testing.clear();
        self.node_delays.clear();
        self.node_delay_failures.clear();
        // 新内核从健康状态重新开始统计，不能继承上一进程的失败边沿。
        self.runtime_state_failing = false;
        self.connections_failing = false;
    }

    /// 退出前的完整清理：恢复系统代理并回收内核；托盘退出专用。
    pub(crate) fn shutdown(&mut self) {
        log_info!("app", "应用退出：恢复系统代理并停止内核");
        self.disable_system_proxy();
        self.stop_core();
    }

    /// 获取当前系统代理的 HTTP 地址与可选的 SOCKS 地址（优先使用自定义监听配置）。
    fn current_proxy_endpoints(&self) -> (String, Option<String>) {
        let mixed_port = self.baseline.as_ref().map_or(7890, |b| b.mixed_port);
        let mut http_port = None;
        let mut socks_port = None;

        for l in &self.config.listeners {
            match l.listener_type.as_str() {
                "http" if http_port.is_none() => http_port = Some(l.port),
                "socks" if socks_port.is_none() => socks_port = Some(l.port),
                "mixed" => {
                    if http_port.is_none() {
                        http_port = Some(l.port);
                    }
                    if socks_port.is_none() {
                        socks_port = Some(l.port);
                    }
                }
                _ => {}
            }
        }

        let http = format!("127.0.0.1:{}", http_port.unwrap_or(mixed_port));
        let socks = socks_port.map(|p| format!("127.0.0.1:{p}"));
        (http, socks)
    }

    /// 内核就绪后按配置恢复系统代理设置（如上次退出前用户开启了系统代理）。
    fn restore_system_proxy_if_configured(&mut self) {
        if self.config.system_proxy && !self.system_proxy {
            log_info!("proxy", "检测到配置中开启了系统代理，内核就绪后自动应用");
            if let Err(error) = self.enable_system_proxy_endpoints() {
                log_error!("proxy", "启动时自动开启系统代理失败：{error:#}");
                self.integration_error = Some(system_proxy_error(&error));
            }
        }
    }

    /// 在主线程捕获出口状态，后台下载期间不切换模式或关闭 TUN。
    fn subscription_proxy(&self) -> Option<profile::SubscriptionProxy> {
        if !self.mihomo_running() || !(self.system_proxy || self.tun_state == SwitchState::On) {
            return None;
        }
        let baseline = self.baseline.as_ref()?;
        let (http_addr, _) = self.current_proxy_endpoints();
        Some(profile::SubscriptionProxy {
            preferred: format!("http://{http_addr}"),
            direct: if self.tun_state != SwitchState::On {
                profile::SubscriptionDirect::System
            } else if self.subscription_direct_ready {
                profile::SubscriptionDirect::Proxy(baseline.subscription_direct_proxy_url())
            } else {
                profile::SubscriptionDirect::Unavailable
            },
        })
    }

    /// 启用系统代理并保存托管前的系统设置快照。
    fn enable_system_proxy_endpoints(&mut self) -> anyhow::Result<()> {
        let (http_addr, socks_addr) = self.current_proxy_endpoints();
        log_info!(
            "proxy",
            "开启系统代理（HTTP: {http_addr}, SOCKS: {:?}, 绕过 {} 项）",
            socks_addr,
            self.config.system_proxy_bypass.len()
        );
        enable_system_proxy(
            &self.paths,
            &http_addr,
            socks_addr.as_deref(),
            &self.config.system_proxy_bypass,
        )?;
        self.integration_error = None;
        self.system_proxy = true;
        Ok(())
    }

    /// 展开或收起设置页中的系统代理绕过编辑区。
    pub(super) fn toggle_proxy_bypass_panel(&mut self, cx: &mut Context<Self>) {
        self.proxy_bypass_open = !self.proxy_bypass_open;
        self.proxy_bypass_error = None;
        cx.notify();
    }

    /// 从输入框解析并追加一条或多条系统代理绕过规则；系统代理开启时立即同步到操作系统。
    pub(super) fn add_proxy_bypass_entries(&mut self, cx: &mut Context<Self>) {
        let raw = self.proxy_bypass_input.read(cx).content().to_owned();
        let parsed = match parse_system_proxy_bypass_entries(&raw) {
            Ok(entries) => entries,
            Err(error) => {
                self.proxy_bypass_error = Some(match error {
                    BypassParseError::Empty => t!("settings.proxy_bypass_err_empty").into_owned(),
                    BypassParseError::TooLong(item) => {
                        t!("settings.proxy_bypass_err_too_long", item = item).into_owned()
                    }
                    BypassParseError::InvalidChars(item) => {
                        t!("settings.proxy_bypass_err_invalid", item = item).into_owned()
                    }
                });
                cx.notify();
                return;
            }
        };

        let mut next = self.config.system_proxy_bypass.clone();
        for entry in parsed {
            if !next
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&entry))
            {
                next.push(entry);
            }
        }
        if self.commit_proxy_bypass(next, cx) {
            self.proxy_bypass_input
                .update(cx, |input, cx| input.set_content(String::new(), cx));
        }
    }

    /// 删除指定下标的系统代理绕过条目；系统代理开启时立即同步生效。
    pub(super) fn remove_proxy_bypass_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.config.system_proxy_bypass.len() {
            return;
        }
        let mut next = self.config.system_proxy_bypass.clone();
        next.remove(index);
        self.commit_proxy_bypass(next, cx);
    }

    /// 一键清空全部系统代理绕过条目；系统代理开启时立即同步生效。
    pub(super) fn clear_proxy_bypass_entries(&mut self, cx: &mut Context<Self>) {
        if self.config.system_proxy_bypass.is_empty() {
            return;
        }
        self.commit_proxy_bypass(Vec::new(), cx);
    }

    /// 将系统代理绕过列表恢复为内置默认局域网与回环项；系统代理开启时立即同步生效。
    pub(super) fn reset_proxy_bypass_defaults(&mut self, cx: &mut Context<Self>) {
        self.commit_proxy_bypass(default_system_proxy_bypass(), cx);
    }

    /// 持久化新的系统代理绕过列表，并在系统代理开启期间即时刷新操作系统绕过设置。
    fn commit_proxy_bypass(&mut self, next: Vec<String>, cx: &mut Context<Self>) -> bool {
        if self.config.system_proxy_bypass == next {
            if self.proxy_bypass_error.take().is_some() {
                cx.notify();
            }
            return true;
        }

        let previous = std::mem::replace(&mut self.config.system_proxy_bypass, next);
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.system_proxy_bypass = previous;
            log_error!("proxy", "保存系统代理绕过配置失败：{error:#}");
            self.proxy_bypass_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return false;
        }

        if self.system_proxy {
            let (http_addr, socks_addr) = self.current_proxy_endpoints();
            if let Err(error) = set_system_proxy_endpoints(
                &http_addr,
                socks_addr.as_deref(),
                &self.config.system_proxy_bypass,
            ) {
                // 实时刷新系统代理失败时回退内存与磁盘配置，确保界面与系统实际生效状态一致。
                self.config.system_proxy_bypass = previous;
                if let Err(restore_error) = self.config.save(&self.paths.config_file) {
                    log_error!("proxy", "回退系统代理绕过配置失败：{restore_error:#}");
                }
                log_error!("proxy", "实时刷新系统代理绕过列表失败：{error:#}");
                let message = system_proxy_error(&error);
                self.proxy_bypass_error = Some(message.clone());
                self.integration_error = Some(message);
                cx.notify();
                return false;
            }
            self.integration_error = None;
        }

        self.proxy_bypass_error = None;
        log_info!(
            "proxy",
            "系统代理绕过列表已更新（共 {} 项）",
            self.config.system_proxy_bypass.len()
        );
        cx.notify();
        true
    }

    /// 开关系统代理：启用要求内核运行中；关闭恢复托管前的用户设置。
    fn toggle_system_proxy(&mut self, cx: &mut Context<Self>) {
        if !self.system_proxy {
            if !self.mihomo_running() {
                self.integration_error = Some(t!("app.system_proxy_requires_core").into_owned());
                cx.notify();
                return;
            }
            match self.enable_system_proxy_endpoints() {
                Ok(()) => {
                    self.config.system_proxy = true;
                    if let Err(error) = self.config.save(&self.paths.config_file) {
                        log_error!("config", "保存系统代理配置失败：{error:#}");
                    }
                }
                Err(error) => {
                    log_error!("proxy", "开启系统代理失败：{error:#}");
                    self.integration_error = Some(system_proxy_error(&error));
                }
            }
        } else {
            self.disable_system_proxy();
            // 仅在系统代理确实恢复关闭后才写入 false，避免失败时持久化失真状态。
            if !self.system_proxy {
                self.config.system_proxy = false;
                if let Err(error) = self.config.save(&self.paths.config_file) {
                    log_error!("config", "保存系统代理配置失败：{error:#}");
                }
            }
        }
        cx.notify();
    }

    /// 关闭系统代理并恢复托管前的用户设置；停内核与退出应用共用。
    fn disable_system_proxy(&mut self) {
        if !self.system_proxy {
            return;
        }
        let snapshot = load_system_proxy_state(&self.paths).unwrap_or_default();
        match restore_system_proxy(&snapshot) {
            Ok(()) => {
                clear_system_proxy_state(&self.paths);
                log_info!("proxy", "系统代理已关闭并恢复用户原有设置");
                self.system_proxy = false;
                self.integration_error = None;
            }
            Err(error) => {
                // 恢复失败意味着用户系统设置可能残留 Pure Clash 代理地址，
                // 必须完整留痕供排查。
                log_error!("proxy", "恢复用户原有系统代理设置失败：{error:#}");
                self.integration_error = Some(system_proxy_error(&error));
            }
        }
    }

    /// 回退 TUN：状态、基线与运行时配置同步关闭并持久化。
    ///
    /// 供真实停机路径调用（手动停止内核、启动失败、TUN 未生效回退）；
    /// 调用时内核应已停止或尚未拉起，配置事务因此只重写 runtime.yaml，
    /// 不会重启内核。配置切换重启与托盘退出不走这里，TUN 基线保持不变。
    fn revert_tun(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.apply_tun_configuration(false, cx)
    }

    /// 开关 TUN：写入本地基线并重新合并校验；内核运行中自动重启生效。
    ///
    /// TUN 由内核承载，内核未运行时不允许开启（与系统代理约束一致）；
    /// 授权和初始化期间不接受重复切换，仍可通过停止内核中止运行。
    fn toggle_tun(&mut self, cx: &mut Context<Self>) {
        if !self.core_operable() || self.tun_switch_state() == SwitchState::Starting {
            return;
        }
        let enabled = !self.tun_configured;
        if enabled && !self.mihomo_running() {
            log_warn!("tun", "拒绝开启 TUN：内核未运行");
            self.integration_error = Some(t!("app.tun_requires_core").into_owned());
            cx.notify();
            return;
        }
        let Some(_) = self.baseline.as_ref() else {
            log_warn!("tun", "拒绝切换 TUN：本地基线不可用");
            self.integration_error = Some(t!("app.baseline_missing").into_owned());
            cx.notify();
            return;
        };
        if let Err(error) = self.apply_tun_configuration(enabled, cx) {
            log_error!("tun", "TUN 配置事务失败：{error:#}");
            self.integration_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return;
        }
        log_info!(
            "tun",
            "TUN 配置已{}（内核重启后由 controller 确认真实生效）",
            if enabled { "开启" } else { "关闭" }
        );
        self.integration_error = None;
        cx.notify();
    }

    /// 先校验目标 TUN 配置，再提交基线和 runtime；任一写入失败均不重启当前内核。
    fn apply_tun_configuration(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let previous = self
            .baseline
            .clone()
            .ok_or_else(|| anyhow::anyhow!("本地基线不可用"))?;
        let mut desired = previous.clone();
        desired.tun_enable = enabled;
        let runtime = profile::prepare_runtime(
            &self.paths,
            Some(&desired),
            &self.config.mihomo_version,
            self.active_profile.as_deref(),
        )?;

        save_baseline(&self.paths, &desired)?;
        if let Err(error) = write_runtime(&self.paths, &runtime) {
            let rollback = save_baseline(&self.paths, &previous);
            return match rollback {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(anyhow::anyhow!(
                    "{error:#}；恢复原本地基线也失败：{rollback_error:#}"
                )),
            };
        }

        self.baseline = Some(desired);
        self.tun_configured = enabled;
        // 配置提交不等于系统能力已经生效；重启后由 controller 再确认。
        self.tun_state = SwitchState::Off;
        if self.core_active() {
            self.restart_core(cx);
        }
        Ok(())
    }

    /// TUN 协议栈选择器是否允许操作；TUN 正在授权/启动或基线缺失时禁用。
    pub(super) fn tun_stack_operable(&self) -> bool {
        self.baseline.is_some()
            && self.tun_switch_state() != SwitchState::Starting
            && (!self.tun_configured || self.core_operable())
    }

    /// 切换 TUN 协议栈：持久化到 app.json 并同步本地基线；
    /// TUN 未开启时不打扰运行中的普通内核，TUN 已开启时先走 `-t` 校验再重启内核生效。
    pub(super) fn set_tun_stack(&mut self, stack: TunStack, cx: &mut Context<Self>) {
        if self.config.tun_stack == stack || !self.tun_stack_operable() {
            return;
        }
        let Some(previous_baseline) = self.baseline.clone() else {
            log_warn!("tun", "拒绝切换 TUN 协议栈：本地基线不可用");
            self.integration_error = Some(t!("app.baseline_missing").into_owned());
            cx.notify();
            return;
        };

        let previous_stack = self.config.tun_stack;
        let mut desired_baseline = previous_baseline.clone();
        desired_baseline.tun_stack = stack;

        if !self.tun_configured {
            // TUN 未启用时 runtime.yaml 不含 tun.stack，只需落盘 app.json 并更新内存基线，
            // 避免无谓重写运行时配置或重启普通内核。
            self.config.tun_stack = stack;
            if let Err(error) = self.config.save(&self.paths.config_file) {
                self.config.tun_stack = previous_stack;
                log_warn!("tun", "保存 TUN 协议栈设置失败：{error:#}");
                self.integration_error = Some(concise_error(&format!("{error:#}"), 160));
                cx.notify();
                return;
            }
            self.baseline = Some(desired_baseline);
            self.integration_error = None;
            log_info!(
                "tun",
                "TUN 协议栈已设置为 {}（将在下次开启 TUN 时生效）",
                stack.as_str()
            );
            cx.notify();
            return;
        }

        // TUN 已启用：先合并并用同版本内核 `-t` 终审，校验不通过时不改动磁盘。
        let runtime = match profile::prepare_runtime(
            &self.paths,
            Some(&desired_baseline),
            &self.config.mihomo_version,
            self.active_profile.as_deref(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                log_error!("tun", "切换 TUN 协议栈前配置校验失败：{error:#}");
                self.integration_error = Some(concise_error(&format!("{error:#}"), 180));
                cx.notify();
                return;
            }
        };

        self.config.tun_stack = stack;
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.tun_stack = previous_stack;
            log_error!("tun", "保存 TUN 协议栈设置失败：{error:#}");
            self.integration_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return;
        }
        if let Err(error) = save_baseline(&self.paths, &desired_baseline) {
            self.config.tun_stack = previous_stack;
            let _ = self.config.save(&self.paths.config_file);
            log_error!("tun", "写入 TUN 协议栈本地基线失败：{error:#}");
            self.integration_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return;
        }
        if let Err(error) = write_runtime(&self.paths, &runtime) {
            self.config.tun_stack = previous_stack;
            let _ = self.config.save(&self.paths.config_file);
            let _ = save_baseline(&self.paths, &previous_baseline);
            log_error!("tun", "写入 TUN 协议栈运行时配置失败：{error:#}");
            self.integration_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return;
        }

        self.baseline = Some(desired_baseline);
        // 与开启 TUN 一致：重启后由 controller 再次确认新协议栈下的 TUN 真实就绪。
        self.tun_state = SwitchState::Off;
        self.integration_error = None;
        log_info!("tun", "TUN 协议栈已切换为 {}，重启内核生效", stack.as_str());
        if self.core_active() {
            self.restart_core(cx);
        }
        cx.notify();
    }

    /// 展开或收起设置页中的 TUN 路由排除编辑区。
    pub(super) fn toggle_tun_exclude_panel(&mut self, cx: &mut Context<Self>) {
        self.tun_exclude_open = !self.tun_exclude_open;
        self.tun_exclude_error = None;
        cx.notify();
    }

    /// 解析并追加 TUN 路由排除网段（仅支持 IP/CIDR，裸 IP 自动补全 `/32` 或 `/128`）。
    pub(super) fn add_tun_route_exclude_entries(&mut self, cx: &mut Context<Self>) {
        if !self.tun_stack_operable() {
            return;
        }
        let raw = self.tun_exclude_input.read(cx).content().to_owned();
        let parsed = match parse_tun_route_exclude_entries(&raw) {
            Ok(entries) => entries,
            Err(error) => {
                self.tun_exclude_error = Some(match error {
                    TunExcludeParseError::Empty => {
                        t!("settings.tun_exclude_err_empty").into_owned()
                    }
                    TunExcludeParseError::InvalidCidr(item) => {
                        t!("settings.tun_exclude_err_invalid", item = item).into_owned()
                    }
                });
                cx.notify();
                return;
            }
        };

        let mut next = self.config.tun_route_exclude_address.clone();
        for entry in parsed {
            if !next
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&entry))
            {
                next.push(entry);
            }
        }
        if self.commit_tun_route_exclude(next, cx) {
            self.tun_exclude_input
                .update(cx, |input, cx| input.set_content(String::new(), cx));
        }
    }

    /// 删除指定下标的 TUN 路由排除网段；TUN 开启时经 `-t` 校验并重启内核生效。
    pub(super) fn remove_tun_route_exclude_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.tun_stack_operable() || index >= self.config.tun_route_exclude_address.len() {
            return;
        }
        let mut next = self.config.tun_route_exclude_address.clone();
        next.remove(index);
        self.commit_tun_route_exclude(next, cx);
    }

    /// 一键清空全部 TUN 路由排除网段；TUN 开启时经 `-t` 校验并重启内核生效。
    pub(super) fn clear_tun_route_exclude_entries(&mut self, cx: &mut Context<Self>) {
        if !self.tun_stack_operable() || self.config.tun_route_exclude_address.is_empty() {
            return;
        }
        self.commit_tun_route_exclude(Vec::new(), cx);
    }

    /// 一键追加常用局域网 CIDR（RFC 1918 私网 + IPv6 ULA），自动跳过已存在项。
    pub(super) fn add_common_lan_tun_excludes(&mut self, cx: &mut Context<Self>) {
        if !self.tun_stack_operable() {
            return;
        }
        let mut next = self.config.tun_route_exclude_address.clone();
        for cidr in COMMON_LAN_TUN_EXCLUDES {
            if !next
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(cidr))
            {
                next.push(cidr.to_owned());
            }
        }
        self.commit_tun_route_exclude(next, cx);
    }

    /// 持久化 TUN 路由排除列表并同步本地基线；
    /// TUN 未开启时不打扰普通内核，TUN 已开启时先走同版本内核 `-t` 终审并原子落盘，再重启生效。
    fn commit_tun_route_exclude(&mut self, next: Vec<String>, cx: &mut Context<Self>) -> bool {
        if self.config.tun_route_exclude_address == next {
            self.tun_exclude_error = None;
            cx.notify();
            return true;
        }
        let Some(previous_baseline) = self.baseline.clone() else {
            log_warn!("tun", "拒绝更新 TUN 路由排除：本地基线不可用");
            self.tun_exclude_error = Some(t!("app.baseline_missing").into_owned());
            cx.notify();
            return false;
        };

        let previous_list = self.config.tun_route_exclude_address.clone();
        let mut desired_baseline = previous_baseline.clone();
        desired_baseline.tun_route_exclude_address = next.clone();

        if !self.tun_configured {
            // TUN 未启用时 runtime.yaml 不含 route-exclude-address，只需落盘 app.json 与内存基线。
            self.config.tun_route_exclude_address = next;
            if let Err(error) = self.config.save(&self.paths.config_file) {
                self.config.tun_route_exclude_address = previous_list;
                log_warn!("tun", "保存 TUN 路由排除设置失败：{error:#}");
                self.tun_exclude_error = Some(concise_error(&format!("{error:#}"), 160));
                cx.notify();
                return false;
            }
            self.baseline = Some(desired_baseline);
            self.tun_exclude_error = None;
            log_info!(
                "tun",
                "TUN 路由排除已更新（共 {} 项，将在下次开启 TUN 时生效）",
                self.config.tun_route_exclude_address.len()
            );
            cx.notify();
            return true;
        }

        // TUN 已启用：先合并并用锁定内核 `-t` 校验，不通过时不触碰磁盘与运行中内核。
        let runtime = match profile::prepare_runtime(
            &self.paths,
            Some(&desired_baseline),
            &self.config.mihomo_version,
            self.active_profile.as_deref(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                log_error!("tun", "更新 TUN 路由排除前配置校验失败：{error:#}");
                self.tun_exclude_error = Some(concise_error(&format!("{error:#}"), 180));
                cx.notify();
                return false;
            }
        };

        self.config.tun_route_exclude_address = next;
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.tun_route_exclude_address = previous_list;
            log_error!("tun", "保存 TUN 路由排除设置失败：{error:#}");
            self.tun_exclude_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return false;
        }
        if let Err(error) = save_baseline(&self.paths, &desired_baseline) {
            self.config.tun_route_exclude_address = previous_list;
            let _ = self.config.save(&self.paths.config_file);
            log_error!("tun", "写入 TUN 路由排除本地基线失败：{error:#}");
            self.tun_exclude_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return false;
        }
        if let Err(error) = write_runtime(&self.paths, &runtime) {
            self.config.tun_route_exclude_address = previous_list;
            let _ = self.config.save(&self.paths.config_file);
            let _ = save_baseline(&self.paths, &previous_baseline);
            log_error!("tun", "写入 TUN 路由排除运行时配置失败：{error:#}");
            self.tun_exclude_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return false;
        }

        self.baseline = Some(desired_baseline);
        self.tun_state = SwitchState::Off;
        self.tun_exclude_error = None;
        self.integration_error = None;
        log_info!(
            "tun",
            "TUN 路由排除已更新（共 {} 项），重启内核生效",
            self.config.tun_route_exclude_address.len()
        );
        if self.core_active() {
            self.restart_core(cx);
        }
        cx.notify();
        true
    }

    /// 强制进程名开关：app.json 先行持久化，基线与 runtime 走同一 `-t` 事务；
    /// 运行中的内核经 controller 热切换，不重启进程、不断开存量连接。
    fn toggle_find_process(&mut self, cx: &mut Context<Self>) {
        let Some(previous_baseline) = self.baseline.clone() else {
            self.integration_error = Some(t!("app.baseline_missing").into_owned());
            cx.notify();
            return;
        };
        let enabled = !self.config.find_process_always;

        // app.json 是开关的唯一事实来源；保存失败时不产生任何后续变更。
        let previous_setting = self.config.find_process_always;
        self.config.find_process_always = enabled;
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.find_process_always = previous_setting;
            log_warn!("app", "保存强制进程名开关失败：{error:#}");
            self.integration_error = Some(concise_error(&format!("{error:#}"), 160));
            cx.notify();
            return;
        }

        let mut desired = previous_baseline;
        desired.find_process_always = enabled;
        match self.apply_find_process_configuration(&desired, cx) {
            Ok(()) => {
                log_info!(
                    "app",
                    "强制进程名已{}",
                    if enabled { "开启" } else { "关闭" }
                );
                self.integration_error = None;
            }
            Err(error) => {
                // 配置事务失败时回滚 app.json，保持开关显示与实际生效一致。
                self.config.find_process_always = previous_setting;
                let _ = self.config.save(&self.paths.config_file);
                log_error!("app", "应用强制进程名配置失败：{error:#}");
                self.integration_error = Some(concise_error(&format!("{error:#}"), 180));
            }
        }
        cx.notify();
    }

    /// 提交进程匹配配置：先 `-t` 终审再原子落盘基线与 runtime，任一步失败
    /// 都不改变磁盘状态；成功后运行中的内核经 controller 即时生效。
    fn apply_find_process_configuration(
        &mut self,
        desired: &crate::mihomo::config::LocalBaseline,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let runtime = profile::prepare_runtime(
            &self.paths,
            Some(desired),
            &self.config.mihomo_version,
            self.active_profile.as_deref(),
        )?;
        // 切换前快照：运行中内核 PATCH 失败时按此整体回滚（内存开关、
        // app.json、基线与 runtime），保证界面显示与实际运行状态一致。
        // 调用方 toggle 以取反方式切换，旧开关值即 !desired 的值；
        // 能走到热切换说明基线存在（controller 由基线构造）。
        let rollback_setting = !desired.find_process_always;
        let Some(rollback_baseline) = self.baseline.clone() else {
            return Ok(());
        };
        let rollback_runtime = std::fs::read_to_string(&self.paths.runtime_mihomo_config_file).ok();
        save_baseline(&self.paths, desired)?;
        if let Err(error) = write_runtime(&self.paths, &runtime) {
            // runtime 写入失败时回滚基线，保持磁盘一致。
            if let Some(previous) = self.baseline.as_ref() {
                let _ = save_baseline(&self.paths, previous);
            }
            return Err(error);
        }
        self.baseline = Some(desired.clone());
        // 内核运行中热切换；正在启动的内核沿用旧模式，下次重启从磁盘生效。
        if self.mihomo_running()
            && let Some(controller) = self.controller()
        {
            let mode = if desired.find_process_always {
                "always"
            } else {
                "strict"
            };
            let generation = self.core_start_generation;
            let expected_baseline = desired.clone();
            let expected_active_profile = self.active_profile.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { controller.patch_find_process_mode(mode) })
                    .await;
                if let Err(error) = result {
                    let _ = this.update(cx, |this, cx| {
                        if this.core_start_generation != generation
                            || !this.mihomo_running()
                            || this.baseline.as_ref() != Some(&expected_baseline)
                            || this.active_profile != expected_active_profile
                        {
                            // 请求在途期间内核已重启/停止或配置已发生新变更，不能用旧快照覆盖最新状态。
                            log_warn!(
                                "app",
                                "进程匹配模式热切换失败，但内核或配置已变更，跳过旧快照回滚：{error:#}"
                            );
                            return;
                        }
                        log_warn!(
                            "app",
                            "运行中内核切换进程匹配模式失败，回滚开关设置：{error:#}"
                        );
                        // 完整回滚四处状态，与磁盘写入事务的失败回滚对齐：
                        // 内存开关、app.json、local.yaml、runtime.yaml。
                        this.config.find_process_always = rollback_setting;
                        if let Err(save_error) = this.config.save(&this.paths.config_file) {
                            log_warn!("app", "回滚 app.json 失败：{save_error:#}");
                        }
                        if let Err(baseline_error) = save_baseline(&this.paths, &rollback_baseline)
                        {
                            log_warn!("app", "回滚本地基线失败：{baseline_error:#}");
                        }
                        if let Some(old_runtime) = rollback_runtime.as_deref()
                            && let Err(runtime_error) = write_runtime(&this.paths, old_runtime)
                        {
                            log_warn!("app", "回滚运行时配置失败：{runtime_error:#}");
                        }
                        this.baseline = Some(rollback_baseline);
                        this.integration_error = Some(
                            t!(
                                "app.find_process_rollback",
                                error = concise_error(&format!("{error:#}"), 160)
                            )
                            .into_owned(),
                        );
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        Ok(())
    }

    /// 保存自定义监听列表并重载内核与系统代理。
    fn save_listeners_and_reload(
        &mut self,
        listeners: Vec<CustomListener>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(previous_baseline) = self.baseline.clone() else {
            anyhow::bail!(t!("app.baseline_missing").into_owned());
        };

        // 端口冲突与合法性校验
        validate_listeners(
            previous_baseline.mixed_port,
            &previous_baseline.controller_addr,
            &listeners,
        )?;

        let previous_listeners = self.config.listeners.clone();
        let mut desired_baseline = previous_baseline.clone();
        desired_baseline.listeners = listeners.clone();

        // 校验 runtime 合并及内核 -t
        let runtime = profile::prepare_runtime(
            &self.paths,
            Some(&desired_baseline),
            &self.config.mihomo_version,
            self.active_profile.as_deref(),
        )?;

        // 持久化 app.json
        self.config.listeners = listeners;
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.listeners = previous_listeners;
            return Err(error);
        }

        // 持久化 local.yaml 与 runtime.yaml
        if let Err(error) = save_baseline(&self.paths, &desired_baseline) {
            self.config.listeners = previous_listeners;
            let _ = self.config.save(&self.paths.config_file);
            return Err(error);
        }

        if let Err(error) = write_runtime(&self.paths, &runtime) {
            self.config.listeners = previous_listeners;
            let _ = self.config.save(&self.paths.config_file);
            let _ = save_baseline(&self.paths, &previous_baseline);
            return Err(error);
        }

        self.baseline = Some(desired_baseline);
        self.integration_error = None;
        log_info!("app", "自定义监听配置已更新并持久化");

        // 若内核运行或活跃，重启内核以应用新端口与监听
        if self.core_active() {
            self.restart_core(cx);
        }

        // 若系统代理正在运行，按新的监听端口重新生效
        if self.system_proxy {
            let (http_addr, socks_addr) = self.current_proxy_endpoints();
            log_info!(
                "proxy",
                "刷新系统代理指向（HTTP: {http_addr}, SOCKS: {:?}）",
                socks_addr
            );
            if let Err(error) = set_system_proxy_endpoints(
                &http_addr,
                socks_addr.as_deref(),
                &self.config.system_proxy_bypass,
            ) {
                log_error!("proxy", "重载监听后刷新系统代理失败：{error:#}");
                self.integration_error = Some(system_proxy_error(&error));
            }
        }

        cx.notify();
        Ok(())
    }

    pub(super) fn set_listener_form_type(&mut self, listener_type: String, cx: &mut Context<Self>) {
        self.listener_form_type = listener_type;
        cx.notify();
    }

    pub(super) fn set_listener_form_allow_lan(&mut self, allow_lan: bool, cx: &mut Context<Self>) {
        self.listener_form_allow_lan = allow_lan;
        cx.notify();
    }

    pub(super) fn set_listener_form_rule(&mut self, rule: Option<String>, cx: &mut Context<Self>) {
        self.listener_form_rule = rule;
        cx.notify();
    }

    pub(super) fn add_custom_listener(&mut self, cx: &mut Context<Self>) {
        let port_str = self.listener_form_port.read(cx).content().trim().to_owned();
        let Ok(port) = port_str.parse::<u16>() else {
            self.integration_error = Some(
                t!(
                    "settings.listener_conflict",
                    error = format!("invalid port: {port_str}")
                )
                .into_owned(),
            );
            cx.notify();
            return;
        };

        let mut name = self.listener_form_name.read(cx).content().trim().to_owned();
        if name.is_empty() {
            name = format!("{}-{port}", self.listener_form_type);
        }

        let id = format!(
            "ls-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis())
        );

        let new_listener = CustomListener {
            id,
            name,
            listener_type: self.listener_form_type.clone(),
            port,
            allow_lan: self.listener_form_allow_lan,
            rule: self.listener_form_rule.clone(),
            proxy: None,
        };

        let mut listeners = self.config.listeners.clone();
        listeners.push(new_listener);

        match self.save_listeners_and_reload(listeners, cx) {
            Ok(()) => {
                // 系统代理刷新失败时保留 save_listeners_and_reload 写入的错误提示，不在此处覆盖。
                self.listener_form_name
                    .update(cx, |input, cx| input.set_content(String::new(), cx));
                self.listener_form_port
                    .update(cx, |input, cx| input.set_content(String::new(), cx));
            }
            Err(error) => {
                self.integration_error = Some(
                    t!(
                        "settings.listener_conflict",
                        error = concise_error(&format!("{error:#}"), 140)
                    )
                    .into_owned(),
                );
            }
        }
        cx.notify();
    }

    pub(super) fn remove_custom_listener(&mut self, id: String, cx: &mut Context<Self>) {
        let mut listeners = self.config.listeners.clone();
        listeners.retain(|l| l.id != id);
        if let Err(error) = self.save_listeners_and_reload(listeners, cx) {
            self.integration_error = Some(
                t!(
                    "settings.listener_conflict",
                    error = concise_error(&format!("{error:#}"), 140)
                )
                .into_owned(),
            );
        }
        cx.notify();
    }

    pub(super) fn update_custom_listener_lan(
        &mut self,
        id: String,
        allow_lan: bool,
        cx: &mut Context<Self>,
    ) {
        let mut listeners = self.config.listeners.clone();
        if let Some(target) = listeners.iter_mut().find(|l| l.id == id) {
            if target.allow_lan == allow_lan {
                return;
            }
            target.allow_lan = allow_lan;
        } else {
            return;
        }
        if let Err(error) = self.save_listeners_and_reload(listeners, cx) {
            self.integration_error = Some(
                t!(
                    "settings.listener_conflict",
                    error = concise_error(&format!("{error:#}"), 140)
                )
                .into_owned(),
            );
        }
        cx.notify();
    }

    pub(super) fn update_custom_listener_rule(
        &mut self,
        id: String,
        rule: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut listeners = self.config.listeners.clone();
        if let Some(target) = listeners.iter_mut().find(|l| l.id == id) {
            target.rule = rule;
        } else {
            return;
        }
        if let Err(error) = self.save_listeners_and_reload(listeners, cx) {
            self.integration_error = Some(
                t!(
                    "settings.listener_conflict",
                    error = concise_error(&format!("{error:#}"), 140)
                )
                .into_owned(),
            );
        }
        cx.notify();
    }

    /// 保存模式到基线和运行时配置；写入失败保留原基线，供用户重试。
    fn save_mode_configuration(&mut self, mode: Mode) -> anyhow::Result<()> {
        let previous = self
            .baseline
            .clone()
            .ok_or_else(|| anyhow::anyhow!("本地基线不可用"))?;
        let mut desired = previous.clone();
        desired.mode = mode;
        // 沿用配置合并和同版本内核 -t 校验，保证重启与订阅更新行为一致。
        let runtime = profile::prepare_runtime(
            &self.paths,
            Some(&desired),
            &self.config.mihomo_version,
            self.active_profile.as_deref(),
        )?;
        save_baseline(&self.paths, &desired)?;
        if let Err(error) = write_runtime(&self.paths, &runtime) {
            return match save_baseline(&self.paths, &previous) {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(anyhow::anyhow!(
                    "{error:#}；恢复原本地基线也失败：{rollback_error:#}"
                )),
            };
        }
        self.baseline = Some(desired);
        Ok(())
    }

    /// 供应用外壳/托盘悬浮窗切换主窗口目标页面。
    #[cfg(target_os = "windows")]
    fn navigate_to(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Settings {
            self.refresh_autostart_status();
        }
        if self.page != page {
            self.page = page;
            cx.notify();
        }
    }

    /// 先热切换内核，成功后记住选择；失败不覆盖上次保存的模式。
    fn set_mode(&mut self, mode: ProxyMode, cx: &mut Context<Self>) {
        if !self.mihomo_running()
            || self.profile_actions_locked()
            || (mode == self.mode
                && self
                    .baseline
                    .as_ref()
                    .is_some_and(|b| b.mode == mode.to_controller()))
        {
            return;
        }
        let Some(controller) = self.controller() else {
            return;
        };
        self.mode_switching = true;
        self.proxy_error = None;
        let generation = self.core_start_generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let target = mode.to_controller();
            let result = cx
                .background_executor()
                .spawn(async move { controller.patch_mode(target.as_str()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.mode_switching = false;
                cx.notify();
                // 停机或重启后的旧请求不能保存为新内核的用户选择。
                if generation != this.core_start_generation || !this.mihomo_running() {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.mode = mode;
                        if let Err(error) = this.save_mode_configuration(target) {
                            log_warn!("proxy", "运行模式已生效，但保存失败：{error:#}");
                            this.proxy_error = Some(t!("proxy.mode_save_failed").into_owned());
                        }
                        // GLOBAL 组的可见性随模式变化，重新拉取分组。
                        this.fetch_runtime_state(cx);
                    }
                    Err(error) => {
                        log_warn!("proxy", "切换运行模式失败：{error:#}");
                        this.proxy_error = Some(t!("proxy.mode_switch_failed").into_owned());
                    }
                }
            });
        })
        .detach();
    }

    /// 内核确认选择成功后立即持久化完整分组名和节点名，失败不覆盖旧记录。
    fn select_node(&mut self, group_index: usize, node_index: usize, cx: &mut Context<Self>) {
        if self.profile_actions_locked() || !self.mihomo_running() {
            return;
        }
        let Some(group) = self.groups.get(group_index) else {
            return;
        };
        let Some(node) = group.nodes.get(node_index) else {
            return;
        };
        if !group.selectable
            || (group.now == node.name
                && self.config.selected_nodes.get(&group.name) == Some(&node.name)
                && self.proxy_error.is_none())
        {
            return;
        }
        let group_name = group.name.clone();
        let node_name = node.name.clone();
        let Some(controller) = self.controller() else {
            return;
        };

        self.node_switching = true;
        self.proxy_error = None;
        let generation = self.core_start_generation;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let selected_group = group_name.clone();
            let selected_node = node_name.clone();
            let result = cx
                .background_executor()
                .spawn(async move { controller.select_proxy(&group_name, &node_name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.node_switching = false;
                cx.notify();
                if generation != this.core_start_generation || !this.mihomo_running() {
                    // 新内核可能在旧请求返回前已就绪，需要补拉取被忙态跳过的快照。
                    this.fetch_runtime_state(cx);
                    return;
                }
                match result {
                    Ok(()) => {
                        if let Some(group) = this
                            .groups
                            .iter_mut()
                            .find(|group| group.name == selected_group)
                        {
                            group.now = selected_node.clone();
                        }
                        // 保存失败仍保留当前会话的选择，并允许再次点击当前节点重试落盘。
                        this.config
                            .selected_nodes
                            .insert(selected_group, selected_node);
                        if let Err(error) = this.config.save(&this.paths.config_file) {
                            log_warn!("proxy", "节点已切换，但保存选择失败：{error:#}");
                            this.proxy_error = Some(t!("proxy.node_save_failed").into_owned());
                        }
                    }
                    Err(error) => {
                        log_warn!("proxy", "选择节点失败：{error:#}");
                        this.proxy_error = Some(t!("proxy.node_switch_failed").into_owned());
                        this.fetch_runtime_state(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// 保存 profiles 列表到主配置；失败时回滚。
    fn save_profiles(&mut self) {
        let previous = self.config.profiles.clone();
        let previous_active = self.config.active_profile.clone();
        self.config.profiles = self.profiles.clone();
        self.config.active_profile = self.active_profile.clone();
        if let Err(error) = self.config.save(&self.paths.config_file) {
            self.config.profiles = previous;
            self.config.active_profile = previous_active;
            log_error!("profile", "保存配置列表失败：{error:#}");
        }
    }

    /// 先原子保存候选元数据，再替换界面状态；编辑和排序落盘失败时保持原列表。
    fn commit_profile_metadata(&mut self, profiles: Vec<ProfileMeta>) -> anyhow::Result<()> {
        let mut config = self.config.clone();
        config.profiles = profiles.clone();
        config.active_profile = self.active_profile.clone();
        config.save(&self.paths.config_file)?;
        self.config = config;
        self.profiles = profiles;
        Ok(())
    }

    /// 拖动仅调整展示顺序，不修改激活 ID、profile 文件或正在运行的内核。
    fn reorder_profiles(&mut self, source_id: &str, target_id: &str, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        let mut profiles = self.profiles.clone();
        if !profile::reorder_profiles(&mut profiles, source_id, target_id) {
            return;
        }
        self.profile_error = None;
        if let Err(error) = self.commit_profile_metadata(profiles) {
            log_error!("profile", "保存配置排序失败：{error:#}");
            self.profile_error = Some(t!("profiles.save_failed").into_owned());
        }
        cx.notify();
    }

    /// 配置页动作互斥锁：模式/节点切换与恢复、手动忙态、行内编辑或自动更新进行中时，
    /// 暂停其他会修改配置列表 / profile 文件的操作，避免并发写与下标漂移。
    fn profile_actions_locked(&self) -> bool {
        self.core_state == CoreState::Starting
            || self.tun_state == SwitchState::Starting
            || self.mode_switching
            || self.node_switching
            || self.proxies_loading
            || self.profile_busy.is_some()
            || self.editing_profile_index.is_some()
            || self.auto_update_in_flight.is_some()
    }

    /// 打开或关闭添加配置的内联表单。
    fn toggle_profile_form(&mut self, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        self.profile_form_open = !self.profile_form_open;
        if !self.profile_form_open {
            self.profile_error = None;
        }
        cx.notify();
    }

    /// 确认添加订阅：后台下载并校验，通过后保存并自动激活。
    fn add_subscription(&mut self, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        let url = self.profile_form_url.read(cx).content().trim().to_owned();
        if let Err(error) = profile::validate_subscription_url(&url) {
            self.profile_error = Some(error.to_string());
            cx.notify();
            return;
        }
        // 间隔先于下载校验：非法输入立即反馈，不浪费一次下载。
        let interval_input = self
            .profile_form_interval
            .read(cx)
            .content()
            .trim()
            .to_owned();
        let interval = match profile::parse_update_interval(&interval_input) {
            Ok(minutes) => minutes,
            Err(error) => {
                self.profile_error =
                    Some(t!("profiles.interval_invalid", error = error.to_string()).into_owned());
                cx.notify();
                return;
            }
        };
        let name = {
            let input = self.profile_form_name.read(cx).content().trim().to_owned();
            if input.is_empty() {
                profile::default_name_from_url(&url)
                    .unwrap_or_else(|| t!("profiles.default_name").into_owned())
            } else {
                input
            }
        };

        let version = self.config.mihomo_version.clone();
        let paths = self.paths.clone();
        let baseline_before = self.baseline.clone();
        self.profile_busy = Some(t!("profiles.busy_downloading").into_owned());
        let download_proxy = self.subscription_proxy();
        self.profile_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let url_inner = url.clone();
            let host = host_of_url(&url).to_owned();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let content =
                        profile::download_subscription(&url_inner, download_proxy.as_ref())?;
                    let id = profile::new_profile_id();
                    let runtime = profile::validate_and_store(&paths, &version, &id, &content)?;
                    Ok::<_, anyhow::Error>((id, runtime))
                })
                .await;

            let _ = this.update(cx, |this, cx| match result {
                Ok((id, runtime)) => {
                    this.profile_busy = None;
                    this.profile_form_open = false;
                    log_info!("profile", "订阅已下载并保存（{name}，{host}）");
                    let mut meta = profile::subscription_meta(name, url);
                    // 文件已按后台任务生成的 id 落盘，元数据必须使用同一 id。
                    meta.id = id.clone();
                    meta.update_interval_minutes = interval;
                    if interval > 0 {
                        log_info!("profile", "新订阅自动更新间隔：{interval} 分钟");
                    }
                    let index = this.profiles.len();
                    this.profiles.push(meta);
                    this.save_profiles();
                    match this.ensure_fresh_runtime(Some(&id), &baseline_before, runtime) {
                        Ok(fresh_runtime) => this.activate_profile_by_id(index, fresh_runtime, cx),
                        Err(error) => {
                            log_error!("profile", "用最新基线重新合并新订阅失败：{error:#}");
                            this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                            cx.notify();
                        }
                    }
                }
                Err(error) => {
                    this.profile_busy = None;
                    log_error!("profile", "下载订阅失败（{host}）：{error:#}");
                    this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 选择并导入本地 Mihomo YAML；只保存校验后的内容副本，不持久化源文件路径。
    fn import_local_profile(&mut self, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        let preferred_name = self.profile_form_name.read(cx).content().trim().to_owned();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("profiles.file_picker_import")),
        });
        self.profile_busy = Some(t!("profiles.busy_selecting").into_owned());
        self.profile_error = None;
        cx.notify();

        let version = self.config.mihomo_version.clone();
        let paths = self.paths.clone();
        cx.spawn(async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => {
                    // 用户取消属于正常流程，仅恢复表单可操作状态。
                    let _ = this.update(cx, |this, cx| {
                        this.profile_busy = None;
                        cx.notify();
                    });
                    return;
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.profile_busy = None;
                        this.profile_error = Some(
                            t!(
                                "profiles.import_failed",
                                error = concise_error(&format!("{error:#}"), 180)
                            )
                            .into_owned(),
                        );
                        cx.notify();
                    });
                    return;
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.profile_busy = None;
                        this.profile_error = Some(
                            t!(
                                "profiles.import_failed",
                                error = concise_error(&error.to_string(), 180)
                            )
                            .into_owned(),
                        );
                        cx.notify();
                    });
                    return;
                }
            };
            let Some(path) = selected else {
                let _ = this.update(cx, |this, cx| {
                    this.profile_busy = None;
                    cx.notify();
                });
                return;
            };
            let name = if preferred_name.is_empty() {
                profile::default_name_from_path(&path)
                    .unwrap_or_else(|| t!("profiles.default_local_name").into_owned())
            } else {
                preferred_name
            };

            let mut baseline_before = None;
            let _ = this.update(cx, |this, cx| {
                baseline_before = this.baseline.clone();
                this.profile_busy = Some(t!("profiles.busy_importing").into_owned());
                cx.notify();
            });
            let result = cx
                .background_executor()
                .spawn(async move {
                    let content = profile::read_local_config(&path)?;
                    let id = profile::new_profile_id();
                    let runtime = profile::validate_and_store(&paths, &version, &id, &content)?;
                    Ok::<_, anyhow::Error>((id, runtime))
                })
                .await;

            let _ = this.update(cx, |this, cx| match result {
                Ok((id, runtime)) => {
                    this.profile_busy = None;
                    this.profile_form_open = false;
                    log_info!("profile", "本地配置已导入并保存（{name}）");
                    let mut meta = profile::local_meta(name);
                    // 文件已按后台任务生成的 id 落盘，元数据必须使用同一 id。
                    meta.id = id.clone();
                    let index = this.profiles.len();
                    this.profiles.push(meta);
                    this.save_profiles();
                    match this.ensure_fresh_runtime(Some(&id), &baseline_before, runtime) {
                        Ok(fresh_runtime) => this.activate_profile_by_id(index, fresh_runtime, cx),
                        Err(error) => {
                            log_error!("profile", "用最新基线重新合并本地配置失败：{error:#}");
                            this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                            cx.notify();
                        }
                    }
                }
                Err(error) => {
                    this.profile_busy = None;
                    log_error!("profile", "导入本地配置失败：{error:#}");
                    this.profile_error = Some(
                        t!(
                            "profiles.import_failed",
                            error = concise_error(&format!("{error:#}"), 180)
                        )
                        .into_owned(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 重新下载订阅内容并更新时间戳；激活中的配置同时刷新内核。
    fn update_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        let Some(meta) = self.profiles.get(index) else {
            return;
        };
        let Some(url) = meta.url.clone() else {
            return;
        };
        let version = self.config.mihomo_version.clone();
        let paths = self.paths.clone();
        let id = meta.id.clone();
        let baseline_before = self.baseline.clone();
        self.profile_busy = Some(t!("profiles.busy_updating").into_owned());
        let download_proxy = self.subscription_proxy();
        self.profile_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let id_inner = id.clone();
            let host = host_of_url(&url).to_owned();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let content = profile::download_subscription(&url, download_proxy.as_ref())?;
                    let runtime =
                        profile::validate_and_store(&paths, &version, &id_inner, &content)?;
                    Ok::<_, anyhow::Error>(runtime)
                })
                .await;

            let _ = this.update(cx, |this, cx| match result {
                Ok(runtime) => {
                    this.profile_busy = None;
                    let target_index = this.profiles.iter().position(|meta| meta.id == id);
                    let name = target_index
                        .and_then(|idx| this.profiles.get(idx))
                        .map(|meta| meta.name.clone())
                        .unwrap_or_default();
                    log_info!("profile", "订阅已更新（{name}，{host}）");
                    if let Some(idx) = target_index
                        && let Some(meta) = this.profiles.get_mut(idx)
                    {
                        meta.updated_at = profile::now_secs();
                    }
                    this.save_profiles();
                    if this.active_profile.as_deref() == Some(id.as_str()) {
                        let apply_result = this
                            .ensure_fresh_runtime(Some(&id), &baseline_before, runtime)
                            .and_then(|fresh| this.apply_runtime(&fresh, cx));
                        if let Err(error) = apply_result {
                            log_error!("profile", "应用更新后的运行时配置失败：{error:#}");
                            this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                        }
                    }
                    cx.notify();
                }
                Err(error) => {
                    this.profile_busy = None;
                    log_error!("profile", "更新订阅失败（{host}）：{error:#}");
                    this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 订阅自动更新调度：常驻任务每分钟一跳，按墙钟到期比较挑一个到期订阅。
    ///
    /// 挂在 PureClash 实体上（与连接轮询同模式），主窗口关闭、后台自启模式
    /// 下照常运行；睡眠/休眠唤醒后 due-time 立即成立，自动补跑错过的更新。
    /// 首跳延迟 90 秒，避开内核启动、系统代理自愈与就绪探针的窗口。
    fn spawn_profile_update_scheduler(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // 启动缓冲：登录自启阶段不与内核拉起、代理自愈抢时间。
            cx.background_executor()
                .timer(std::time::Duration::from_secs(90))
                .await;
            loop {
                cx.background_executor()
                    .timer(PROFILE_UPDATE_TICK_INTERVAL)
                    .await;
                // 主线程实体回调里挑到期订阅；与手动操作、进行中的自动更新
                // 互斥，内核 Starting 期间不做任何配置变更。
                let index = this
                    .update(cx, |this, _| {
                        if this.profile_actions_locked() || this.core_state == CoreState::Starting {
                            return None;
                        }
                        let now = profile::now_secs();
                        this.profiles
                            .iter()
                            .position(|meta| profile::subscription_due(meta, now))
                    })
                    .ok()
                    .flatten();
                let Some(index) = index else {
                    continue;
                };
                this.update(cx, |this, cx| this.auto_update_profile(index, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// 自动更新一个到期订阅：静默执行（不占用 profile_busy），下载校验与
    /// 手动更新共用链路；失败只记日志与尝试时间，不打扰界面。
    ///
    /// 应用策略分三级：内容与磁盘一致时只刷时间戳跳过一切配置变更（也不必
    /// 再跑内核 `-t` 终审）；有变更且命中激活订阅时优先 controller 热重载
    /// （`PUT /configs?force=true`，进程存活、既有连接不断），热重载失败才
    /// 回退整进程重启，与 Clash Verge Rev 的应用姿态一致。
    ///
    /// 互斥与成功标记的时序：`auto_update_in_flight` 保持到本次更新的应用
    /// 真正结束（热重载完成或回退重启发起）才释放，期间配置页全部动作锁定，
    /// 避免热重载晚到的结果覆盖用户刚做的变更。`updated_at` 只在内容确定
    /// 持久化后刷新：写 runtime 失败会回滚 profile 文件并保留旧 updated_at，
    /// 下次到期重新下载时内容比对不再命中，自然重走完整链路修复 runtime。
    fn auto_update_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        // 选中到期项后再次检查，防止行内编辑与后台更新交错修改同一订阅。
        if self.profile_actions_locked() {
            return;
        }
        let Some(meta) = self.profiles.get(index) else {
            return;
        };
        let Some(url) = meta.url.clone() else {
            return;
        };
        let id = meta.id.clone();
        self.auto_update_in_flight = Some(id.clone());
        let version = self.config.mihomo_version.clone();
        let paths = self.paths.clone();
        let baseline_before = self.baseline.clone();
        let host = host_of_url(&url).to_owned();
        let name = meta.name.clone();
        log_info!("profile", "订阅到期，自动更新开始（{name}，{host}）");
        let download_proxy = self.subscription_proxy();

        cx.spawn(async move |this, cx| {
            let id_inner = id.clone();
            // Ok(None) = 内容无变化；Ok(Some((合并产物, 旧 profile 内容))) =
            // 已落盘新内容，旧内容供写 runtime 失败时回滚（None = 原本无文件）。
            let result = cx
                .background_executor()
                .spawn(async move {
                    let content = profile::download_subscription(&url, download_proxy.as_ref())?;
                    let profile_path = profile::profile_yaml_path(&paths, &id_inner);
                    // 与磁盘上的现有内容直接比对（本地比较，语义等同哈希且
                    // 无碰撞）：一致则磁盘内容已通过校验，跳过落盘与 -t 终审。
                    let existing = std::fs::read_to_string(&profile_path).ok();
                    if existing.as_deref() == Some(content.as_str()) {
                        return Ok::<_, anyhow::Error>(None);
                    }
                    let runtime =
                        profile::validate_and_store(&paths, &version, &id_inner, &content)?;
                    Ok(Some((runtime, existing)))
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                // 配置可能在下载期间被删除；按 id 而非下标定位。
                let index = this.profiles.iter().position(|meta| meta.id == id);
                let Some(index) = index else {
                    this.auto_update_in_flight = None;
                    return;
                };
                // 无论后续应用结果如何都记录尝试时间，顺延下一个完整间隔。
                let now = profile::now_secs();
                if let Some(meta) = this.profiles.get_mut(index) {
                    meta.last_auto_attempt_at = now;
                }
                match result {
                    Ok(None) => {
                        // 内容无变化：只刷时间戳，不产生任何配置变更。
                        if let Some(meta) = this.profiles.get_mut(index) {
                            meta.updated_at = now;
                        }
                        this.save_profiles();
                        this.auto_update_in_flight = None;
                        log_info!(
                            "profile",
                            "订阅自动更新：内容无变化，跳过应用（{name}，{host}）"
                        );
                    }
                    Ok(Some((runtime, existing))) => {
                        // 非激活订阅只落盘 profile 文件，不动内核：落盘完成
                        // 即本次更新结束。
                        if this.active_profile.as_deref() != Some(id.as_str()) {
                            if let Some(meta) = this.profiles.get_mut(index) {
                                meta.updated_at = now;
                            }
                            this.save_profiles();
                            this.auto_update_in_flight = None;
                            log_info!(
                                "profile",
                                "订阅自动更新成功（{name}，{host}，非激活仅落盘）"
                            );
                            cx.notify();
                            return;
                        }
                        // 激活订阅：先确认基线未漂移再写入 runtime；任一步失败回滚 profile 文件并保留
                        // 旧 updated_at——否则下次到期会因下载内容与磁盘相同走跳过路径。
                        let runtime = match this
                            .ensure_fresh_runtime(Some(&id), &baseline_before, runtime)
                            .and_then(|fresh| {
                                write_runtime(&this.paths, &fresh)?;
                                Ok(fresh)
                            }) {
                            Ok(runtime) => runtime,
                            Err(error) => {
                                let profile_path = profile::profile_yaml_path(&this.paths, &id);
                                let rollback = match existing.as_deref() {
                                    Some(old_content) => crate::platform::file::atomic_write(
                                        &profile_path,
                                        old_content.as_bytes(),
                                    ),
                                    None => std::fs::remove_file(&profile_path)
                                        .map_err(anyhow::Error::from),
                                };
                                if let Err(rollback_error) = rollback {
                                    // 回滚失败只记日志：该场景需要磁盘写连续两次
                                    // 失败，概率极低，下次到期仍会重试。
                                    log_error!("profile", "回滚订阅文件失败：{rollback_error:#}");
                                }
                                this.save_profiles();
                                this.auto_update_in_flight = None;
                                log_error!(
                                    "profile",
                                    "写入运行时配置失败，已回滚订阅内容（{name}，{host}）：{error:#}"
                                );
                                cx.notify();
                                return;
                            }
                        };
                        // runtime 已持久化：从这一刻起内容终将生效（热重载/
                        // 重启/下次启动），刷新 updated_at 是安全的。
                        if let Some(meta) = this.profiles.get_mut(index) {
                            meta.updated_at = now;
                        }
                        this.save_profiles();
                        log_info!("profile", "订阅自动更新成功（{name}，{host}）");
                        if !this.mihomo_running() {
                            // 内核未运行（含启动中）：新 runtime 下次启动时生效。
                            this.auto_update_in_flight = None;
                            log_info!("profile", "内核未运行，新配置将在下次启动时生效");
                            cx.notify();
                            return;
                        }
                        match this.controller() {
                            Some(controller) => {
                                // 热重载优先：互斥保持到热重载结束（或回退
                                // 重启发起）后才释放；此时 runtime 已落盘，
                                // 重启路径由 Starting 状态与启动代次机制接管。
                                let runtime_yaml = runtime;
                                let generation = this.core_start_generation;
                                cx.spawn(async move |this, cx| {
                                    let result = cx
                                        .background_executor()
                                        .spawn(
                                            async move { controller.reload_config(&runtime_yaml) },
                                        )
                                        .await;
                                    let _ = this.update(cx, |this, cx| {
                                        this.auto_update_in_flight = None;
                                        if this.core_start_generation != generation
                                            || !this.mihomo_running()
                                        {
                                            // 热重载期间内核已被用户停止或重启，不复活旧内核。
                                            cx.notify();
                                            return;
                                        }
                                        match result {
                                            Ok(()) => {
                                                log_info!(
                                                    "profile",
                                                    "新配置已热重载生效（内核未重启）"
                                                );
                                                this.fetch_runtime_state(cx);
                                            }
                                            Err(error) => {
                                                log_warn!(
                                                    "profile",
                                                    "热重载失败，回退重启内核生效：{error:#}"
                                                );
                                                this.restart_core(cx);
                                            }
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }
                            None => {
                                // 基线不可用导致没有 controller 时退回重启路径。
                                log_warn!("profile", "controller 不可用，回退重启内核生效");
                                this.restart_core(cx);
                                this.auto_update_in_flight = None;
                            }
                        }
                    }
                    Err(error) => {
                        this.save_profiles();
                        this.auto_update_in_flight = None;
                        log_warn!("profile", "订阅自动更新失败（{name}，{host}）：{error:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开订阅编辑器，回填链接与更新间隔；添加表单和行内编辑互斥。
    fn edit_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.profile_actions_locked() || self.profile_form_open {
            return;
        }
        let Some(meta) = self.profiles.get(index) else {
            return;
        };
        let Some(url) = meta.url.clone() else {
            return;
        };
        self.editing_profile_index = Some(index);
        let initial = if meta.update_interval_minutes == 0 {
            String::new()
        } else {
            meta.update_interval_minutes.to_string()
        };
        self.profile_edit_url
            .update(cx, |input, cx| input.set_content(url, cx));
        self.profile_form_interval
            .update(cx, |input, cx| input.set_content(initial, cx));
        self.profile_error = None;
        cx.notify();
    }

    /// 保存链接与间隔；全部校验及原子持久化成功后，链接改变才立即更新订阅。
    fn save_profile_edits(&mut self, cx: &mut Context<Self>) {
        if self.profile_busy.is_some() || self.auto_update_in_flight.is_some() {
            return;
        }
        let Some(index) = self.editing_profile_index else {
            return;
        };
        let mut profiles = self.profiles.clone();
        let Some(meta) = profiles.get_mut(index) else {
            return;
        };
        let result = profile::edit_subscription_metadata(
            meta,
            self.profile_edit_url.read(cx).content(),
            self.profile_form_interval.read(cx).content(),
            profile::now_secs(),
        );
        let url_changed = match result {
            Ok(changed) => changed,
            Err(error) => {
                self.profile_error =
                    Some(t!("profiles.edit_invalid", error = error.to_string()).into_owned());
                cx.notify();
                return;
            }
        };
        if let Err(error) = self.commit_profile_metadata(profiles) {
            // 保留输入和编辑态，用户可重试；不启动下载，也不显示未落盘的新值。
            log_error!("profile", "保存订阅编辑失败：{error:#}");
            self.profile_error = Some(t!("profiles.save_failed").into_owned());
            cx.notify();
            return;
        }
        self.editing_profile_index = None;
        self.profile_error = None;
        self.profile_edit_url
            .update(cx, |input, cx| input.set_content(String::new(), cx));
        if url_changed {
            // 保留新地址以便重试；下载或校验失败时原 profile/runtime 仍然可用。
            log_info!("profile", "订阅链接已修改，立即更新订阅");
            self.update_profile(index, cx);
        }
        cx.notify();
    }

    /// 取消行内编辑，不落盘；清除链接输入，避免长期保留已放弃的地址。
    fn cancel_profile_edit(&mut self, cx: &mut Context<Self>) {
        if self.editing_profile_index.take().is_some() {
            self.profile_edit_url
                .update(cx, |input, cx| input.set_content(String::new(), cx));
            self.profile_error = None;
            cx.notify();
        }
    }
    /// 删除配置；激活中的配置会同时回退到内置默认配置。
    fn delete_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        let Some(meta) = self.profiles.get(index) else {
            return;
        };
        let id = meta.id.clone();
        let name = meta.name.clone();
        let was_active = self.active_profile.as_deref() == Some(id.as_str());
        let previous_content = if was_active {
            match profile::read_profile(&self.paths, &id) {
                Ok(content) => Some(content),
                Err(error) => {
                    self.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let default_runtime = if was_active {
            match profile::prepare_runtime(
                &self.paths,
                self.baseline.as_ref(),
                &self.config.mihomo_version,
                None,
            ) {
                Ok(runtime) => Some(runtime),
                Err(error) => {
                    self.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        if let Err(error) = profile::delete_profile_file(&self.paths, &id) {
            self.profile_error = Some(concise_error(&format!("{error:#}"), 200));
            cx.notify();
            return;
        }
        if let Some(runtime) = default_runtime
            && let Err(error) = write_runtime(&self.paths, &runtime)
        {
            // runtime 提交失败时恢复刚删除的配置，保持激活态和当前内核均不变。
            let restore_error = previous_content.as_deref().and_then(|content| {
                crate::platform::file::atomic_write(
                    &profile::profile_yaml_path(&self.paths, &id),
                    content.as_bytes(),
                )
                .err()
            });
            self.profile_error = Some(match restore_error {
                Some(restore_error) => concise_error(
                    &format!("{error:#}；恢复原配置也失败：{restore_error:#}"),
                    240,
                ),
                None => concise_error(&format!("{error:#}"), 200),
            });
            cx.notify();
            return;
        }
        self.profiles.remove(index);
        log_info!(
            "profile",
            "已删除配置 {name}{}",
            if was_active {
                "（激活中，已切回默认配置）"
            } else {
                ""
            }
        );
        if was_active {
            self.active_profile = None;
            if self.core_active() {
                self.restart_core(cx);
            }
        } else {
            cx.notify();
        }
        self.save_profiles();
    }

    /// 点击行激活配置：校验合并产物后写入 runtime.yaml，运行中则重启内核。
    fn activate_profile_clicked(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.profile_actions_locked() {
            return;
        }
        let Some(meta) = self.profiles.get(index) else {
            return;
        };
        if self.active_profile.as_deref() == Some(meta.id.as_str()) {
            return;
        }
        let id = meta.id.clone();
        let name = meta.name.clone();
        let version = self.config.mihomo_version.clone();
        let paths = self.paths.clone();
        let baseline_before = self.baseline.clone();
        self.profile_busy = Some(t!("profiles.busy_activating").into_owned());
        self.profile_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let id_inner = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let content = profile::read_profile(&paths, &id_inner)?;
                    let runtime = merge_runtime(&content, &ensure_baseline(&paths)?)?;
                    validate_kernel_config(&paths, &version, &runtime)?;
                    Ok::<_, anyhow::Error>((content, runtime))
                })
                .await;

            let _ = this.update(cx, |this, cx| match result {
                Ok((_, runtime)) => {
                    this.profile_busy = None;
                    let previous_active = this.active_profile.clone();
                    // 先更新 active_profile 再调用 apply_runtime：内核重启（含 TUN 订阅直连
                    // 端口准备或失败回退）会按 active_profile 重新合并配置，必须指向新配置。
                    this.active_profile = Some(id.clone());
                    let apply_result = this
                        .ensure_fresh_runtime(Some(&id), &baseline_before, runtime)
                        .and_then(|fresh| this.apply_runtime(&fresh, cx));
                    match apply_result {
                        Ok(()) => {
                            log_info!("profile", "已激活配置 {name}");
                            this.save_profiles();
                        }
                        Err(error) => {
                            this.active_profile = previous_active;
                            log_error!("profile", "激活配置 {name} 时写入 runtime 失败：{error:#}");
                            this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                            cx.notify();
                        }
                    }
                }
                Err(error) => {
                    this.profile_busy = None;
                    log_error!("profile", "激活配置 {name} 前的校验失败：{error:#}");
                    this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 切回内置默认配置（仅 DIRECT）：与订阅激活同一条校验链路，成功后记录。
    fn activate_default_profile(&mut self, cx: &mut Context<Self>) {
        if self.profile_actions_locked() || self.active_profile.is_none() {
            return;
        }
        let version = self.config.mihomo_version.clone();
        let paths = self.paths.clone();
        let baseline_before = self.baseline.clone();
        self.profile_busy = Some(t!("profiles.busy_activating").into_owned());
        self.profile_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let default_path = &paths.default_mihomo_config_file;
                    let content = std::fs::read_to_string(default_path).map_err(|error| {
                        anyhow::anyhow!("无法读取默认配置 {}: {error}", default_path.display())
                    })?;
                    let runtime = merge_runtime(&content, &ensure_baseline(&paths)?)?;
                    validate_kernel_config(&paths, &version, &runtime)?;
                    Ok::<_, anyhow::Error>(runtime)
                })
                .await;

            let _ = this.update(cx, |this, cx| match result {
                Ok(runtime) => {
                    this.profile_busy = None;
                    let previous_active = this.active_profile.clone();
                    // active_profile 记为空即代表默认配置；先更新再重启内核，避免重启期间读到旧配置。
                    this.active_profile = None;
                    let apply_result = this
                        .ensure_fresh_runtime(None, &baseline_before, runtime)
                        .and_then(|fresh| this.apply_runtime(&fresh, cx));
                    match apply_result {
                        Ok(()) => {
                            log_info!("profile", "已切回内置默认配置");
                            this.save_profiles();
                        }
                        Err(error) => {
                            this.active_profile = previous_active;
                            log_error!("profile", "切回默认配置时写入 runtime 失败：{error:#}");
                            this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                            cx.notify();
                        }
                    }
                }
                Err(error) => {
                    this.profile_busy = None;
                    log_error!("profile", "切回默认配置前的校验失败：{error:#}");
                    this.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 若后台生成 runtime 期间本地基线发生变化（如切换模式、TUN 或监听），用最新基线重新合并校验。
    fn ensure_fresh_runtime(
        &self,
        profile_id: Option<&str>,
        baseline_before: &Option<crate::mihomo::config::LocalBaseline>,
        runtime: String,
    ) -> anyhow::Result<String> {
        if &self.baseline == baseline_before {
            return Ok(runtime);
        }
        profile::prepare_runtime(
            &self.paths,
            self.baseline.as_ref(),
            &self.config.mihomo_version,
            profile_id,
        )
    }

    /// 激活/更新配置后的落地动作：运行中则重启内核让配置真实生效。
    fn apply_runtime(&mut self, runtime_yaml: &str, cx: &mut Context<Self>) -> anyhow::Result<()> {
        // 先落地 runtime.yaml，未运行时下次启动直接使用新配置。
        write_runtime(&self.paths, runtime_yaml)?;
        if self.core_active() {
            self.restart_core(cx);
        } else {
            cx.notify();
        }
        Ok(())
    }

    /// 添加订阅后按索引激活：补齐激活态并重启内核。
    fn activate_profile_by_id(
        &mut self,
        index: usize,
        runtime_yaml: String,
        cx: &mut Context<Self>,
    ) {
        let id = self.profiles.get(index).map(|meta| meta.id.clone());
        if let Some(id) = id {
            let previous_active = self.active_profile.clone();
            self.active_profile = Some(id);
            match self.apply_runtime(&runtime_yaml, cx) {
                Ok(()) => {
                    log_info!("profile", "新配置已激活并按需重启内核");
                    self.save_profiles();
                }
                Err(error) => {
                    self.active_profile = previous_active;
                    log_error!("profile", "应用新配置的运行时写入失败：{error:#}");
                    self.profile_error = Some(concise_error(&format!("{error:#}"), 200));
                    cx.notify();
                }
            }
        }
    }
}

impl Render for PureClash {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let content = crate::platform::apply_ui_font(
            div()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .text_color(palette.text)
                .child(render_titlebar(self, palette, window, cx))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(render_sidebar(self, palette, window, cx))
                        .child(render_page(self, palette, window, cx))
                        .children(crate::app::about::render_update_install_modal(
                            self, palette, window, cx,
                        )),
                ),
        );

        #[cfg(target_os = "linux")]
        return linux_client_side_decorations(content, palette, window);

        #[cfg(not(target_os = "linux"))]
        content.into_any_element()
    }
}
fn system_proxy_state_file(paths: &AppPaths) -> std::path::PathBuf {
    paths.data_dir.join("system-proxy.json")
}

/// 订阅日志只保留 host（含可选端口），userinfo 与完整 URL 均不进入日志。
fn host_of_url(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority)
}

fn save_system_proxy_state(paths: &AppPaths, snapshot: &SystemProxySnapshot) -> anyhow::Result<()> {
    std::fs::create_dir_all(&paths.data_dir)?;
    let bytes = serde_json::to_vec_pretty(snapshot)?;
    let file = system_proxy_state_file(paths);
    let temporary = paths.data_dir.join("system-proxy.json.tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(temporary, file)?;
    Ok(())
}

fn load_system_proxy_state(paths: &AppPaths) -> Option<SystemProxySnapshot> {
    let content = std::fs::read_to_string(system_proxy_state_file(paths)).ok()?;
    serde_json::from_str(&content).ok()
}

fn clear_system_proxy_state(paths: &AppPaths) {
    let _ = std::fs::remove_file(system_proxy_state_file(paths));
}

/// 启用系统代理，捕获并返回托管前的用户设置快照。
fn enable_system_proxy(
    paths: &AppPaths,
    http_server: &str,
    socks_server: Option<&str>,
    bypass: &[String],
) -> anyhow::Result<()> {
    let snapshot = capture_system_proxy().inspect_err(|error| {
        log_error!("proxy", "捕获用户既有系统代理设置失败：{error:#}");
    })?;
    // 状态必须先于系统设置落盘；应用在 set_system_proxy 后崩溃时，下次启动
    // 仍能恢复用户原配置。
    save_system_proxy_state(paths, &snapshot).inspect_err(|error| {
        log_error!("proxy", "系统代理托管状态文件落盘失败：{error:#}");
    })?;
    if let Err(apply_error) = set_system_proxy_endpoints(http_server, socks_server, bypass) {
        log_error!("proxy", "写入系统代理设置失败：{apply_error:#}");
        match restore_system_proxy(&snapshot) {
            Ok(()) => clear_system_proxy_state(paths),
            Err(restore_error) => {
                log_error!(
                    "proxy",
                    "写入失败后自动恢复原系统代理也失败：{restore_error:#}"
                );
                return Err(anyhow::anyhow!(
                    "{apply_error:#}；自动恢复原系统代理也失败：{restore_error:#}"
                ));
            }
        }
        return Err(apply_error);
    }
    Ok(())
}

/// 系统代理操作失败的界面文案。
fn system_proxy_error(error: &anyhow::Error) -> String {
    t!(
        "app.system_proxy_failed",
        error = concise_error(&format!("{error:#}"), 160)
    )
    .into_owned()
}

/// TUN 自动回退时保留可操作的失败原因，但限制长度，避免平台命令输出撑坏横幅。
fn tun_reverted_error(error: &anyhow::Error) -> String {
    t!(
        "app.tun_reverted",
        error = concise_error(&format!("{error:#}"), 180)
    )
    .into_owned()
}

/// 系统代理 / TUN 操作失败的提示横幅。
fn order_groups(groups: &mut [GroupSnapshot], order: &[String]) {
    groups.sort_by_key(|group| {
        if group.name == "GLOBAL" {
            (0usize, 0usize)
        } else {
            let position = order
                .iter()
                .position(|name| name == &group.name)
                .unwrap_or(usize::MAX);
            (1usize, position)
        }
    });
}

/// 未手动操作过分组的默认展开规则：单组超过 [`PROXY_AUTO_COLLAPSE_NODES`]
/// 直接折叠；其余组按显示顺序消耗 [`PROXY_AUTO_EXPAND_NODE_BUDGET`] 节点预算，
/// 超出后默认折叠，保证代理页初始渲染量有上界，大订阅不再卡死界面。
fn section_heading(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    icon_path: &'static str,
    palette: Palette,
) -> AnyElement {
    let title = title.into();
    let detail = detail.into();
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .size_8()
                .rounded_sm()
                .flex()
                .items_center()
                .justify_center()
                .bg(palette.accent_soft)
                .child(icon(icon_path, palette.accent, 16.0)),
        )
        .child(
            div()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text)
                        .child(title),
                )
                .child(
                    div()
                        .mt_1()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(detail),
                ),
        )
        .into_any_element()
}

fn info_line(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    positive: bool,
    palette: Palette,
) -> AnyElement {
    let label = label.into();
    let value = value.into();
    div()
        .min_h(px(34.0))
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(palette.border)
        .child(div().text_xs().text_color(palette.muted).child(label))
        .child(
            div()
                .text_xs()
                .text_color(if positive {
                    palette.success
                } else {
                    palette.text
                })
                .child(value),
        )
        .into_any_element()
}

fn icon(path: &'static str, color: gpui::Rgba, size: f32) -> AnyElement {
    gpui::svg()
        .path(path)
        .size(px(size))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

fn tr(key: &'static str) -> SharedString {
    SharedString::from(t!(key).into_owned())
}

/// 设置页只展示提交前八位，完整 SHA 仍保存在 Geo 数据状态文件中。
fn short_revision(revision: &str) -> String {
    revision.chars().take(8).collect()
}

fn concise_error(error: &str, max_chars: usize) -> String {
    let mut concise: String = error.chars().take(max_chars).collect();
    if error.chars().count() > max_chars {
        concise.push('…');
    }
    concise
}

/// 字节数人性化展示；超过 1KB 保留一位小数。
fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 实时速度展示：字节数 + `/s` 后缀。
fn format_speed(bytes_per_second: u64) -> String {
    format!("{}/s", format_bytes(bytes_per_second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_formatting_stays_readable_across_scales() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(2516582), "2.4 MB");
        assert_eq!(format_speed(8_912_896), "8.5 MB/s");
    }

    #[test]
    fn locales_cover_core_navigation_and_pages() {
        assert_eq!(t!("page.overview", locale = "zh-CN"), "概览");
        assert_eq!(t!("page.overview", locale = "en-US"), "Overview");
        assert_eq!(
            t!("connections.detail", locale = "zh-CN"),
            "实时数据来自 Mihomo controller"
        );
        assert_eq!(
            t!("connections.detail", locale = "en-US"),
            "Live data from the Mihomo controller"
        );
        assert_eq!(
            t!("app.tun_reverted", locale = "zh-CN", error = "DNS 未接管"),
            "TUN 启用失败，已自动关闭并重启内核：DNS 未接管"
        );
        // 错误类文案必须使用 rust-i18n 的 `%{name}` 语法，不能把占位符原样展示。
        assert_eq!(
            t!("about.check_failed", locale = "zh-CN", error = "连接超时"),
            "检查更新失败：连接超时"
        );
        assert_eq!(
            t!("about.check_failed", locale = "en-US", error = "timed out"),
            "Update check failed: timed out"
        );
        assert_eq!(
            t!(
                "settings.geodata_version",
                locale = "zh-CN",
                revision = "d2a52e8a",
                updated = "2026-08-31"
            ),
            "版本 d2a52e8a · 更新于 2026-08-31"
        );
        assert_eq!(
            t!(
                "settings.geodata_update_failed",
                locale = "en-US",
                error = "timed out"
            ),
            "Geo data update failed: timed out"
        );
        assert_eq!(
            t!(
                "profiles.import_failed",
                locale = "zh-CN",
                error = "配置格式错误"
            ),
            "导入本地配置失败：配置格式错误"
        );
        assert_eq!(
            t!(
                "profiles.import_failed",
                locale = "en-US",
                error = "invalid config"
            ),
            "Local profile import failed: invalid config"
        );
        assert_eq!(
            t!(
                "app.system_proxy_failed",
                locale = "zh-CN",
                error = "访问被拒绝"
            ),
            "系统代理设置失败：访问被拒绝"
        );
        assert_eq!(
            t!(
                "app.system_proxy_failed",
                locale = "en-US",
                error = "access denied"
            ),
            "Failed to set system proxy: access denied"
        );
    }

    #[test]
    fn tray_tooltips_cover_locales_and_runtime_states() {
        let chinese = t!(
            "tray.tooltip",
            locale = "zh-CN",
            core = "运行中",
            system_proxy = "开启",
            tun = "关闭"
        );
        let english = t!(
            "tray.tooltip",
            locale = "en-US",
            core = "Stopped",
            system_proxy = "Off",
            tun = "On"
        );

        assert_eq!(
            chinese,
            "Pure Clash\n内核：运行中\n系统代理：开启\nTUN：关闭"
        );
        assert_eq!(
            english,
            "Pure Clash\nCore: Stopped\nSystem proxy: Off\nTUN: On"
        );
        // Windows NOTIFYICONDATAW 的 szTip 只容纳 128 个 UTF-16 单元，需预留结尾 NUL。
        assert!(chinese.encode_utf16().count() <= 127);
        assert!(english.encode_utf16().count() <= 127);

        assert_eq!(t!("tray.menu_open", locale = "zh-CN"), "打开 Pure Clash");
        assert_eq!(t!("tray.menu_quit", locale = "zh-CN"), "退出");
        assert_eq!(t!("tray.menu_open", locale = "en-US"), "Open Pure Clash");
        assert_eq!(t!("tray.menu_quit", locale = "en-US"), "Quit");
    }

    #[test]
    fn concise_error_preserves_utf8_boundaries() {
        assert_eq!(concise_error("启动失败", 2), "启动…");
        assert_eq!(concise_error("short", 10), "short");
    }

    #[test]
    fn subscription_log_host_drops_userinfo_and_path() {
        assert_eq!(
            host_of_url("https://user:password@example.com:8443/sub?token=secret"),
            "example.com:8443"
        );
        assert_eq!(host_of_url("https://[::1]:9090/sub"), "[::1]:9090");
    }

    #[test]
    fn tun_status_requires_running_core_and_controller_confirmation() {
        // 授权中、controller 已就绪但网卡仍初始化中都显示过渡态；确认才显示开启。
        assert_eq!(
            tun_visible_state(CoreState::Starting, SwitchState::Starting),
            SwitchState::Starting
        );
        assert_eq!(
            tun_visible_state(CoreState::Running, SwitchState::Starting),
            SwitchState::Starting
        );
        assert_eq!(
            tun_visible_state(CoreState::Running, SwitchState::On),
            SwitchState::On
        );
        assert_eq!(
            tun_visible_state(CoreState::Starting, SwitchState::On),
            SwitchState::Starting
        );
        // 失败回退和手动停止后，即使有过期状态也不得卡在启动中或显示已开启。
        for state in [SwitchState::Off, SwitchState::Starting, SwitchState::On] {
            assert_eq!(
                tun_visible_state(CoreState::Stopped, state),
                SwitchState::Off
            );
        }
        assert_eq!(
            tun_visible_state(CoreState::Running, SwitchState::Off),
            SwitchState::Off
        );
        assert_eq!(t!("status.starting", locale = "zh-CN"), "启动中…");
        assert_eq!(t!("status.starting", locale = "en-US"), "Starting…");
    }

    #[test]
    fn autostart_elevation_policy_matches_platform_service_model() {
        assert!(startup_allows_interactive_elevation(
            StartupMode::Interactive
        ));
        #[cfg(target_os = "windows")]
        assert!(startup_allows_interactive_elevation(StartupMode::Autostart));
        #[cfg(not(target_os = "windows"))]
        assert!(!startup_allows_interactive_elevation(
            StartupMode::Autostart
        ));
    }
}
