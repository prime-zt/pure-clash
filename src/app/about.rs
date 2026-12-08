//! 关于页：应用标识、版本、更新检查与新版本 release 说明、源码仓库及开源组件清单。

use std::{borrow::Cow, cmp::Ordering, collections::HashSet, io::Read};

use gpui::{AnyElement, Context, SharedString, Styled, div, px};
use jiff::{Timestamp, tz::TimeZone};
use rust_i18n::t;
use serde::Deserialize;

use super::*;
use crate::assets::{
    ICON_APP, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_GIT_BRANCH, ICON_REFRESH_CW,
};
use crate::theme::{FontWeightExt, Palette};

/// 源码仓库地址；发布仓库变动时请同步更新 [`RELEASES_LIST_API_URL`]。
const SOURCE_CODE_URL: &str = "https://github.com/prime-zt/pure-clash";
const RELEASES_URL: &str = "https://github.com/prime-zt/pure-clash/releases/latest";
const RELEASE_TAG_URL_PREFIX: &str = "https://github.com/prime-zt/pure-clash/releases/tag/";
/// GitHub Releases 列表端点：一次拉取最多 100 条发布记录，筛选所有严格新于当前版本的正式版。
const RELEASES_LIST_API_URL: &str =
    "https://api.github.com/repos/prime-zt/pure-clash/releases?per_page=100";
/// Releases API 响应体积上限，避免异常响应占用过多内存。
const MAX_RELEASES_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// 开源组件清单：(名称, 在项目中的用途, 许可证)。
const OPEN_SOURCE_COMPONENTS: &[(&str, &str, &str)] = &[
    ("Mihomo 内核", "独立代理核心进程", "GPL-3.0"),
    ("Wintun", "TUN 虚拟网卡驱动", "随官方分发包许可"),
    ("GPUI", "界面框架（Zed）", "Apache-2.0"),
    (
        "tray-icon / ksni",
        "Windows / Linux 系统托盘",
        "MIT OR Apache-2.0 · Unlicense",
    ),
    ("ureq", "订阅下载与控制器 REST 调用", "MIT OR Apache-2.0"),
    ("rust-i18n", "界面多语言", "MIT"),
    (
        "serde / serde_yaml / serde_json",
        "配置解析与序列化",
        "MIT OR Apache-2.0",
    ),
    ("anyhow", "错误处理与上下文", "MIT OR Apache-2.0"),
    ("uuid", "随机 secret 与配置标识", "MIT OR Apache-2.0"),
];

/// GitHub Releases 中的单条正式版本信息（面向纯文本展示）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReleaseInfo {
    /// 原始 tag（例如 `v0.3.2`）。
    pub(super) tag: String,
    /// 去除 `v`/`V` 前缀后的版本号（例如 `0.3.2`）。
    pub(super) version: String,
    /// 发布标题；与 tag 或版本号相同时界面不重复显示。
    pub(super) name: String,
    /// 本地时区发布日期（`YYYY-MM-DD`），缺失时为空。
    pub(super) published_date: String,
    /// 标准化换行后的纯文本 release 说明。
    pub(super) body: String,
    /// 该版本的 GitHub Release 页面地址（仅允许同仓库安全 tag）。
    pub(super) html_url: String,
}

/// 一次更新检查的完整结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UpdateCheckResult {
    /// 仓库中最新的正式版本号；尚无任何正式 release 时为 `None`。
    pub(super) latest_version: Option<String>,
    /// 所有严格新于当前版本的正式 release，按版本号从新到旧排序。
    pub(super) newer_releases: Vec<ReleaseInfo>,
}

/// 关于页的更新检查状态；使用结构化状态以便切换界面语言时即时刷新文案。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UpdateStatus {
    UpToDate,
    NoRelease,
    Available { latest: String, count: usize },
    Failed(String),
}

#[derive(Deserialize)]
struct GitHubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// 返回用于更新比对的当前版本号；debug 构建允许通过 `PURE_CLASH_TEST_VERSION`
/// 覆盖，便于本地预览跨多版本的更新说明，release 构建始终使用包版本号。
pub(super) fn effective_current_version() -> Cow<'static, str> {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("PURE_CLASH_TEST_VERSION") {
        let trimmed = value.trim().trim_start_matches(['v', 'V']);
        if !trimmed.is_empty() {
            return Cow::Owned(trimmed.to_owned());
        }
    }
    Cow::Borrowed(PureClash::CURRENT_VERSION)
}

pub(super) fn render_about(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let current_version = effective_current_version();

    div()
        .w_full()
        .min_w_0()
        .p_6()
        .flex()
        .flex_col()
        .gap_4()
        // 应用标识：大图标 + 名称 + 版本 + 检查更新操作。
        .child(render_identity_card(app, &current_version, palette, cx))
        // 发现新版本时展示当前版本之后的全部 release 文档（默认仅展开最新版本，其余折叠）。
        .children(
            (!app.update_releases.is_empty())
                .then(|| render_releases_card(app, &current_version, palette, cx)),
        )
        // 源码仓库。
        .child(
            div()
                .p_4()
                .rounded_md()
                .flex()
                .flex_col()
                .gap_2()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(section_heading(
                    tr("about.source_repo"),
                    tr("about.source_repo_detail"),
                    ICON_GIT_BRANCH,
                    palette,
                ))
                .child(
                    div()
                        .id("about-repo-link")
                        .mt_1()
                        .px_3()
                        .h(px(32.0))
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|style| style.bg(palette.surface_alt))
                        .text_sm()
                        .text_color(palette.accent)
                        .child(SOURCE_CODE_URL)
                        .on_click(|_, _, _| open_project_url(SOURCE_CODE_URL)),
                ),
        )
        // 开源组件清单。
        .child(
            div()
                .p_4()
                .rounded_md()
                .flex()
                .flex_col()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(section_heading(
                    tr("about.components"),
                    tr("about.components_detail"),
                    ICON_GIT_BRANCH,
                    palette,
                ))
                .child(
                    div().mt_3().flex().flex_col().gap_1().children(
                        OPEN_SOURCE_COMPONENTS
                            .iter()
                            .map(|(name, purpose, license)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .px_3()
                                    .h(px(34.0))
                                    .rounded_sm()
                                    .hover(|style| style.bg(palette.surface_alt))
                                    .child(
                                        div()
                                            .w(px(240.0))
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .text_color(palette.text)
                                            .child(*name),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(palette.muted)
                                            .child(*purpose),
                                    )
                                    .child(
                                        div().text_xs().text_color(palette.muted).child(*license),
                                    )
                            }),
                    ),
                ),
        )
        .into_any_element()
}

/// 渲染顶部应用标识卡片：图标、名称、当前版本，以及紧贴版本号下方的检查更新操作与状态。
fn render_identity_card(
    app: &PureClash,
    current_version: &str,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let download_url = app
        .update_releases
        .first()
        .map(|release| release.html_url.clone())
        .unwrap_or_else(|| RELEASES_URL.to_owned());

    div()
        .w_full()
        .min_w_0()
        .p_6()
        .rounded_md()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .child(gpui::img(ICON_APP).size(px(72.0)))
        .child(
            div()
                .mt_1()
                .text_xl()
                .font_semibold()
                .text_color(palette.text)
                .child("Pure Clash"),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(t!("about.version_line", version = current_version).into_owned()),
        )
        .child(
            div()
                .mt_2()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .id("about-check-updates")
                        .h(px(30.0))
                        .px_3()
                        .rounded_sm()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .map(|button| {
                            if app.update_checking {
                                button.opacity(0.6)
                            } else {
                                button.cursor_pointer()
                            }
                        })
                        .bg(palette.accent)
                        .text_xs()
                        .font_medium()
                        .text_color(palette.surface)
                        .child(tr("about.check_updates"))
                        .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(false, cx))),
                )
                .children(app.update_available.then(|| {
                    div()
                        .id("about-open-releases")
                        .h(px(30.0))
                        .px_3()
                        .rounded_sm()
                        .flex_none()
                        .flex()
                        .items_center()
                        .border_1()
                        .border_color(palette.accent)
                        .text_xs()
                        .font_medium()
                        .text_color(palette.accent)
                        .cursor_pointer()
                        .hover(|style| style.bg(palette.accent_soft))
                        .child(tr("about.open_releases"))
                        .on_click(move |_, _, _| open_project_url(&download_url))
                })),
        )
        .children(app.update_checking.then(|| {
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(tr("about.checking"))
        }))
        .children(
            (!app.update_checking)
                .then(|| {
                    app.update_status
                        .as_ref()
                        .map(|status| render_update_status(status, palette))
                })
                .flatten(),
        )
        .into_any_element()
}

/// 渲染当前版本之后的全部新版本 release 说明卡片：默认仅展开最新版本，其余版本折叠可点开。
fn render_releases_card(
    app: &PureClash,
    current_version: &str,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .p_4()
        .rounded_md()
        .flex()
        .flex_col()
        .gap_3()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .child(section_heading(
            tr("about.updates"),
            SharedString::from(
                t!("about.releases_heading", current = current_version).into_owned(),
            ),
            ICON_REFRESH_CW,
            palette,
        ))
        .children(
            app.update_releases
                .iter()
                .enumerate()
                .map(|(index, release)| {
                    let expanded = app.expanded_update_releases.contains(&release.tag);
                    render_release_card(index, release, expanded, palette, cx)
                }),
        )
        .into_any_element()
}

fn render_update_status(status: &UpdateStatus, palette: Palette) -> AnyElement {
    let (text, highlighted) = match status {
        UpdateStatus::UpToDate => (tr("about.up_to_date"), false),
        UpdateStatus::NoRelease => (tr("about.no_release"), false),
        UpdateStatus::Available { latest, count } => {
            let label = if *count > 1 {
                t!(
                    "about.new_version_multi",
                    version = latest.as_str(),
                    count = *count
                )
                .into_owned()
            } else {
                t!("about.new_version", version = latest.as_str()).into_owned()
            };
            (SharedString::from(label), true)
        }
        UpdateStatus::Failed(error) => (
            SharedString::from(t!("about.check_failed", error = error.as_str()).into_owned()),
            false,
        ),
    };

    div()
        .id("about-update-status")
        .min_w_0()
        .truncate()
        .text_xs()
        .map(|el| {
            if highlighted {
                el.font_medium().text_color(palette.accent)
            } else {
                el.text_color(palette.muted)
            }
        })
        .child(text)
        .into_any_element()
}

fn render_release_card(
    index: usize,
    release: &ReleaseInfo,
    expanded: bool,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let show_title =
        !release.name.is_empty() && release.name != release.tag && release.name != release.version;
    let release_url = release.html_url.clone();
    let toggle_tag = release.tag.clone();

    div()
        .w_full()
        .min_w_0()
        .rounded_md()
        .flex()
        .flex_col()
        .bg(palette.surface_alt)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .px_3()
                .py_2()
                .map(|header| {
                    if expanded {
                        header.border_b_1().border_color(palette.border)
                    } else {
                        header
                    }
                })
                .flex()
                .items_center()
                .gap_3()
                // 标题栏主体区域负责展开/折叠，与右侧“查看发布页”独立，避免点链接误触发折叠。
                .child(
                    div()
                        .id(("about-release-toggle", index))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_update_release_expanded(toggle_tag.clone(), cx);
                        }))
                        .child(icon(
                            if expanded {
                                ICON_CHEVRON_DOWN
                            } else {
                                ICON_CHEVRON_RIGHT
                            },
                            palette.muted,
                            14.0,
                        ))
                        .child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .rounded_sm()
                                .flex_none()
                                .bg(palette.accent_soft)
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.accent)
                                .child(SharedString::from(release.tag.clone())),
                        )
                        .children((index == 0).then(|| {
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded_sm()
                                .flex_none()
                                .bg(palette.success_soft)
                                .text_size(px(10.0))
                                .font_medium()
                                .text_color(palette.success)
                                .child(tr("about.latest_tag"))
                        }))
                        .children(show_title.then(|| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(palette.text)
                                .child(SharedString::from(release.name.clone()))
                        }))
                        .child(div().flex_1())
                        .children((!release.published_date.is_empty()).then(|| {
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(SharedString::from(release.published_date.clone()))
                        })),
                )
                .child(
                    div()
                        .id(("about-release-link", index))
                        .flex_none()
                        .text_xs()
                        .text_color(palette.accent)
                        .cursor_pointer()
                        .hover(|style| style.text_color(palette.text))
                        .child(tr("about.view_release"))
                        .on_click(move |_, _, _| open_project_url(&release_url)),
                ),
        )
        .children(expanded.then(|| {
            div()
                .p_3()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .line_height(px(20.0))
                .map(|el| {
                    if release.body.is_empty() {
                        el.text_color(palette.muted)
                            .child(tr("about.empty_release_notes"))
                    } else {
                        el.text_color(palette.text)
                            .child(SharedString::from(release.body.clone()))
                    }
                })
        }))
        .into_any_element()
}

/// 在系统默认浏览器中打开项目仓库或发布页面；只允许本仓库的 HTTPS 链接，
/// 避免把含 shell 元字符的外部地址传给平台启动命令。
fn open_project_url(url: &str) {
    let allowed = url == SOURCE_CODE_URL
        || url == RELEASES_URL
        || url
            .strip_prefix(RELEASE_TAG_URL_PREFIX)
            .is_some_and(is_safe_release_tag);
    if !allowed {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// 查询仓库正式发布列表，返回最新版本号以及所有严格新于 `current_version` 的版本说明。
///
/// 启用系统代理时优先走本机代理，失败后再直连重试一次，避免直连 GitHub API 失败导致无法更新。
pub(super) fn check_updates(
    current_version: &str,
    proxy: Option<&str>,
) -> anyhow::Result<UpdateCheckResult> {
    let releases = match proxy {
        Some(proxy_url) => match fetch_releases_json(RELEASES_LIST_API_URL, Some(proxy_url)) {
            Ok(releases) => releases,
            Err(_) => fetch_releases_json(RELEASES_LIST_API_URL, None)?,
        },
        None => fetch_releases_json(RELEASES_LIST_API_URL, None)?,
    };
    Ok(build_update_check_result(
        releases.unwrap_or_default(),
        current_version,
    ))
}

fn fetch_releases_json(
    url: &str,
    proxy: Option<&str>,
) -> anyhow::Result<Option<Vec<GitHubRelease>>> {
    use anyhow::{Context, anyhow};

    let mut builder = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(15));
    if let Some(proxy_url) = proxy {
        builder = builder.proxy(ureq::Proxy::new(proxy_url).context("更新检查代理地址无效")?);
    }
    let agent = builder.build();
    let response = match agent
        .get(url)
        .set("User-Agent", "pure-clash/update-check")
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(response) => response,
        // 仓库尚无 release 时 GitHub 返回 404，属于正常情况而非故障。
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(error) => return Err(anyhow!("{error}")).context("无法连接更新源"),
    };

    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_RELEASES_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("读取更新源响应失败")?;
    if bytes.len() as u64 > MAX_RELEASES_RESPONSE_BYTES {
        anyhow::bail!("更新源响应体超过大小上限");
    }
    let releases: Vec<GitHubRelease> =
        serde_json::from_slice(&bytes).context("更新源响应格式无效")?;
    Ok(Some(releases))
}

fn build_update_check_result(
    releases: Vec<GitHubRelease>,
    current_version: &str,
) -> UpdateCheckResult {
    let mut seen_versions = HashSet::new();
    let mut formal_releases = Vec::new();

    for release in releases {
        // 与 GitHub `/releases/latest` 语义一致：忽略草稿和预发布版本。
        if release.draft || release.prerelease {
            continue;
        }
        let tag = release.tag_name.trim().to_owned();
        let version = tag.trim_start_matches(['v', 'V']).to_owned();
        if version.is_empty() || !seen_versions.insert(version.clone()) {
            continue;
        }
        let name = release.name.unwrap_or_default().trim().to_owned();
        let published_date = release
            .published_at
            .as_deref()
            .map(format_release_date)
            .unwrap_or_default();
        let body = normalize_release_body(release.body.as_deref().unwrap_or(""));
        let html_url = release_page_url(&tag);
        formal_releases.push(ReleaseInfo {
            tag,
            version,
            name,
            published_date,
            body,
            html_url,
        });
    }

    // 按语义版本号从新到旧排序，避免维护分支补丁打乱展示顺序。
    formal_releases.sort_by(|a, b| compare_versions(&b.version, &a.version));
    let latest_version = formal_releases
        .first()
        .map(|release| release.version.clone());
    let newer_releases = formal_releases
        .into_iter()
        .filter(|release| is_newer_version(&release.version, current_version))
        .collect();

    UpdateCheckResult {
        latest_version,
        newer_releases,
    }
}

fn format_release_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(timestamp) = trimmed.parse::<Timestamp>() {
        return timestamp
            .to_zoned(TimeZone::system())
            .strftime("%Y-%m-%d")
            .to_string();
    }
    if trimmed.len() >= 10 && trimmed.is_ascii() {
        trimmed[..10].to_owned()
    } else {
        String::new()
    }
}

/// 标准化纯文本 release 说明：统一换行符、去除行尾空白，并把 3 个及以上连续空行收敛为段落间距。
fn normalize_release_body(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();
    let mut blank_run = 0usize;
    for line in normalized.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            blank_run = 0;
            lines.push(trimmed_end);
        }
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn is_safe_release_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+'))
}

fn release_page_url(tag: &str) -> String {
    if is_safe_release_tag(tag) {
        format!("{RELEASE_TAG_URL_PREFIX}{tag}")
    } else {
        RELEASES_URL.to_owned()
    }
}

/// 按数值逐段比较两个版本号，段数不足补零，非数字后缀（如 `-rc1`）截断忽略。
pub(super) fn compare_versions(left: &str, right: &str) -> Ordering {
    fn components(version: &str) -> Vec<u64> {
        version
            .split('.')
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    }

    let mut left = components(left);
    let mut right = components(right);
    let length = left.len().max(right.len());
    left.resize(length, 0);
    right.resize(length, 0);
    left.cmp(&right)
}

/// 判断 `latest` 是否严格新于 `current`。
pub(super) fn is_newer_version(latest: &str, current: &str) -> bool {
    compare_versions(latest, current).is_gt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_version_compares_numerically_per_segment() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("0.1.10", "0.1.9"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(is_newer_version("0.2", "0.1.9"));
        // 缺失段补零、字符串前缀比较被避免（0.1.0 不小于 0.1.0-rc 视为相同段）。
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1", "0.1.0"));
        assert!(!is_newer_version("0.0.9", "0.1.0"));
        // 预发布后缀只取数字主体：v0.2.0-rc1 视作 0.2.0。
        assert!(is_newer_version("0.2.0-rc1", "0.1.9"));
        assert!(!is_newer_version("0.1.0-rc1", "0.1.0"));
    }

    #[test]
    fn collects_and_sorts_newer_formal_releases_only() {
        let releases = vec![
            GitHubRelease {
                tag_name: "v0.4.0-rc1".into(),
                name: Some("v0.4.0-rc1".into()),
                body: Some("prerelease".into()),
                published_at: Some("2026-12-09T01:00:00Z".into()),
                draft: false,
                prerelease: true,
            },
            GitHubRelease {
                tag_name: "v0.3.3".into(),
                name: Some("draft".into()),
                body: Some("draft".into()),
                published_at: None,
                draft: true,
                prerelease: false,
            },
            GitHubRelease {
                tag_name: "v0.3.1".into(),
                name: Some("v0.3.1".into()),
                body: Some("notes 0.3.1".into()),
                published_at: Some("2026-10-22T03:54:28Z".into()),
                draft: false,
                prerelease: false,
            },
            GitHubRelease {
                tag_name: "v0.3.2".into(),
                name: Some("v0.3.2".into()),
                body: Some("notes 0.3.2".into()),
                published_at: Some("2026-12-08T07:30:51Z".into()),
                draft: false,
                prerelease: false,
            },
            GitHubRelease {
                tag_name: "v0.3.0".into(),
                name: Some("v0.3.0".into()),
                body: Some("notes 0.3.0".into()),
                published_at: Some("2026-10-09T04:13:54Z".into()),
                draft: false,
                prerelease: false,
            },
        ];

        let result = build_update_check_result(releases, "0.3.0");
        assert_eq!(result.latest_version.as_deref(), Some("0.3.2"));
        let versions: Vec<&str> = result
            .newer_releases
            .iter()
            .map(|r| r.version.as_str())
            .collect();
        assert_eq!(versions, vec!["0.3.2", "0.3.1"]);
        assert_eq!(result.newer_releases[0].body, "notes 0.3.2");
        assert_eq!(result.newer_releases[1].body, "notes 0.3.1");
        assert_eq!(
            result.newer_releases[0].html_url,
            "https://github.com/prime-zt/pure-clash/releases/tag/v0.3.2"
        );
    }

    #[test]
    fn normalizes_plain_text_body_and_validates_release_urls() {
        assert_eq!(
            normalize_release_body("\r\n\r\n第一行   \r\n\r\n\r\n\r\n第二行\t\r\n\r\n"),
            "第一行\n\n第二行"
        );
        assert_eq!(normalize_release_body("   \r\n  "), "");
        assert_eq!(
            release_page_url("v0.3.2"),
            "https://github.com/prime-zt/pure-clash/releases/tag/v0.3.2"
        );
        assert_eq!(release_page_url("v0.3.2&calc"), RELEASES_URL);
        assert_eq!(format_release_date("2026-12-08"), "2026-12-08");
    }
}
