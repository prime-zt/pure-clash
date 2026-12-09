//! 关于页：应用标识、版本、更新检查与新版本 release 说明、源码仓库及开源组件清单。

use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
use gpui::Decorations;
use gpui::{AnyElement, Context, SharedString, Styled, Window, div, px, rgb, rgba};
use jiff::{Timestamp, tz::TimeZone};
use rust_i18n::t;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::*;
use crate::assets::{
    ICON_APP, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_GIT_BRANCH, ICON_REFRESH_CW,
};
use crate::platform::UpdatePackageKind;
use crate::theme::{FontWeightExt, Palette};

/// 源码仓库地址；发布仓库变动时请同步更新 [`RELEASES_LIST_API_URL`]。
const SOURCE_CODE_URL: &str = "https://github.com/prime-zt/pure-clash";
const RELEASES_URL: &str = "https://github.com/prime-zt/pure-clash/releases/latest";
const RELEASE_TAG_URL_PREFIX: &str = "https://github.com/prime-zt/pure-clash/releases/tag/";
const RELEASE_DOWNLOAD_URL_PREFIX: &str =
    "https://github.com/prime-zt/pure-clash/releases/download/";
/// GitHub Releases 列表端点：一次拉取最多 100 条发布记录，筛选所有严格新于当前版本的正式版。
const RELEASES_LIST_API_URL: &str =
    "https://api.github.com/repos/prime-zt/pure-clash/releases?per_page=100";
/// Releases API 响应体积上限，避免异常响应占用过多内存。
const MAX_RELEASES_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;
/// 安装包大小上限（256 MB），防止异常响应耗尽磁盘。
const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;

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

/// GitHub Release 中匹配当前平台与打包格式的安装包资源（Windows NSIS/Portable、Linux AppImage/deb/rpm）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InstallerAsset {
    /// 匹配的平台包形态。
    pub(super) kind: UpdatePackageKind,
    /// 安装包文件名（如 `pure-clash-0.3.2-windows-x64-setup.exe` 或 `Pure_Clash-0.3.2-x86_64.AppImage`）。
    pub(super) name: String,
    /// 同仓库精确 tag 与文件名的 GitHub Release 下载链接。
    pub(super) download_url: String,
    /// 预期文件字节数。
    pub(super) size: u64,
    /// GitHub 提供的强制 SHA-256 摘要（缺失摘要的资源不允许应用内自动安装）。
    pub(super) sha256: String,
}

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
    /// 匹配当前平台的安装包元数据（未知环境或该版本缺失对应包时退回浏览器打开页面）。
    pub(super) installer_asset: Option<InstallerAsset>,
}

/// 应用内安装包下载与安装确认状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum UpdateDownloadState {
    #[default]
    Idle,
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    ReadyToInstall {
        version: String,
        installer_path: PathBuf,
        size: u64,
        sha256: String,
        requires_elevation: bool,
        prompt_open: bool,
        launching: bool,
        install_error: Option<String>,
    },
    Failed {
        version: String,
        error: String,
    },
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
struct GitHubReleaseAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    browser_download_url: String,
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
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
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
    let latest_release = app.update_releases.first();
    let download_url = latest_release
        .map(|release| release.html_url.clone())
        .unwrap_or_else(|| RELEASES_URL.to_owned());
    let can_in_app_download =
        latest_release.is_some_and(|release| release.installer_asset.is_some());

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
                    render_download_action_button(
                        app,
                        can_in_app_download,
                        download_url,
                        palette,
                        cx,
                    )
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
        .children(match &app.update_download {
            UpdateDownloadState::Failed { error, .. } => Some(
                div()
                    .max_w(px(520.0))
                    .whitespace_normal()
                    .text_xs()
                    .text_color(rgb(0xd15b5b))
                    .child(t!("update.download_failed", error = error.as_str()).into_owned()),
            ),
            _ => None,
        })
        .into_any_element()
}

fn render_download_action_button(
    app: &PureClash,
    can_in_app_download: bool,
    fallback_url: String,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    if !can_in_app_download {
        return div()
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
            .on_click(move |_, _, _| open_project_url(&fallback_url))
            .into_any_element();
    }

    match &app.update_download {
        UpdateDownloadState::Downloading {
            downloaded, total, ..
        } => {
            let percent = download_percent(*downloaded, *total);
            div()
                .id("about-downloading-update")
                .h(px(30.0))
                .px_3()
                .rounded_sm()
                .flex_none()
                .flex()
                .items_center()
                .border_1()
                .border_color(palette.border)
                .bg(palette.surface_alt)
                .opacity(0.8)
                .text_xs()
                .font_medium()
                .text_color(palette.muted)
                .child(t!("about.downloading_progress", percent = percent).into_owned())
                .into_any_element()
        }
        UpdateDownloadState::ReadyToInstall { .. } => div()
            .id("about-install-update")
            .h(px(30.0))
            .px_3()
            .rounded_sm()
            .flex_none()
            .flex()
            .items_center()
            .bg(palette.success)
            .text_xs()
            .font_medium()
            .text_color(palette.surface)
            .cursor_pointer()
            .child(tr("about.install_now"))
            .on_click(cx.listener(|this, _, _, cx| this.open_update_install_prompt(cx)))
            .into_any_element(),
        UpdateDownloadState::Idle | UpdateDownloadState::Failed { .. } => div()
            .id("about-download-update")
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
            .child(tr("about.download_update"))
            .on_click(cx.listener(|this, _, _, cx| this.start_update_download(cx)))
            .into_any_element(),
    }
}

/// 渲染安装包下载完成后的全局确认弹窗，挂在主窗口最顶层覆盖任意页面。
pub(super) fn render_update_install_modal(
    app: &PureClash,
    palette: Palette,
    window: &mut Window,
    cx: &mut Context<PureClash>,
) -> Option<AnyElement> {
    let UpdateDownloadState::ReadyToInstall {
        version,
        requires_elevation,
        prompt_open: true,
        launching,
        install_error,
        ..
    } = &app.update_download
    else {
        return None;
    };
    let launching = *launching;
    let modal_body = if *requires_elevation {
        t!("update.modal_body_elevated", version = version.as_str()).into_owned()
    } else {
        t!("update.modal_body", version = version.as_str()).into_owned()
    };

    let backdrop = div()
        .id("update-install-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000055))
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        // 阻塞所有鼠标悬浮、滚动和点击穿透到底层页面，等待用户明确选择“稍后安装”或“立即安装”。
        .occlude()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w(px(420.0))
                .max_w_full()
                .p_5()
                .rounded_lg()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(ICON_REFRESH_CW, palette.accent, 16.0))
                        .child(
                            div()
                                .text_base()
                                .font_semibold()
                                .text_color(palette.text)
                                .child(tr("update.modal_title")),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(px(20.0))
                        .text_color(palette.muted)
                        .child(modal_body),
                )
                .children(install_error.as_ref().map(|error| {
                    div()
                        .w_full()
                        .min_w_0()
                        .p_2()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(rgb(0xd15b5b))
                        .whitespace_normal()
                        .text_xs()
                        .text_color(rgb(0xd15b5b))
                        .child(t!("update.install_failed", error = error.as_str()).into_owned())
                }))
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            div()
                                .id("update-modal-later")
                                .h(px(32.0))
                                .px_3()
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .border_1()
                                .border_color(palette.border)
                                .bg(palette.surface_alt)
                                .text_xs()
                                .font_medium()
                                .text_color(palette.text)
                                .map(|btn| {
                                    if launching {
                                        btn.opacity(0.6)
                                    } else {
                                        btn.cursor_pointer()
                                            .hover(|style| style.bg(palette.background))
                                    }
                                })
                                .child(tr("update.modal_later"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_update_install_prompt(cx)
                                })),
                        )
                        .child(
                            div()
                                .id("update-modal-install")
                                .h(px(32.0))
                                .px_4()
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .bg(palette.accent)
                                .text_xs()
                                .font_medium()
                                .text_color(palette.surface)
                                .map(|btn| {
                                    if launching {
                                        btn.opacity(0.6)
                                    } else {
                                        btn.cursor_pointer()
                                    }
                                })
                                .child(tr("update.modal_install"))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.confirm_install_update(cx)),
                                ),
                        ),
                ),
        );

    // Linux Wayland CSD 下圆角由内容层自行裁剪，底部遮罩同步对齐圆角避免黑角伸入阴影区。
    #[cfg(target_os = "linux")]
    let backdrop = match window.window_decorations() {
        Decorations::Client { tiling } => {
            let mut el = backdrop;
            if !tiling.bottom && !tiling.left {
                el = el.rounded_bl(crate::platform::CLIENT_SIDE_DECORATION_SIZE);
            }
            if !tiling.bottom && !tiling.right {
                el = el.rounded_br(crate::platform::CLIENT_SIDE_DECORATION_SIZE);
            }
            el
        }
        _ => backdrop,
    };
    #[cfg(not(target_os = "linux"))]
    let _ = window;

    Some(backdrop.into_any_element())
}

pub(super) fn download_percent(downloaded: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    ((downloaded.min(total) as u128 * 100) / total as u128).min(100) as u8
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
        .max_w_full()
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
        crate::platform::update_package_kind(),
    ))
}

fn fetch_releases_json(
    url: &str,
    proxy: Option<&str>,
) -> anyhow::Result<Option<Vec<GitHubRelease>>> {
    use anyhow::{Context, anyhow};

    let mut builder = ureq::AgentBuilder::new()
        .https_only(true)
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
    package_kind: Option<UpdatePackageKind>,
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
        let installer_asset =
            package_kind.and_then(|kind| select_installer_asset(&release.assets, &tag, kind));
        formal_releases.push(ReleaseInfo {
            tag,
            version,
            name,
            published_date,
            body,
            html_url,
            installer_asset,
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

fn is_safe_asset_name(name: &str, kind: UpdatePackageKind) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.ends_with(kind.asset_suffix())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn parse_sha256_digest(digest: Option<&str>) -> Option<String> {
    let hex = digest?.trim().strip_prefix("sha256:")?;
    if hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

fn select_installer_asset(
    assets: &[GitHubReleaseAsset],
    tag: &str,
    kind: UpdatePackageKind,
) -> Option<InstallerAsset> {
    if !is_safe_release_tag(tag) {
        return None;
    }
    assets.iter().find_map(|asset| {
        if !is_safe_asset_name(&asset.name, kind)
            || asset.size == 0
            || asset.size > MAX_INSTALLER_BYTES
        {
            return None;
        }
        let expected_url = format!("{RELEASE_DOWNLOAD_URL_PREFIX}{tag}/{}", asset.name);
        if asset.browser_download_url != expected_url {
            return None;
        }
        // 自动安装前必须有 GitHub 提供的完整 SHA-256 摘要，缺失时退回浏览器手动下载。
        let sha256 = parse_sha256_digest(asset.digest.as_deref())?;
        Some(InstallerAsset {
            kind,
            name: asset.name.clone(),
            download_url: asset.browser_download_url.clone(),
            size: asset.size,
            sha256,
        })
    })
}

/// 清理更新缓存目录中的异常残留 `.part-*` 文件以及除 `keep_name` 以外的过期旧版本包。
fn cleanup_updates_dir(updates_dir: &Path, keep_name: Option<&str>) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if keep_name.is_some_and(|keep| name == keep) {
            continue;
        }
        let _ = fs::remove_file(path);
    }
}

/// 流式下载安装包到 `updates_dir` 并强制校验大小与 SHA-256；若本地已存在完整副本则直接复用。
pub(super) fn download_installer_asset(
    asset: &InstallerAsset,
    updates_dir: &Path,
    proxy: Option<&str>,
    on_progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    use anyhow::{Context, anyhow, bail};

    if !is_safe_asset_name(&asset.name, asset.kind)
        || asset.size == 0
        || asset.size > MAX_INSTALLER_BYTES
        || !asset.download_url.starts_with(RELEASE_DOWNLOAD_URL_PREFIX)
        || asset.download_url.contains("..")
        || asset.sha256.len() != 64
        || !asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        bail!("安装包元数据无效，已拒绝下载");
    }

    fs::create_dir_all(updates_dir)
        .with_context(|| format!("无法创建更新缓存目录：{}", updates_dir.display()))?;
    cleanup_updates_dir(updates_dir, Some(&asset.name));

    let target = updates_dir.join(&asset.name);
    if verify_installer_file(&target, asset.size, &asset.sha256).is_ok() {
        on_progress(asset.size, asset.size);
        return Ok(target);
    }

    match proxy {
        Some(proxy_url) => {
            match download_installer_once(asset, updates_dir, &target, Some(proxy_url), on_progress)
            {
                Ok(path) => Ok(path),
                Err(proxy_error) => {
                    on_progress(0, asset.size);
                    download_installer_once(asset, updates_dir, &target, None, on_progress).map_err(
                        |direct_error| {
                            anyhow!("代理下载失败：{proxy_error:#}；直连重试失败：{direct_error:#}")
                        },
                    )
                }
            }
        }
        None => download_installer_once(asset, updates_dir, &target, None, on_progress),
    }
}

fn download_installer_once(
    asset: &InstallerAsset,
    updates_dir: &Path,
    target: &Path,
    proxy: Option<&str>,
    on_progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    use anyhow::{Context, anyhow, bail};

    let mut builder = ureq::AgentBuilder::new()
        .https_only(true)
        .try_proxy_from_env(false)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30));
    if let Some(proxy_url) = proxy {
        builder = builder.proxy(ureq::Proxy::new(proxy_url).context("更新下载代理地址无效")?);
    }
    let response = builder
        .build()
        .get(&asset.download_url)
        .set("User-Agent", "pure-clash/update-download")
        .call()
        .map_err(|error| anyhow!("{error}"))
        .context("无法连接安装包下载源")?;

    if let Some(content_len) = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        && content_len != asset.size
    {
        bail!(
            "下载源返回大小（{content_len} 字节）与发布元数据（{} 字节）不符",
            asset.size
        );
    }
    let part = updates_dir.join(format!(".{}.part-{}", asset.name, Uuid::new_v4().simple()));

    let result: anyhow::Result<()> = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            // 安装包为公开分发制品，Unix 上给 0644 便于 Linux apt-get / _apt 读取，同时仍不可被同组/他用户改写。
            options.mode(0o644);
        }
        let mut output = options
            .open(&part)
            .with_context(|| format!("无法创建临时安装包：{}", part.display()))?;
        let mut reader = response.into_reader();
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut written = 0u64;
        let mut last_emit = Instant::now();
        on_progress(0, asset.size);

        loop {
            let read = reader.read(&mut buffer).context("下载安装包中途中断")?;
            if read == 0 {
                break;
            }
            written = written.saturating_add(read as u64);
            if written > MAX_INSTALLER_BYTES || written > asset.size {
                bail!("安装包大小超出预期，已中止下载");
            }
            output
                .write_all(&buffer[..read])
                .context("写入临时安装包失败")?;
            hasher.update(&buffer[..read]);
            if last_emit.elapsed() >= Duration::from_millis(80) {
                on_progress(written, asset.size);
                last_emit = Instant::now();
            }
        }
        if written != asset.size {
            bail!(
                "安装包下载不完整（收到 {written} 字节，预期 {} 字节）",
                asset.size
            );
        }
        let actual = format!("{:x}", hasher.finalize());
        if !actual.eq_ignore_ascii_case(&asset.sha256) {
            bail!("安装包 SHA-256 校验失败");
        }
        output.flush()?;
        output.sync_all()?;
        drop(output);
        crate::platform::file::replace_file(&part, target)?;
        on_progress(written, asset.size);
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result.map(|()| target.to_path_buf())
}

/// 校验本地缓存安装包是否存在、大小一致且 SHA-256 精确匹配（下载复用与点击安装前共用）。
pub(super) fn verify_installer_file(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> anyhow::Result<()> {
    use anyhow::bail;

    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() != expected_size {
        bail!("安装包大小不匹配或已被清理");
    }
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        bail!("安装包 SHA-256 校验失败");
    }
    Ok(())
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
                assets: Vec::new(),
            },
            GitHubRelease {
                tag_name: "v0.3.3".into(),
                name: Some("draft".into()),
                body: Some("draft".into()),
                published_at: None,
                draft: true,
                prerelease: false,
                assets: Vec::new(),
            },
            GitHubRelease {
                tag_name: "v0.3.1".into(),
                name: Some("v0.3.1".into()),
                body: Some("notes 0.3.1".into()),
                published_at: Some("2026-10-22T03:54:28Z".into()),
                draft: false,
                prerelease: false,
                assets: Vec::new(),
            },
            GitHubRelease {
                tag_name: "v0.3.2".into(),
                name: Some("v0.3.2".into()),
                body: Some("notes 0.3.2".into()),
                published_at: Some("2026-12-08T07:30:51Z".into()),
                draft: false,
                prerelease: false,
                assets: vec![
                    GitHubReleaseAsset {
                        name: "pure-clash-0.3.2-windows-x64-portable.zip".into(),
                        size: 39_000_000,
                        digest: None,
                        browser_download_url: "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/pure-clash-0.3.2-windows-x64-portable.zip".into(),
                    },
                    GitHubReleaseAsset {
                        name: "pure-clash-0.3.2-windows-x64-setup.exe".into(),
                        size: 25_585_299,
                        digest: Some(
                            "sha256:1a88204d435b6e51391a9f0b4de82ceb1cb30e668d9e0f5200e3bda49b3a9f8c"
                                .into(),
                        ),
                        browser_download_url: "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/pure-clash-0.3.2-windows-x64-setup.exe".into(),
                    },
                ],
            },
            GitHubRelease {
                tag_name: "v0.3.0".into(),
                name: Some("v0.3.0".into()),
                body: Some("notes 0.3.0".into()),
                published_at: Some("2026-10-09T04:13:54Z".into()),
                draft: false,
                prerelease: false,
                assets: Vec::new(),
            },
        ];

        let result =
            build_update_check_result(releases, "0.3.0", Some(UpdatePackageKind::WindowsNsis));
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
        let asset = result.newer_releases[0]
            .installer_asset
            .as_ref()
            .expect("应匹配 Windows NSIS 安装包");
        assert_eq!(asset.name, "pure-clash-0.3.2-windows-x64-setup.exe");
        assert_eq!(asset.size, 25_585_299);
        assert_eq!(
            asset.sha256,
            "1a88204d435b6e51391a9f0b4de82ceb1cb30e668d9e0f5200e3bda49b3a9f8c"
        );

        let portable_assets = vec![GitHubReleaseAsset {
            name: "pure-clash-0.3.2-windows-x64-portable.zip".into(),
            size: 39_735_076,
            digest: Some(
                "sha256:2b88204d435b6e51391a9f0b4de82ceb1cb30e668d9e0f5200e3bda49b3a9f8d".into(),
            ),
            browser_download_url:
                "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/pure-clash-0.3.2-windows-x64-portable.zip"
                    .into(),
        }];
        let portable = select_installer_asset(
            &portable_assets,
            "v0.3.2",
            UpdatePackageKind::WindowsPortable,
        )
        .expect("应匹配 Windows 便携 ZIP");
        assert_eq!(portable.name, "pure-clash-0.3.2-windows-x64-portable.zip");
        assert!(!UpdatePackageKind::WindowsPortable.requires_elevation());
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

    #[test]
    fn rejects_untrusted_installer_assets_and_verifies_cached_files() {
        let valid_digest =
            "sha256:1a88204d435b6e51391a9f0b4de82ceb1cb30e668d9e0f5200e3bda49b3a9f8c";
        let untrusted = vec![
            GitHubReleaseAsset {
                name: "../evil-windows-x64-setup.exe".into(),
                size: 100,
                digest: Some(valid_digest.into()),
                browser_download_url:
                    "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/x.exe".into(),
            },
            GitHubReleaseAsset {
                name: "pure-clash-0.3.2-windows-x64-setup.exe".into(),
                size: 100,
                digest: Some(valid_digest.into()),
                browser_download_url: "https://evil.example.com/setup.exe".into(),
            },
            // URL 与当前 release tag 不一致时拒绝。
            GitHubReleaseAsset {
                name: "pure-clash-0.3.2-windows-x64-setup.exe".into(),
                size: 100,
                digest: Some(valid_digest.into()),
                browser_download_url:
                    "https://github.com/prime-zt/pure-clash/releases/download/v0.3.1/pure-clash-0.3.2-windows-x64-setup.exe"
                        .into(),
            },
            // 缺少官方 SHA-256 摘要时拒绝应用内自动安装，退回浏览器手动下载。
            GitHubReleaseAsset {
                name: "pure-clash-0.3.2-windows-x64-setup.exe".into(),
                size: 100,
                digest: None,
                browser_download_url:
                    "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/pure-clash-0.3.2-windows-x64-setup.exe"
                        .into(),
            },
        ];
        assert!(
            select_installer_asset(&untrusted, "v0.3.2", UpdatePackageKind::WindowsNsis).is_none()
        );

        // 验证 Linux AppImage / deb / rpm 三种正式产物后缀匹配与提权标记。
        let linux_assets = vec![
            GitHubReleaseAsset {
                name: "Pure_Clash-0.3.2-x86_64.AppImage".into(),
                size: 42_605_048,
                digest: Some(valid_digest.into()),
                browser_download_url:
                    "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/Pure_Clash-0.3.2-x86_64.AppImage"
                        .into(),
            },
            GitHubReleaseAsset {
                name: "pure-clash_0.3.2-1_amd64.deb".into(),
                size: 30_864_116,
                digest: Some(valid_digest.into()),
                browser_download_url:
                    "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/pure-clash_0.3.2-1_amd64.deb"
                        .into(),
            },
            GitHubReleaseAsset {
                name: "pure-clash-0.3.2-1.x86_64.rpm".into(),
                size: 35_030_534,
                digest: Some(valid_digest.into()),
                browser_download_url:
                    "https://github.com/prime-zt/pure-clash/releases/download/v0.3.2/pure-clash-0.3.2-1.x86_64.rpm"
                        .into(),
            },
        ];
        assert_eq!(
            select_installer_asset(&linux_assets, "v0.3.2", UpdatePackageKind::LinuxAppImage)
                .unwrap()
                .name,
            "Pure_Clash-0.3.2-x86_64.AppImage"
        );
        assert_eq!(
            select_installer_asset(&linux_assets, "v0.3.2", UpdatePackageKind::LinuxDeb)
                .unwrap()
                .name,
            "pure-clash_0.3.2-1_amd64.deb"
        );
        assert_eq!(
            select_installer_asset(&linux_assets, "v0.3.2", UpdatePackageKind::LinuxRpm)
                .unwrap()
                .name,
            "pure-clash-0.3.2-1.x86_64.rpm"
        );
        assert!(!UpdatePackageKind::WindowsNsis.requires_elevation());
        assert!(!UpdatePackageKind::LinuxAppImage.requires_elevation());
        assert!(UpdatePackageKind::LinuxDeb.requires_elevation());
        assert!(UpdatePackageKind::LinuxRpm.requires_elevation());
        assert_eq!(download_percent(0, 0), 0);
        assert_eq!(download_percent(50, 200), 25);
        assert_eq!(download_percent(250, 200), 100);

        let root = std::env::temp_dir().join(format!(
            "pure-clash-update-verify-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("pure-clash-0.3.2-windows-x64-setup.exe");
        let stale = root.join("pure-clash-0.3.1-windows-x64-setup.exe");
        let orphan_part = root.join(".pure-clash-0.3.2-windows-x64-setup.exe.part-deadbeef");
        let payload = b"nsis-installer-stub-bytes";
        fs::write(&file, payload).unwrap();
        fs::write(&stale, b"old").unwrap();
        fs::write(&orphan_part, b"part").unwrap();
        let digest = format!("{:x}", Sha256::digest(payload));
        assert!(verify_installer_file(&file, payload.len() as u64, &digest).is_ok());
        assert!(verify_installer_file(&file, payload.len() as u64 + 1, &digest).is_err());
        assert!(verify_installer_file(&file, payload.len() as u64, &"0".repeat(64)).is_err());

        cleanup_updates_dir(&root, Some("pure-clash-0.3.2-windows-x64-setup.exe"));
        assert!(file.is_file());
        assert!(!stale.exists());
        assert!(!orphan_part.exists());

        fs::remove_dir_all(root).unwrap();
    }
}
