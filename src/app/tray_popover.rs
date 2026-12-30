//! Windows 托盘鼠标悬浮卡片：展示实时网速、60 秒速率趋势图、会话累计流量、
//! 当前出站与连接数，并提供模式快捷切换与主窗口/设置入口。

use gpui::{
    AnyElement, Bounds, Context, Entity, PathBuilder, Pixels, Render, Rgba, SharedString, Styled,
    Subscription, WeakEntity, Window, canvas, div, point, prelude::*, px,
};
use rust_i18n::t;

use super::{
    AppShell, CoreState, Page, ProxyMode, PureClash, SwitchState, TRAFFIC_HISTORY_CAPACITY,
    TrafficSample, format_bytes, format_speed, icon, overview::current_outbound, tr,
};
use crate::assets::{ICON_APP, ICON_GIT_BRANCH, ICON_SETTINGS};
use crate::theme::{FontWeightExt, Palette, ThemeDecor};

/// 弹窗直接使用 Windows 原生 DWM 圆角与阴影，不再保留透明外边距，避免双层边框。
pub(super) const POPOVER_SHADOW_PADDING: f32 = 0.0;
/// 悬浮卡片宽度（逻辑像素）。
pub(super) const POPOVER_WIDTH: f32 = 328.0;
/// 悬浮卡片高度（逻辑像素）；留足余量确保底部操作栏在各 DPI 缩放下完整展示。
pub(super) const POPOVER_HEIGHT: f32 = 388.0;

/// 趋势图纵轴最小刻度（1 KB/s），避免后台极小波动被放大拉满整张图表。
const CHART_MIN_CEILING: u64 = 1024;

pub(super) struct TrayPopover {
    runtime: Entity<PureClash>,
    shell: WeakEntity<AppShell>,
    /// 观察常驻业务实体，每秒网速刷新、模式/主题/语言变化时自动重绘卡片。
    _runtime_observer: Subscription,
}

impl TrayPopover {
    pub(super) fn new(
        runtime: Entity<PureClash>,
        shell: WeakEntity<AppShell>,
        cx: &mut Context<Self>,
    ) -> Self {
        let runtime_observer = cx.observe(&runtime, |_, _, cx| cx.notify());
        Self {
            runtime,
            shell,
            _runtime_observer: runtime_observer,
        }
    }

    fn switch_mode(&mut self, mode: ProxyMode, cx: &mut Context<Self>) {
        self.runtime.update(cx, |app, cx| app.set_mode(mode, cx));
    }

    fn open_main_window(&mut self, cx: &mut Context<Self>) {
        let _ = self
            .shell
            .update(cx, |shell, cx| shell.open_or_focus_main_window(cx));
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let _ = self.shell.update(cx, |shell, cx| {
            shell.open_page_in_main_window(Page::Settings, cx)
        });
    }
}

impl Render for TrayPopover {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.runtime.read(cx);
        let palette = app.palette();
        let decor = app.theme_decor();
        let running = app.mihomo_running();
        let core_state = app.core_state;
        let system_proxy = app.system_proxy;
        let tun_state = app.tun_switch_state();
        let down_speed = app.traffic_down_speed;
        let up_speed = app.traffic_up_speed;
        let download_total = app.download_total;
        let upload_total = app.upload_total;
        let connection_count = app.connections.len();
        let mode = app.mode;
        let mode_operable = running && !app.mode_switching && !app.profile_actions_locked();
        let (outbound_group, outbound_node) = current_outbound(app);
        let samples: Vec<TrafficSample> = app.traffic_history.iter().copied().collect();

        let outbound_text = if outbound_group == outbound_node {
            outbound_node
        } else {
            SharedString::from(format!("{outbound_group} · {outbound_node}"))
        };

        crate::platform::apply_ui_font(
            div()
                .id("tray-popover-root")
                .size_full()
                .p_4()
                .bg(palette.surface)
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap_3()
                .child(render_header(
                    core_state,
                    system_proxy,
                    tun_state,
                    decor,
                    palette,
                ))
                .child(render_traffic_panel(
                    down_speed,
                    up_speed,
                    download_total,
                    upload_total,
                    samples,
                    palette,
                ))
                .child(render_outbound_strip(
                    outbound_text,
                    connection_count,
                    running,
                    palette,
                ))
                .child(render_mode_switcher(mode, mode_operable, palette, cx))
                .child(render_footer(palette, cx)),
        )
    }
}

fn render_header(
    core_state: CoreState,
    system_proxy: bool,
    tun_state: SwitchState,
    decor: ThemeDecor,
    palette: Palette,
) -> AnyElement {
    let (status_dot, status_text) = match core_state {
        CoreState::Running => (palette.success, tr("tray.running")),
        CoreState::Starting => (palette.accent, tr("status.starting")),
        CoreState::Stopped => (palette.muted, tr("tray.stopped")),
    };

    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(gpui::img(ICON_APP).size(px(20.0)).flex_none())
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text)
                        .child("Pure Clash"),
                )
                .children(decor.brand_icon.map(|path| icon(path, palette.decor, 13.0))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .children(system_proxy.then(|| {
                    status_tag(
                        tr("tray.popover_proxy_tag"),
                        palette.accent_soft,
                        palette.accent,
                    )
                }))
                .children((tun_state != SwitchState::Off).then(|| {
                    let label = if tun_state == SwitchState::Starting {
                        SharedString::from(format!("{}…", tr("status.tun")))
                    } else {
                        tr("status.tun")
                    };
                    status_tag(label, palette.success_soft, palette.success)
                }))
                .child(
                    div()
                        .h(px(22.0))
                        .px_2()
                        .rounded_full()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(6.0)).rounded_full().bg(status_dot))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_medium()
                                .text_color(palette.muted)
                                .child(status_text),
                        ),
                ),
        )
        .into_any_element()
}

fn status_tag(label: SharedString, bg: Rgba, fg: Rgba) -> AnyElement {
    div()
        .h(px(22.0))
        .px_2()
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .text_size(px(11.0))
        .font_medium()
        .text_color(fg)
        .child(label)
        .into_any_element()
}

fn render_traffic_panel(
    down_speed: u64,
    up_speed: u64,
    download_total: u64,
    upload_total: u64,
    samples: Vec<TrafficSample>,
    palette: Palette,
) -> AnyElement {
    let peak = samples
        .iter()
        .map(|sample| sample.down.max(sample.up))
        .max()
        .unwrap_or(0);
    let peak_label = if peak > 0 {
        SharedString::from(t!("tray.popover_peak", speed = format_speed(peak)).into_owned())
    } else {
        SharedString::from("0 B/s")
    };

    div()
        .flex_1()
        .min_h(px(150.0))
        .p_3()
        .rounded(px(10.0))
        .bg(palette.surface_alt)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .flex()
                .items_start()
                .gap_3()
                .child(speed_metric(
                    tr("connections.download"),
                    format_speed(down_speed),
                    t!("tray.popover_total", bytes = format_bytes(download_total)).into_owned(),
                    palette.success,
                    palette,
                ))
                .child(div().w(px(1.0)).h(px(48.0)).bg(palette.border))
                .child(speed_metric(
                    tr("connections.upload"),
                    format_speed(up_speed),
                    t!("tray.popover_total", bytes = format_bytes(upload_total)).into_owned(),
                    palette.accent,
                    palette,
                )),
        )
        .child(
            div()
                .mt_2p5()
                .pt_2()
                .flex_1()
                .min_h(px(64.0))
                .border_t_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.muted)
                                .child(tr("tray.popover_trend")),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.muted)
                                .child(peak_label),
                        ),
                )
                .child(
                    div()
                        .mt_1()
                        .w_full()
                        .flex_1()
                        .min_h(px(44.0))
                        .child(render_speed_chart(samples, palette)),
                ),
        )
        .into_any_element()
}

fn speed_metric(
    label: SharedString,
    speed: String,
    total: String,
    dot_color: Rgba,
    palette: Palette,
) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                .child(div().text_xs().text_color(palette.muted).child(label)),
        )
        .child(
            div()
                .mt_1()
                .text_base()
                .font_semibold()
                .text_color(palette.text)
                .whitespace_nowrap()
                .child(SharedString::from(speed)),
        )
        .child(
            div()
                .mt_0p5()
                .text_size(px(11.0))
                .text_color(palette.muted)
                .whitespace_nowrap()
                .child(SharedString::from(total)),
        )
        .into_any_element()
}

/// 纯 GPUI 矢量绘制最近 60 秒实时速率趋势图：下载带半透明面积填充，上传叠加细折线。
fn render_speed_chart(samples: Vec<TrafficSample>, palette: Palette) -> AnyElement {
    canvas(
        |_bounds, _window, _cx| {},
        move |bounds, _, window, _cx| paint_speed_chart(bounds, &samples, palette, window),
    )
    .size_full()
    .into_any_element()
}

fn paint_speed_chart(
    bounds: Bounds<Pixels>,
    samples: &[TrafficSample],
    palette: Palette,
    window: &mut Window,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 2.0 || height <= 2.0 {
        return;
    }

    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);
    let bottom = top + height - 2.0;
    let plot_top = top + 4.0;
    let plot_height = (bottom - plot_top).max(1.0);

    // 淡色中线与底线参考网格，增强零速率和波动时的层次感。
    let grid_color = Rgba {
        a: 0.55,
        ..palette.border
    };
    for ratio in [0.5_f32, 1.0_f32] {
        let y = plot_top + plot_height * ratio;
        let mut grid = PathBuilder::stroke(px(1.0));
        grid.move_to(point(px(left), px(y)));
        grid.line_to(point(px(left + width), px(y)));
        if let Ok(path) = grid.build() {
            window.paint_path(path, grid_color);
        }
    }

    let ceiling = chart_ceiling(samples);
    let slots = TRAFFIC_HISTORY_CAPACITY.max(2);
    let step_x = width / (slots - 1) as f32;
    let start_slot = slots.saturating_sub(samples.len());

    // 至少两个点才画趋势线；不足两秒时用 0 补齐左端起点，避免图表空白闪烁。
    let series_points = |extract: fn(&TrafficSample) -> u64| -> Vec<(f32, f32)> {
        if samples.is_empty() {
            return vec![(left, bottom), (left + width, bottom)];
        }
        let mut pts = Vec::with_capacity(samples.len() + 1);
        if start_slot > 0 {
            let lead_x = left + (start_slot - 1) as f32 * step_x;
            pts.push((lead_x, bottom));
        }
        for (index, sample) in samples.iter().enumerate() {
            let slot = start_slot + index;
            let x = left + slot as f32 * step_x;
            let ratio = (extract(sample) as f32 / ceiling as f32).clamp(0.0, 1.0);
            let y = bottom - ratio * plot_height;
            pts.push((x, y));
        }
        if pts.len() == 1 {
            pts.insert(0, (left, bottom));
        }
        pts
    };

    let down_pts = series_points(|sample| sample.down);
    let up_pts = series_points(|sample| sample.up);

    // 下载半透明面积填充。
    if down_pts.len() >= 2 {
        let mut area = PathBuilder::fill();
        area.move_to(point(px(down_pts[0].0), px(bottom)));
        for &(x, y) in &down_pts {
            area.line_to(point(px(x), px(y)));
        }
        area.line_to(point(px(down_pts[down_pts.len() - 1].0), px(bottom)));
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(
                path,
                Rgba {
                    a: 0.16,
                    ..palette.success
                },
            );
        }

        let mut stroke = PathBuilder::stroke(px(1.8));
        stroke.move_to(point(px(down_pts[0].0), px(down_pts[0].1)));
        for &(x, y) in &down_pts[1..] {
            stroke.line_to(point(px(x), px(y)));
        }
        if let Ok(path) = stroke.build() {
            window.paint_path(path, palette.success);
        }
    }

    // 上传速率折线。
    if up_pts.len() >= 2 {
        let mut stroke = PathBuilder::stroke(px(1.4));
        stroke.move_to(point(px(up_pts[0].0), px(up_pts[0].1)));
        for &(x, y) in &up_pts[1..] {
            stroke.line_to(point(px(x), px(y)));
        }
        if let Ok(path) = stroke.build() {
            window.paint_path(
                path,
                Rgba {
                    a: 0.85,
                    ..palette.accent
                },
            );
        }
    }
}

/// 根据最近样本峰值计算纵轴上界，保留约 15% 顶部留白，避免峰值紧贴顶边。
fn chart_ceiling(samples: &[TrafficSample]) -> u64 {
    let peak = samples
        .iter()
        .map(|sample| sample.down.max(sample.up))
        .max()
        .unwrap_or(0);
    let padded = peak.saturating_add(peak / 6);
    padded.max(CHART_MIN_CEILING)
}

fn render_outbound_strip(
    outbound_text: SharedString,
    connection_count: usize,
    running: bool,
    palette: Palette,
) -> AnyElement {
    let conn_label = if running {
        SharedString::from(t!("tray.popover_connections", count = connection_count).into_owned())
    } else {
        tr("overview.core_not_running")
    };

    div()
        .flex_none()
        .px_1()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap_1p5()
                .child(icon(ICON_GIT_BRANCH, palette.accent, 13.0))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.text)
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(outbound_text),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .text_color(palette.muted)
                .child(conn_label),
        )
        .into_any_element()
}

fn render_mode_switcher(
    current: ProxyMode,
    operable: bool,
    palette: Palette,
    cx: &mut Context<TrayPopover>,
) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .p_1()
        .rounded_md()
        .bg(palette.surface_alt)
        .border_1()
        .border_color(palette.border)
        .opacity(if operable { 1.0 } else { 0.55 })
        .children(
            [ProxyMode::Rule, ProxyMode::Global, ProxyMode::Direct]
                .into_iter()
                .map(|mode| {
                    let active = mode == current;
                    let id = match mode {
                        ProxyMode::Rule => "tray-mode-rule",
                        ProxyMode::Global => "tray-mode-global",
                        ProxyMode::Direct => "tray-mode-direct",
                    };
                    div()
                        .id(id)
                        .flex_1()
                        .h(px(28.0))
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .font_medium()
                        .bg(if active {
                            palette.surface
                        } else {
                            palette.surface_alt
                        })
                        .text_color(if active {
                            palette.accent
                        } else {
                            palette.muted
                        })
                        .child(mode.label())
                        .when(operable, |button| {
                            button
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.switch_mode(mode, cx);
                                }))
                        })
                }),
        )
        .into_any_element()
}

fn render_footer(palette: Palette, cx: &mut Context<TrayPopover>) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .id("tray-popover-open")
                .flex_1()
                .h(px(34.0))
                .rounded_md()
                .bg(palette.accent)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_xs()
                .font_semibold()
                .text_color(palette.surface)
                .child(tr("tray.menu_open"))
                .on_click(cx.listener(|this, _, _, cx| this.open_main_window(cx))),
        )
        .child(
            div()
                .id("tray-popover-settings")
                .size(px(34.0))
                .flex_none()
                .rounded_md()
                .bg(palette.surface_alt)
                .border_1()
                .border_color(palette.border)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(icon(ICON_SETTINGS, palette.muted, 15.0))
                .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_ceiling_enforces_minimum_and_headroom() {
        assert_eq!(chart_ceiling(&[]), CHART_MIN_CEILING);
        assert_eq!(
            chart_ceiling(&[TrafficSample { down: 200, up: 100 }]),
            CHART_MIN_CEILING
        );
        let samples = [
            TrafficSample {
                down: 12_000,
                up: 3_000,
            },
            TrafficSample {
                down: 6_000,
                up: 24_000,
            },
        ];
        assert_eq!(chart_ceiling(&samples), 24_000 + 4_000);
    }
}
