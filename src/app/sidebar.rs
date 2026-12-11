//! 侧边栏：品牌区、页面导航与底部内核状态卡片。

#[cfg(target_os = "linux")]
use gpui::Decorations;
use gpui::{
    AnyElement, Bounds, Context, PathBuilder, Pixels, Rgba, Styled, Window, canvas, div, point, px,
    relative, rgb,
};
use rust_i18n::t;

use super::about::{UpdateDownloadState, download_percent};
use super::*;
use crate::assets::{ICON_INFO, ICON_REFRESH_CW, ICON_TERMINAL};
use crate::theme::{FontWeightExt, Palette, SidebarPattern};

pub(super) fn render_sidebar(
    app: &PureClash,
    palette: Palette,
    window: &mut Window,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let decor = app.theme_decor();
    let sidebar = div()
        .w(px(220.0))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .bg(palette.surface)
        .border_r_1()
        .border_color(palette.border)
        .child(
            div().px_4().pt_5().pb_4().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .font_semibold()
                    .text_color(palette.muted)
                    .child("PURE CLASH")
                    .children(decor.brand_icon.map(|path| icon(path, palette.decor, 12.0)))
                    .children(app.update_available.then(|| {
                        div()
                            .id("sidebar-update-available")
                            .px_1()
                            .rounded_sm()
                            .bg(palette.badge_bg)
                            .text_color(palette.badge_text)
                            .text_size(px(10.0))
                            .cursor_pointer()
                            .hover(move |style| style.bg(palette.badge_hover))
                            .child(tr("about.new_badge"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.select_page(Page::About, cx)),
                            )
                    })),
            ),
        )
        .child(
            div().px_2().flex().flex_col().gap_1().children(
                Page::all()
                    .into_iter()
                    .map(|page| nav_item(page, app.page, palette, cx)),
            ),
        )
        .child(render_sidebar_spacer(decor.sidebar_pattern, palette))
        .children(sidebar_update_download(app, palette, cx))
        .child(sidebar_runtime(app, palette, cx))
        .child(
            div()
                .px_3()
                .pb_3()
                .pt_2()
                .border_t_1()
                .border_color(palette.border)
                .child(
                    div()
                        .id("sidebar-about")
                        .h(px(34.0))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(palette.muted)
                        .hover(|style| style.bg(palette.surface_alt).text_color(palette.text))
                        .child(icon(ICON_INFO, palette.muted, 14.0))
                        .child(tr("page.about"))
                        .on_click(cx.listener(|this, _, _, cx| this.select_page(Page::About, cx))),
                ),
        );

    #[cfg(target_os = "linux")]
    let sidebar = match window.window_decorations() {
        Decorations::Client { tiling } if !tiling.bottom && !tiling.left => {
            sidebar.rounded_bl(crate::platform::CLIENT_SIDE_DECORATION_SIZE)
        }
        _ => sidebar,
    };

    #[cfg(not(target_os = "linux"))]
    let _ = window;

    sidebar.into_any_element()
}

/// 侧边栏中段留白区：默认主题留空，节日主题在此绘制极淡的静态几何点缀（零动画开销）。
fn render_sidebar_spacer(pattern: SidebarPattern, palette: Palette) -> AnyElement {
    match pattern {
        SidebarPattern::None => div().flex_1().into_any_element(),
        SidebarPattern::Snowflakes | SidebarPattern::ChineseLattice => div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| match pattern {
                        SidebarPattern::Snowflakes => {
                            paint_sidebar_snowflakes(bounds, palette, window)
                        }
                        SidebarPattern::ChineseLattice => {
                            paint_sidebar_chinese_lattice(bounds, palette, window)
                        }
                        SidebarPattern::None => {}
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    }
}

/// 在侧边栏留白区绘制克制的静态中式宫灯、菱形窗格与金星点缀；留白过矮时自动跳过。
fn paint_sidebar_chinese_lattice(bounds: Bounds<Pixels>, palette: Palette, window: &mut Window) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width < 80.0 || height < 72.0 {
        return;
    }

    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);

    // 1. 右上悬垂极简宫灯（朱砂红低透明线条）。
    let lx = left + width * 0.72;
    let cord_top = top + (height * 0.08).min(12.0);
    let cap_top = cord_top + 14.0;
    let body_h = 24.0_f32.min(height * 0.24);
    let body_w = body_h * 0.62;
    let cap_bot = cap_top + body_h;

    let mut lantern = PathBuilder::stroke(px(1.2));
    // 挂绳与上下灯盖。
    lantern.move_to(point(px(lx), px(cord_top)));
    lantern.line_to(point(px(lx), px(cap_top)));
    lantern.move_to(point(px(lx - body_w * 0.48), px(cap_top)));
    lantern.line_to(point(px(lx + body_w * 0.48), px(cap_top)));
    lantern.move_to(point(px(lx - body_w * 0.42), px(cap_bot)));
    lantern.line_to(point(px(lx + body_w * 0.42), px(cap_bot)));

    // 宫灯八角弧形轮廓与中肋。
    let mid_y1 = cap_top + body_h * 0.28;
    let mid_y2 = cap_top + body_h * 0.72;
    for sign in [-1.0_f32, 1.0_f32] {
        lantern.move_to(point(px(lx + sign * body_w * 0.42), px(cap_top)));
        lantern.line_to(point(px(lx + sign * body_w), px(mid_y1)));
        lantern.line_to(point(px(lx + sign * body_w), px(mid_y2)));
        lantern.line_to(point(px(lx + sign * body_w * 0.42), px(cap_bot)));

        // 内灯骨线。
        lantern.move_to(point(px(lx + sign * body_w * 0.22), px(cap_top)));
        lantern.line_to(point(px(lx + sign * body_w * 0.46), px(mid_y1)));
        lantern.line_to(point(px(lx + sign * body_w * 0.46), px(mid_y2)));
        lantern.line_to(point(px(lx + sign * body_w * 0.22), px(cap_bot)));
    }
    lantern.move_to(point(px(lx), px(cap_top)));
    lantern.line_to(point(px(lx), px(cap_bot)));

    // 三缕灯穗。
    lantern.move_to(point(px(lx), px(cap_bot)));
    lantern.line_to(point(px(lx), px(cap_bot + 13.0)));
    for sign in [-1.0_f32, 1.0_f32] {
        lantern.move_to(point(px(lx + sign * 3.5), px(cap_bot)));
        lantern.line_to(point(px(lx + sign * 4.5), px(cap_bot + 8.5)));
    }
    if let Ok(path) = lantern.build() {
        window.paint_path(
            path,
            Rgba {
                a: 0.22,
                ..palette.accent
            },
        );
    }

    // 2. 中左双层中式菱形窗格（鎏金低透明线条）。
    let dx = left + width * 0.34;
    let dy = top + height * 0.58;
    let outer = 20.0_f32.min(height * 0.20);
    let inner = outer * 0.58;

    let mut lattice = PathBuilder::stroke(px(1.1));
    for r in [outer, inner] {
        lattice.move_to(point(px(dx), px(dy - r)));
        lattice.line_to(point(px(dx + r), px(dy)));
        lattice.line_to(point(px(dx), px(dy + r)));
        lattice.line_to(point(px(dx - r), px(dy)));
        lattice.line_to(point(px(dx), px(dy - r)));
    }
    // 窗格四角榫卯短线。
    let tick = outer * 0.26;
    lattice.move_to(point(px(dx - tick), px(dy)));
    lattice.line_to(point(px(dx + tick), px(dy)));
    lattice.move_to(point(px(dx), px(dy - tick)));
    lattice.line_to(point(px(dx), px(dy + tick)));

    if let Ok(path) = lattice.build() {
        window.paint_path(
            path,
            Rgba {
                a: 0.20,
                ..palette.decor
            },
        );
    }

    // 3. 稀疏四角金星芒点缀，平衡留白视觉节奏。
    const STARS: [(f32, f32, f32, f32); 3] = [
        (0.24, 0.22, 5.5, 0.20),
        (0.76, 0.74, 6.5, 0.18),
        (0.56, 0.84, 4.5, 0.16),
    ];
    for (xr, yr, r, alpha) in STARS {
        let sx = left + width * xr;
        let sy = top + height * yr;
        let mut star = PathBuilder::stroke(px(1.0));
        star.move_to(point(px(sx - r), px(sy)));
        star.line_to(point(px(sx + r), px(sy)));
        star.move_to(point(px(sx), px(sy - r)));
        star.line_to(point(px(sx), px(sy + r)));
        let diag = r * 0.45;
        star.move_to(point(px(sx - diag), px(sy - diag)));
        star.line_to(point(px(sx + diag), px(sy + diag)));
        star.move_to(point(px(sx + diag), px(sy - diag)));
        star.line_to(point(px(sx - diag), px(sy + diag)));
        if let Ok(path) = star.build() {
            window.paint_path(
                path,
                Rgba {
                    a: alpha,
                    ..palette.decor
                },
            );
        }
    }
}

/// 在侧边栏留白区绘制数枚克制的静态六角雪花星芒；留白过矮时自动跳过避免挤压。
fn paint_sidebar_snowflakes(bounds: Bounds<Pixels>, palette: Palette, window: &mut Window) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width < 80.0 || height < 64.0 {
        return;
    }

    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);

    // 归一化坐标 (x_ratio, y_ratio, radius_px, alpha, use_evergreen_tint)，错落分布于留白中段。
    const FLAKES: [(f32, f32, f32, f32, bool); 5] = [
        (0.24, 0.24, 13.0, 0.20, false),
        (0.74, 0.36, 9.0, 0.16, true),
        (0.46, 0.56, 16.0, 0.14, false),
        (0.20, 0.78, 8.0, 0.16, true),
        (0.78, 0.74, 11.0, 0.18, false),
    ];

    for (xr, yr, radius, alpha, use_evergreen) in FLAKES {
        let cx = left + width * xr;
        let cy = top + height * yr;
        let base_color = if use_evergreen {
            palette.success
        } else {
            palette.decor
        };
        let color = Rgba {
            a: alpha,
            ..base_color
        };

        let mut stroke = PathBuilder::stroke(px(1.1));
        for arm in 0..6 {
            let angle = (arm as f32) * std::f32::consts::FRAC_PI_3;
            let cos_a = angle.cos();
            let sin_a = angle.sin();
            stroke.move_to(point(px(cx), px(cy)));
            stroke.line_to(point(px(cx + cos_a * radius), px(cy + sin_a * radius)));

            // 较大雪花补充一对 45° 冰晶分叉，增强辨识度。
            if radius >= 10.0 {
                let branch_origin_x = cx + cos_a * radius * 0.62;
                let branch_origin_y = cy + sin_a * radius * 0.62;
                let branch_len = radius * 0.30;
                for delta in [-0.72_f32, 0.72_f32] {
                    let b_angle = angle + delta;
                    stroke.move_to(point(px(branch_origin_x), px(branch_origin_y)));
                    stroke.line_to(point(
                        px(branch_origin_x + b_angle.cos() * branch_len),
                        px(branch_origin_y + b_angle.sin() * branch_len),
                    ));
                }
            }
        }
        if let Ok(path) = stroke.build() {
            window.paint_path(path, color);
        }
    }
}

fn nav_item(
    page: Page,
    selected: Page,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = page == selected;
    div()
        .id(page.label())
        .h(px(38.0))
        .px_3()
        .rounded_md()
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .bg(if active {
            palette.accent_soft
        } else {
            palette.surface
        })
        .text_sm()
        .font_medium()
        .text_color(if active {
            palette.accent
        } else {
            palette.muted
        })
        .hover(|style| style.bg(palette.surface_alt).text_color(palette.text))
        .child(icon(
            page.icon(),
            if active {
                palette.accent
            } else {
                palette.muted
            },
            16.0,
        ))
        .child(page.label())
        .on_click(cx.listener(move |this, _, _, cx| this.select_page(page, cx)))
        .into_any_element()
}

fn sidebar_update_download(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> Option<AnyElement> {
    match &app.update_download {
        UpdateDownloadState::Idle => None,
        UpdateDownloadState::Downloading {
            version,
            downloaded,
            total,
        } => {
            let percent = download_percent(*downloaded, *total);
            let fraction = if *total > 0 {
                (*downloaded as f32 / *total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bytes_text = if *total > 0 {
                format!("{} / {}", format_bytes(*downloaded), format_bytes(*total))
            } else {
                format_bytes(*downloaded)
            };

            Some(
                div()
                    .id("sidebar-update-progress")
                    .mx_3()
                    .mb_2()
                    .p_3()
                    .rounded_md()
                    .bg(palette.surface_alt)
                    .border_1()
                    .border_color(palette.border)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.select_page(Page::About, cx)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon(ICON_REFRESH_CW, palette.accent, 13.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_medium()
                                            .text_color(palette.text)
                                            .child(
                                                t!(
                                                    "update.sidebar_downloading",
                                                    version = version.as_str()
                                                )
                                                .into_owned(),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(palette.accent)
                                    .child(format!("{percent}%")),
                            ),
                    )
                    .child(
                        div()
                            .mt_2()
                            .w_full()
                            .h(px(6.0))
                            .rounded_full()
                            .bg(palette.border)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fraction))
                                    .rounded_full()
                                    .bg(palette.accent),
                            ),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_size(px(11.0))
                            .text_color(palette.muted)
                            .child(bytes_text),
                    )
                    .into_any_element(),
            )
        }
        UpdateDownloadState::ReadyToInstall { version, .. } => Some(
            div()
                .id("sidebar-update-ready")
                .mx_3()
                .mb_2()
                .p_3()
                .rounded_md()
                .bg(palette.accent_soft)
                .border_1()
                .border_color(palette.accent)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.open_update_install_prompt(cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(ICON_REFRESH_CW, palette.accent, 13.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.accent)
                                .child(
                                    t!("update.sidebar_ready", version = version.as_str())
                                        .into_owned(),
                                ),
                        ),
                )
                .child(
                    div()
                        .mt_1()
                        .text_size(px(11.0))
                        .text_color(palette.text)
                        .child(tr("update.sidebar_click_install")),
                )
                .into_any_element(),
        ),
        UpdateDownloadState::Failed { version, .. } => Some(
            div()
                .id("sidebar-update-failed")
                .mx_3()
                .mb_2()
                .p_3()
                .rounded_md()
                .bg(palette.surface_alt)
                .border_1()
                .border_color(palette.border)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.select_page(Page::About, cx)))
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(rgb(0xd15b5b))
                        .child(
                            t!("update.sidebar_failed", version = version.as_str()).into_owned(),
                        ),
                )
                .child(
                    div()
                        .mt_1()
                        .text_size(px(11.0))
                        .text_color(palette.muted)
                        .child(tr("update.sidebar_click_retry")),
                )
                .into_any_element(),
        ),
    }
}

fn sidebar_runtime(app: &PureClash, palette: Palette, cx: &mut Context<PureClash>) -> AnyElement {
    div()
        .mx_3()
        .mb_3()
        .p_3()
        .rounded_md()
        .bg(palette.surface_alt)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(ICON_TERMINAL, palette.muted, 14.0))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(palette.text)
                                .child(tr("app.core")),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(match app.core_state {
                            CoreState::Running => palette.success,
                            CoreState::Starting => palette.accent,
                            CoreState::Stopped => palette.muted,
                        })
                        .child(match app.core_state {
                            CoreState::Running => tr("app.ready"),
                            CoreState::Starting => tr("app.core_starting"),
                            CoreState::Stopped => tr("app.stopped"),
                        }),
                ),
        )
        .child(
            div().mt_2().text_xs().text_color(palette.muted).child(
                t!(
                    "app.version_controller",
                    version = app.config.mihomo_version.clone()
                )
                .into_owned(),
            ),
        )
        .child(
            div()
                .id("toggle-core-sidebar")
                .mt_3()
                .h(px(30.0))
                .rounded_sm()
                .flex()
                .items_center()
                .justify_center()
                .map(|button| {
                    if app.core_operable() {
                        button.cursor_pointer()
                    } else {
                        button.opacity(0.6)
                    }
                })
                .bg(if app.mihomo_running() {
                    palette.surface
                } else {
                    palette.accent
                })
                .text_xs()
                .font_medium()
                .text_color(if app.mihomo_running() {
                    palette.text
                } else {
                    palette.surface
                })
                .child(if app.mihomo_running() {
                    tr("app.stop_core")
                } else {
                    tr("app.start_core")
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_core(cx))),
        )
        .when_some(app.mihomo_error.as_ref(), |card, error| {
            card.child(
                div()
                    .mt_2()
                    .text_xs()
                    .text_color(rgb(0xd15b5b))
                    .child(error.clone()),
            )
        })
        .into_any_element()
}
