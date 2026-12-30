//! 设置页：内核与系统代理、界面语言、主题与运行目录信息。

use gpui::{
    Animation, AnimationExt, AnyElement, Context, KeyDownEvent, SharedString, Styled, div, px,
};

use super::overview::integration_error_banner;
use super::*;
use crate::assets::{
    ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_CIRCLE_CHECK, ICON_FOLDER, ICON_GIT_BRANCH,
    ICON_LAYOUT, ICON_PLUS, ICON_REFRESH_CW, ICON_SEARCH, ICON_SETTINGS, ICON_SHIELD_CHECK,
    ICON_WINDOW_CLOSE,
};
use crate::config::{CustomListener, Language, Theme, ThemePreset, TunStack};
use crate::theme::{FontWeightExt, Palette, ThemeSpec};

pub(super) fn render_settings(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    div()
        .p_6()
        .when_some(app.integration_error.as_ref(), |page, error| {
            page.child(integration_error_banner(error, palette))
        })
        .child(
            div()
                .p_4()
                .rounded_md()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(section_heading(
                    tr("settings.kernel_proxy"),
                    tr("settings.integration_detail"),
                    ICON_SETTINGS,
                    palette,
                ))
                .child(setting_row(
                    "setting-autostart",
                    tr("settings.autostart"),
                    if app.autostart_available {
                        tr("settings.autostart_detail")
                    } else {
                        tr("settings.autostart_unavailable")
                    },
                    app.autostart_enabled,
                    app.autostart_available,
                    palette,
                    cx.listener(|this, _, _, cx| this.toggle_autostart(cx)),
                ))
                .child(setting_row(
                    "setting-system-proxy",
                    tr("settings.system_proxy"),
                    tr("settings.system_proxy_detail"),
                    app.system_proxy,
                    true,
                    palette,
                    cx.listener(|this, _, _, cx| this.toggle_system_proxy(cx)),
                ))
                .child(system_proxy_bypass_row(app, palette, cx))
                .child(setting_row(
                    "setting-tun",
                    tr("settings.tun"),
                    if app.tun_switch_state() == SwitchState::Starting {
                        tr("settings.tun_starting_detail")
                    } else {
                        tr("settings.tun_detail")
                    },
                    app.tun_switch_state(),
                    app.core_operable(),
                    palette,
                    cx.listener(|this, _, _, cx| this.toggle_tun(cx)),
                ))
                .child(tun_stack_setting_row(app, palette, cx))
                .child(tun_route_exclude_row(app, palette, cx))
                .child(setting_row(
                    "setting-find-process",
                    tr("settings.find_process"),
                    tr("settings.find_process_detail"),
                    app.config.find_process_always,
                    app.baseline.is_some(),
                    palette,
                    cx.listener(|this, _, _, cx| this.toggle_find_process(cx)),
                )),
        )
        .child(
            div()
                .mt_4()
                .p_4()
                .rounded_md()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(section_heading(
                    tr("settings.appearance"),
                    tr("settings.appearance_detail"),
                    ICON_LAYOUT,
                    palette,
                ))
                .child(theme_preset_setting_row(
                    app.config.theme_preset,
                    app.config.theme,
                    palette,
                    cx,
                ))
                .child(setting_row(
                    "setting-dark-theme",
                    tr("settings.dark_theme"),
                    tr("settings.dark_theme_detail"),
                    app.config.theme.is_dark(),
                    true,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_theme(cx);
                    }),
                ))
                .child(language_setting_row(app.config.language, palette, cx))
                .child(font_family_setting_row(app, palette, cx)),
        )
        .child(render_listeners_section(app, palette, cx))
        .child(
            div()
                .mt_4()
                .p_4()
                .rounded_md()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(section_heading(
                    tr("settings.geodata"),
                    tr("settings.geodata_detail"),
                    ICON_SHIELD_CHECK,
                    palette,
                ))
                .child(geodata_update_row(app, palette, cx)),
        )
        .child(
            div()
                .mt_4()
                .p_4()
                .rounded_md()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(section_heading(
                    tr("settings.runtime_dir"),
                    tr("settings.runtime_dir_detail"),
                    ICON_FOLDER,
                    palette,
                ))
                .child(path_row(
                    tr("settings.main_config"),
                    app.paths.config_display(),
                    palette,
                ))
                .child(path_row(
                    tr("settings.data_dir"),
                    app.paths.data_display(),
                    palette,
                ))
                .child(path_row(
                    tr("settings.mihomo_config"),
                    app.paths.runtime_mihomo_config_display(),
                    palette,
                ))
                .child(path_row(
                    tr("settings.mihomo_data"),
                    app.paths.mihomo_data_display(),
                    palette,
                ))
                .child(path_row(
                    tr("settings.controller"),
                    SharedString::from(
                        app.baseline
                            .as_ref()
                            .map(|baseline| baseline.controller_addr.clone())
                            .unwrap_or_else(|| "—".to_owned()),
                    ),
                    palette,
                )),
        )
        .into_any_element()
}

/// Geo 数据是随包资源的用户态副本；更新按钮只替换数据目录，不修改安装目录。
fn geodata_update_row(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let revision = short_revision(&app.geodata_info.revision);
    let updated = super::profiles::format_profile_time(app.geodata_info.updated_at);
    div()
        .mt_2()
        .min_h(px(64.0))
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr("settings.geodata_files")),
                )
                .child(
                    div().mt_1().text_xs().text_color(palette.muted).child(
                        t!(
                            "settings.geodata_version",
                            revision = revision,
                            updated = updated.to_string()
                        )
                        .into_owned(),
                    ),
                )
                .children(app.geodata_status.as_ref().map(|status| {
                    div()
                        .mt_1()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(status.clone())
                })),
        )
        .child(
            div()
                .id("update-geodata")
                .h(px(30.0))
                .px_3()
                .rounded_sm()
                .flex()
                .items_center()
                .gap_2()
                .map(|button| {
                    if app.geodata_updating {
                        button.opacity(0.6)
                    } else {
                        button.cursor_pointer()
                    }
                })
                .bg(palette.accent)
                .text_xs()
                .font_medium()
                .text_color(palette.surface)
                .child(icon(ICON_REFRESH_CW, palette.surface, 13.0))
                .child(if app.geodata_updating {
                    tr("settings.geodata_updating")
                } else {
                    tr("settings.geodata_update")
                })
                .on_click(cx.listener(|this, _, _, cx| this.update_geodata(cx))),
        )
        .into_any_element()
}

fn setting_row(
    id: &'static str,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    state: impl Into<SwitchState>,
    available: bool,
    palette: Palette,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let title = title.into();
    let detail = detail.into();
    let state = state.into();
    let enabled = state == SwitchState::On;
    let pending = state == SwitchState::Starting;
    // 启动中保持文案可读，用居中的呼吸滑块表达过渡；不注册点击事件。
    let thumb = div().size_4().rounded_full().bg(palette.surface);
    let thumb = if pending {
        thumb
            .with_animation(
                "tun-starting-thumb",
                Animation::new(std::time::Duration::from_millis(1200))
                    .repeat()
                    .with_max_fps(20.0),
                |thumb, progress| {
                    thumb.opacity(0.55 + 0.45 * (progress * std::f32::consts::TAU).cos().abs())
                },
            )
            .into_any_element()
    } else {
        thumb.into_any_element()
    };
    div()
        .min_h(px(62.0))
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .opacity(if available || pending { 1.0 } else { 0.5 })
        .child(
            div()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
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
        .when(pending, |row| {
            row.child(
                div()
                    .text_xs()
                    .text_color(palette.accent)
                    .child(state.label()),
            )
        })
        .child(
            div()
                .id(id)
                .w(px(38.0))
                .h(px(22.0))
                .p(px(3.0))
                .rounded_full()
                .flex()
                .items_center()
                .bg(if pending || enabled {
                    palette.accent
                } else {
                    palette.border
                })
                .when(pending, |toggle| toggle.justify_center())
                .when(enabled, |toggle| toggle.justify_end())
                .when(!pending && !enabled, |toggle| toggle.justify_start())
                .child(thumb)
                .when(available && !pending, |toggle| {
                    toggle.cursor_pointer().on_click(handler)
                }),
        )
        .into_any_element()
}

/// 设置页“系统代理绕过”折叠编辑行：收起时仅展示条目计数，展开后以标签形式增删与恢复默认。
fn system_proxy_bypass_row(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let expanded = app.proxy_bypass_open;
    let count_label = t!(
        "settings.proxy_bypass_count",
        count = app.config.system_proxy_bypass.len()
    )
    .into_owned();

    div()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .id("setting-system-proxy-bypass-toggle")
                .min_h(px(62.0))
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_proxy_bypass_panel(cx)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(palette.text)
                                .child(tr("settings.proxy_bypass")),
                        )
                        .child(
                            div()
                                .mt_1()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(tr("settings.proxy_bypass_detail")),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .px_2()
                                .py(px(3.0))
                                .rounded_sm()
                                .bg(palette.surface_alt)
                                .border_1()
                                .border_color(palette.border)
                                .text_xs()
                                .text_color(palette.muted)
                                .child(count_label),
                        )
                        .child(icon(
                            if expanded {
                                ICON_CHEVRON_DOWN
                            } else {
                                ICON_CHEVRON_RIGHT
                            },
                            palette.muted,
                            14.0,
                        )),
                ),
        )
        .when(expanded, |section| {
            section.child(
                div()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(if app.config.system_proxy_bypass.is_empty() {
                        div()
                            .px_3()
                            .py_2()
                            .rounded_sm()
                            .bg(palette.surface_alt)
                            .text_xs()
                            .text_color(palette.muted)
                            .child(tr("settings.proxy_bypass_empty"))
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(app.config.system_proxy_bypass.iter().enumerate().map(
                                |(index, entry)| {
                                    div()
                                        .px_2p5()
                                        .py_1()
                                        .rounded_full()
                                        .bg(palette.surface_alt)
                                        .border_1()
                                        .border_color(palette.border)
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(palette.text)
                                        .child(entry.clone())
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "proxy-bypass-remove-{index}"
                                                )))
                                                .size(px(16.0))
                                                .rounded_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|style| style.bg(palette.surface))
                                                .child(icon(ICON_WINDOW_CLOSE, palette.muted, 10.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.remove_proxy_bypass_entry(index, cx);
                                                })),
                                        )
                                },
                            ))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(30.0))
                                    .px_2p5()
                                    .rounded_sm()
                                    .bg(palette.surface_alt)
                                    .border_1()
                                    .border_color(palette.border)
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .text_color(palette.text)
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, _, cx| {
                                            if event.keystroke.key == "enter"
                                                && !event.is_held
                                                && !event.keystroke.modifiers.modified()
                                                && !this
                                                    .proxy_bypass_input
                                                    .read(cx)
                                                    .has_marked_text()
                                            {
                                                cx.stop_propagation();
                                                this.add_proxy_bypass_entries(cx);
                                            }
                                        },
                                    ))
                                    .child(app.proxy_bypass_input.clone()),
                            )
                            .child(
                                div()
                                    .id("proxy-bypass-add")
                                    .h(px(30.0))
                                    .px_3()
                                    .rounded_sm()
                                    .bg(palette.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(palette.surface)
                                    .child(icon(ICON_PLUS, palette.surface, 12.0))
                                    .child(tr("settings.proxy_bypass_add"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_proxy_bypass_entries(cx);
                                    })),
                            )
                            .when(!app.config.system_proxy_bypass.is_empty(), |row| {
                                row.child(
                                    div()
                                        .id("proxy-bypass-clear")
                                        .h(px(30.0))
                                        .px_3()
                                        .rounded_sm()
                                        .bg(palette.surface_alt)
                                        .border_1()
                                        .border_color(palette.border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(palette.background))
                                        .text_xs()
                                        .text_color(palette.muted)
                                        .child(tr("settings.clear_all"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_proxy_bypass_entries(cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id("proxy-bypass-reset")
                                    .h(px(30.0))
                                    .px_3()
                                    .rounded_sm()
                                    .bg(palette.surface_alt)
                                    .border_1()
                                    .border_color(palette.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(palette.background))
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child(tr("settings.proxy_bypass_reset"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reset_proxy_bypass_defaults(cx);
                                    })),
                            ),
                    )
                    .when_some(app.proxy_bypass_error.as_ref(), |panel, error| {
                        panel.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0xd15b5b))
                                .child(error.clone()),
                        )
                    }),
            )
        })
        .into_any_element()
}

/// 设置页“TUN 路由排除”折叠编辑行：对应 Mihomo `tun.route-exclude-address`（仅支持 IP/CIDR）。
fn tun_route_exclude_row(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let expanded = app.tun_exclude_open;
    let operable = app.tun_stack_operable();
    let count_label = t!(
        "settings.tun_exclude_count",
        count = app.config.tun_route_exclude_address.len()
    )
    .into_owned();

    div()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .id("setting-tun-exclude-toggle")
                .min_h(px(62.0))
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_tun_exclude_panel(cx)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(palette.text)
                                .child(tr("settings.tun_exclude")),
                        )
                        .child(
                            div()
                                .mt_1()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(tr("settings.tun_exclude_detail")),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .px_2()
                                .py(px(3.0))
                                .rounded_sm()
                                .bg(palette.surface_alt)
                                .border_1()
                                .border_color(palette.border)
                                .text_xs()
                                .text_color(palette.muted)
                                .child(count_label),
                        )
                        .child(icon(
                            if expanded {
                                ICON_CHEVRON_DOWN
                            } else {
                                ICON_CHEVRON_RIGHT
                            },
                            palette.muted,
                            14.0,
                        )),
                ),
        )
        .when(expanded, |section| {
            section.child(
                div()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .opacity(if operable { 1.0 } else { 0.6 })
                    .child(if app.config.tun_route_exclude_address.is_empty() {
                        div()
                            .px_3()
                            .py_2()
                            .rounded_sm()
                            .bg(palette.surface_alt)
                            .text_xs()
                            .text_color(palette.muted)
                            .child(tr("settings.tun_exclude_empty"))
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(app.config.tun_route_exclude_address.iter().enumerate().map(
                                |(index, entry)| {
                                    div()
                                        .px_2p5()
                                        .py_1()
                                        .rounded_full()
                                        .bg(palette.surface_alt)
                                        .border_1()
                                        .border_color(palette.border)
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(palette.text)
                                        .child(entry.clone())
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "tun-exclude-remove-{index}"
                                                )))
                                                .size(px(16.0))
                                                .rounded_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(operable, |button| {
                                                    button
                                                        .cursor_pointer()
                                                        .hover(|style| style.bg(palette.surface))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.remove_tun_route_exclude_entry(
                                                                    index, cx,
                                                                );
                                                            },
                                                        ))
                                                })
                                                .child(icon(
                                                    ICON_WINDOW_CLOSE,
                                                    palette.muted,
                                                    10.0,
                                                )),
                                        )
                                },
                            ))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(30.0))
                                    .px_2p5()
                                    .rounded_sm()
                                    .bg(palette.surface_alt)
                                    .border_1()
                                    .border_color(palette.border)
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .text_color(palette.text)
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, _, cx| {
                                            if event.keystroke.key == "enter"
                                                && !event.is_held
                                                && !event.keystroke.modifiers.modified()
                                                && !this
                                                    .tun_exclude_input
                                                    .read(cx)
                                                    .has_marked_text()
                                            {
                                                cx.stop_propagation();
                                                this.add_tun_route_exclude_entries(cx);
                                            }
                                        },
                                    ))
                                    .child(app.tun_exclude_input.clone()),
                            )
                            .child(
                                div()
                                    .id("tun-exclude-add")
                                    .h(px(30.0))
                                    .px_3()
                                    .rounded_sm()
                                    .bg(palette.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap_1()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(palette.surface)
                                    .child(icon(ICON_PLUS, palette.surface, 12.0))
                                    .child(tr("settings.tun_exclude_add"))
                                    .when(operable, |button| {
                                        button.cursor_pointer().on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.add_tun_route_exclude_entries(cx);
                                            },
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .id("tun-exclude-add-lan")
                                    .h(px(30.0))
                                    .px_3()
                                    .rounded_sm()
                                    .bg(palette.surface_alt)
                                    .border_1()
                                    .border_color(palette.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_xs()
                                    .text_color(palette.muted)
                                    .child(tr("settings.tun_exclude_add_lan"))
                                    .when(operable, |button| {
                                        button
                                            .cursor_pointer()
                                            .hover(|style| style.bg(palette.background))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.add_common_lan_tun_excludes(cx);
                                            }))
                                    }),
                            )
                            .when(!app.config.tun_route_exclude_address.is_empty(), |row| {
                                row.child(
                                    div()
                                        .id("tun-exclude-clear")
                                        .h(px(30.0))
                                        .px_3()
                                        .rounded_sm()
                                        .bg(palette.surface_alt)
                                        .border_1()
                                        .border_color(palette.border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .text_color(palette.muted)
                                        .child(tr("settings.clear_all"))
                                        .when(operable, |button| {
                                            button
                                                .cursor_pointer()
                                                .hover(|style| style.bg(palette.background))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.clear_tun_route_exclude_entries(cx);
                                                }))
                                        }),
                                )
                            }),
                    )
                    .when_some(app.tun_exclude_error.as_ref(), |panel, error| {
                        panel.child(
                            div()
                                .text_xs()
                                .text_color(rgb(0xd15b5b))
                                .child(error.clone()),
                        )
                    }),
            )
        })
        .into_any_element()
}

fn theme_preset_setting_row(
    selected: ThemePreset,
    mode: Theme,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    div()
        .min_h(px(62.0))
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr("settings.theme_preset")),
                )
                .child(
                    div()
                        .mt_1()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(tr("settings.theme_preset_detail")),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap_1()
                .p_1()
                .rounded_sm()
                .bg(palette.surface_alt)
                .border_1()
                .border_color(palette.border)
                .children(
                    ThemeSpec::all()
                        .iter()
                        .map(|spec| theme_preset_option(spec, selected, mode, palette, cx)),
                ),
        )
        .into_any_element()
}

fn theme_preset_option(
    spec: &'static ThemeSpec,
    selected: ThemePreset,
    mode: Theme,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = spec.preset == selected;
    let preview = spec.palette(mode);
    let preset = spec.preset;
    div()
        .id(SharedString::from(format!("theme-preset-{}", spec.id)))
        .h(px(28.0))
        .px_3()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .gap_1p5()
        .cursor_pointer()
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
        .child(
            // 预览点随当前明暗模式同步，便于切换前直观看见该主题的主强调与状态色。
            div()
                .flex()
                .items_center()
                .gap_0p5()
                .child(div().size(px(6.0)).rounded_full().bg(preview.accent))
                .child(div().size(px(6.0)).rounded_full().bg(preview.success)),
        )
        .child(tr(spec.label_key))
        .on_click(cx.listener(move |this, _, _, cx| this.set_theme_preset(preset, cx)))
        .into_any_element()
}

/// 字体选择器单次渲染的候选数量上限，避免系统数百个字体一次性铺开拖慢页面布局。
const FONT_PICKER_RENDER_LIMIT: usize = 36;

/// 设置页“界面字体”折叠选择行：默认显示当前字体名，展开后支持按关键词筛选系统已安装字体并即时切换。
fn font_family_setting_row(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let expanded = app.font_picker_open;
    let current_label: SharedString = match app.config.font_family.as_deref() {
        Some(family) => SharedString::from(family.to_owned()),
        None => tr("settings.font_default"),
    };

    div()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .id("setting-font-family-toggle")
                .min_h(px(62.0))
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_font_picker(cx)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(palette.text)
                                .child(tr("settings.font_family")),
                        )
                        .child(
                            div()
                                .mt_1()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(tr("settings.font_family_detail")),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .max_w(px(220.0))
                                .truncate()
                                .px_2()
                                .py(px(3.0))
                                .rounded_sm()
                                .bg(palette.surface_alt)
                                .border_1()
                                .border_color(palette.border)
                                .text_xs()
                                .text_color(if app.config.font_family.is_some() {
                                    palette.accent
                                } else {
                                    palette.muted
                                })
                                .child(current_label),
                        )
                        .child(icon(
                            if expanded {
                                ICON_CHEVRON_DOWN
                            } else {
                                ICON_CHEVRON_RIGHT
                            },
                            palette.muted,
                            14.0,
                        )),
                ),
        )
        .when(expanded, |section| {
            let query = app.font_search_input.read(cx).content().to_owned();
            let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
            let has_query = !tokens.is_empty();
            let all_fonts = app.available_fonts.as_deref().unwrap_or(&[]);
            let matched: Vec<&String> = all_fonts
                .iter()
                .filter(|name| {
                    if tokens.is_empty() {
                        return true;
                    }
                    let lower = name.to_lowercase();
                    tokens.iter().all(|token| lower.contains(token))
                })
                .collect();

            let selected = app.config.font_family.as_deref();
            let mut items: Vec<AnyElement> = Vec::new();
            let mut pinned_selected: Option<&str> = None;
            if !has_query {
                items.push(font_option_card(
                    "font-opt-default",
                    tr("settings.font_default"),
                    selected.is_none(),
                    palette,
                    cx.listener(|this, _, _, cx| this.set_font_family(None, cx)),
                ));
                // 若当前已选字体在字母表靠后位置，未搜索时置顶紧跟“自动默认”，展开即可直观看到高亮态。
                if let Some(sel) = selected
                    && let Some(found) = matched.iter().find(|name| name.eq_ignore_ascii_case(sel))
                {
                    let family_owned = (*found).clone();
                    pinned_selected = Some(found.as_str());
                    items.push(font_option_card(
                        "font-opt-selected",
                        SharedString::from(family_owned.clone()),
                        true,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.set_font_family(Some(family_owned.clone()), cx);
                        }),
                    ));
                }
            }
            let remaining_slots = FONT_PICKER_RENDER_LIMIT.saturating_sub(items.len());
            let mut shown_fonts = usize::from(pinned_selected.is_some());
            for (idx, family) in matched
                .iter()
                .filter(|name| !pinned_selected.is_some_and(|pin| name.eq_ignore_ascii_case(pin)))
                .take(remaining_slots)
                .enumerate()
            {
                shown_fonts += 1;
                let family_owned = (*family).clone();
                let active = selected.is_some_and(|sel| sel.eq_ignore_ascii_case(family));
                items.push(font_option_card(
                    SharedString::from(format!("font-opt-{idx}")),
                    SharedString::from(family_owned.clone()),
                    active,
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        this.set_font_family(Some(family_owned.clone()), cx);
                    }),
                ));
            }
            let hidden_count = matched.len().saturating_sub(shown_fonts);

            section.child(
                div()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .max_w(px(340.0))
                                    .h(px(30.0))
                                    .px_2p5()
                                    .rounded_sm()
                                    .bg(palette.surface_alt)
                                    .border_1()
                                    .border_color(palette.border)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon(ICON_SEARCH, palette.muted, 13.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_color(palette.text)
                                            .child(app.font_search_input.clone()),
                                    )
                                    .when(!query.is_empty(), |bar| {
                                        bar.child(
                                            div()
                                                .id("font-search-clear")
                                                .size(px(18.0))
                                                .rounded_sm()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|style| style.bg(palette.surface))
                                                .child(icon(ICON_WINDOW_CLOSE, palette.muted, 10.0))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.clear_font_search(cx);
                                                })),
                                        )
                                    }),
                            )
                            .when(selected.is_some(), |bar| {
                                bar.child(
                                    div()
                                        .id("font-reset-default")
                                        .h(px(30.0))
                                        .px_3()
                                        .rounded_sm()
                                        .bg(palette.surface_alt)
                                        .border_1()
                                        .border_color(palette.border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(palette.background))
                                        .text_xs()
                                        .text_color(palette.muted)
                                        .child(tr("settings.font_reset"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_font_family(None, cx);
                                        })),
                                )
                            }),
                    )
                    .child(if items.is_empty() {
                        div()
                            .px_3()
                            .py_3()
                            .rounded_sm()
                            .bg(palette.surface_alt)
                            .text_xs()
                            .text_color(palette.muted)
                            .child(tr("settings.font_search_empty"))
                            .into_any_element()
                    } else {
                        div()
                            .grid()
                            .grid_cols(3)
                            .gap_1p5()
                            .children(items)
                            .into_any_element()
                    })
                    .when(hidden_count > 0, |panel| {
                        panel.child(div().text_xs().text_color(palette.muted).child(
                            t!("settings.font_more_hint", count = hidden_count).into_owned(),
                        ))
                    }),
            )
        })
        .into_any_element()
}

fn font_option_card(
    id: impl Into<gpui::ElementId>,
    label: SharedString,
    active: bool,
    palette: Palette,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .min_w_0()
        .h(px(32.0))
        .px_2p5()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_between()
        .gap_1p5()
        .cursor_pointer()
        .bg(if active {
            palette.accent_soft
        } else {
            palette.surface_alt
        })
        .border_1()
        .border_color(if active {
            palette.accent
        } else {
            palette.border
        })
        .hover(move |style| {
            if active {
                style
            } else {
                style.bg(palette.background)
            }
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_medium()
                .text_color(if active { palette.accent } else { palette.text })
                .child(label),
        )
        .when(active, |card| {
            card.child(icon(ICON_CIRCLE_CHECK, palette.accent, 13.0))
        })
        .on_click(handler)
        .into_any_element()
}

fn language_setting_row(
    language: Language,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    div()
        .min_h(px(62.0))
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr("settings.language")),
                )
                .child(
                    div()
                        .mt_1()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(tr("settings.language_detail")),
                ),
        )
        .child(
            div()
                .flex()
                .p_1()
                .rounded_sm()
                .bg(palette.surface_alt)
                .border_1()
                .border_color(palette.border)
                .child(language_option(
                    Language::Chinese,
                    tr("settings.language_chinese"),
                    language,
                    palette,
                    cx,
                ))
                .child(language_option(
                    Language::English,
                    tr("settings.language_english"),
                    language,
                    palette,
                    cx,
                )),
        )
        .into_any_element()
}

fn language_option(
    language: Language,
    label: SharedString,
    selected: Language,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = language == selected;
    div()
        .id(match language {
            Language::Chinese => "language-zh-cn",
            Language::English => "language-en-us",
        })
        .h(px(28.0))
        .px_3()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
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
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| this.set_language(language, cx)))
        .into_any_element()
}

fn tun_stack_setting_row(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let available = app.tun_stack_operable();
    let selected = app.config.tun_stack;
    div()
        .min_h(px(62.0))
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .opacity(if available { 1.0 } else { 0.5 })
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .child(tr("settings.tun_stack")),
                )
                .child(
                    div()
                        .mt_1()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(tr("settings.tun_stack_detail")),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .p_1()
                .rounded_sm()
                .bg(palette.surface_alt)
                .border_1()
                .border_color(palette.border)
                .children(
                    TunStack::all()
                        .into_iter()
                        .map(|stack| tun_stack_option(stack, selected, available, palette, cx)),
                ),
        )
        .into_any_element()
}

fn tun_stack_option(
    stack: TunStack,
    selected: TunStack,
    available: bool,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = stack == selected;
    let (id, label) = match stack {
        TunStack::Mips => ("tun-stack-mips", tr("settings.tun_stack_mips")),
        TunStack::Mixed => ("tun-stack-mixed", tr("settings.tun_stack_mixed")),
        TunStack::System => ("tun-stack-system", tr("settings.tun_stack_system")),
        TunStack::Gvisor => ("tun-stack-gvisor", tr("settings.tun_stack_gvisor")),
    };
    div()
        .id(id)
        .h(px(28.0))
        .px_2p5()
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
        .child(label)
        .when(available, |option| {
            option
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.set_tun_stack(stack, cx)))
        })
        .into_any_element()
}

fn path_row(
    label: impl Into<SharedString>,
    path: impl Into<SharedString>,
    palette: Palette,
) -> AnyElement {
    let label = label.into();
    let path = path.into();
    div()
        .min_h(px(42.0))
        .flex()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(palette.border)
        .child(div().text_sm().text_color(palette.text).child(label))
        .child(
            div()
                .max_w(px(380.0))
                .text_xs()
                .text_color(palette.muted)
                .text_ellipsis()
                .whitespace_nowrap()
                .child(path),
        )
        .into_any_element()
}

fn render_listeners_section(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let mixed_port = app.baseline.as_ref().map_or(7890, |b| b.mixed_port);
    let default_desc = format!("127.0.0.1:{mixed_port} (mixed)");

    let mut container = div()
        .mt_4()
        .p_4()
        .rounded_md()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .child(section_heading(
            tr("settings.listeners"),
            tr("settings.listeners_detail"),
            ICON_GIT_BRANCH,
            palette,
        ))
        .child(
            div()
                .min_h(px(42.0))
                .flex()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(palette.muted)
                        .child("mixed-port (Default)"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text)
                        .child(SharedString::from(default_desc)),
                ),
        );

    for listener in &app.config.listeners {
        container = container.child(render_listener_row(listener, palette, cx));
    }

    container = container.child(render_listener_add_form(app, palette, cx));
    container.into_any_element()
}

fn render_listener_row(
    listener: &CustomListener,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let id_for_del = listener.id.clone();
    let title = format!(
        "{} ({} {}:{})",
        listener.name,
        listener.listener_type,
        listener.listen_addr(),
        listener.port
    );
    let current_rule = listener.rule.clone();
    let allow_lan = listener.allow_lan;

    div()
        .min_h(px(48.0))
        .py_2()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_sm()
                .font_medium()
                .text_color(palette.text)
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .p_0p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .child(listener_scope_chip(
                            &listener.id,
                            false,
                            tr("settings.listener_scope_local"),
                            allow_lan,
                            palette,
                            cx,
                        ))
                        .child(listener_scope_chip(
                            &listener.id,
                            true,
                            tr("settings.listener_scope_lan"),
                            allow_lan,
                            palette,
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .p_0p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .child(listener_rule_chip(
                            &listener.id,
                            None,
                            tr("settings.listener_mode_default"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        ))
                        .child(listener_rule_chip(
                            &listener.id,
                            Some("rule"),
                            tr("settings.listener_mode_rule"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        ))
                        .child(listener_rule_chip(
                            &listener.id,
                            Some("global"),
                            tr("settings.listener_mode_global"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        ))
                        .child(listener_rule_chip(
                            &listener.id,
                            Some("direct"),
                            tr("settings.listener_mode_direct"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        )),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("del-listener-{}", listener.id)))
                        .h(px(26.0))
                        .px_2p5()
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.muted)
                        .child(tr("settings.delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_custom_listener(id_for_del.clone(), cx);
                        })),
                ),
        )
        .into_any_element()
}

fn listener_scope_chip(
    listener_id: &str,
    allow_lan: bool,
    label: SharedString,
    current: bool,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = allow_lan == current;
    let id_owned = listener_id.to_owned();
    let chip_id = SharedString::from(format!(
        "listener-scope-{}-{}",
        listener_id,
        if allow_lan { "lan" } else { "local" }
    ));

    div()
        .id(chip_id)
        .h(px(24.0))
        .px_2()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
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
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.update_custom_listener_lan(id_owned.clone(), allow_lan, cx);
        }))
        .into_any_element()
}

fn listener_rule_chip(
    listener_id: &str,
    rule_val: Option<&'static str>,
    label: SharedString,
    current: Option<&str>,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = match (rule_val, current) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    let id_owned = listener_id.to_owned();
    let target_rule = rule_val.map(|s| s.to_owned());
    let chip_id = SharedString::from(format!(
        "listener-rule-{}-{}",
        listener_id,
        rule_val.unwrap_or("default")
    ));

    div()
        .id(chip_id)
        .h(px(24.0))
        .px_2()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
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
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.update_custom_listener_rule(id_owned.clone(), target_rule.clone(), cx);
        }))
        .into_any_element()
}

fn render_listener_add_form(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let current_type = app.listener_form_type.clone();
    let current_allow_lan = app.listener_form_allow_lan;
    let current_rule = app.listener_form_rule.clone();

    div()
        .mt_3()
        .pt_2()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(140.0))
                        .p_1p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.text)
                        .line_height(px(18.0))
                        .child(app.listener_form_name.clone()),
                )
                .child(
                    div()
                        .w(px(90.0))
                        .p_1p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.text)
                        .line_height(px(18.0))
                        .child(app.listener_form_port.clone()),
                )
                .child(
                    div()
                        .flex()
                        .p_0p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .child(form_type_option("http", &current_type, palette, cx))
                        .child(form_type_option("socks", &current_type, palette, cx))
                        .child(form_type_option("mixed", &current_type, palette, cx)),
                )
                .child(
                    div()
                        .flex()
                        .p_0p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .child(form_scope_option(
                            false,
                            tr("settings.listener_scope_local"),
                            current_allow_lan,
                            palette,
                            cx,
                        ))
                        .child(form_scope_option(
                            true,
                            tr("settings.listener_scope_lan"),
                            current_allow_lan,
                            palette,
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .p_0p5()
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .border_1()
                        .border_color(palette.border)
                        .child(form_rule_option(
                            None,
                            tr("settings.listener_mode_default"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        ))
                        .child(form_rule_option(
                            Some("rule"),
                            tr("settings.listener_mode_rule"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        ))
                        .child(form_rule_option(
                            Some("global"),
                            tr("settings.listener_mode_global"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        ))
                        .child(form_rule_option(
                            Some("direct"),
                            tr("settings.listener_mode_direct"),
                            current_rule.as_deref(),
                            palette,
                            cx,
                        )),
                )
                .child(
                    div()
                        .id("add-custom-listener-btn")
                        .h(px(28.0))
                        .px_3()
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .bg(palette.accent)
                        .text_xs()
                        .font_medium()
                        .text_color(palette.surface)
                        .child(icon(ICON_PLUS, palette.surface, 13.0))
                        .child(tr("settings.save_and_reload"))
                        .on_click(cx.listener(|this, _, _, cx| this.add_custom_listener(cx))),
                ),
        )
        .into_any_element()
}

fn form_scope_option(
    allow_lan: bool,
    label: SharedString,
    current: bool,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = allow_lan == current;
    let id = if allow_lan {
        "form-listener-scope-lan"
    } else {
        "form-listener-scope-local"
    };
    div()
        .id(id)
        .h(px(24.0))
        .px_2p5()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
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
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_listener_form_allow_lan(allow_lan, cx);
        }))
        .into_any_element()
}

fn form_type_option(
    type_name: &'static str,
    current: &str,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = current == type_name;
    div()
        .id(SharedString::from(format!(
            "form-listener-type-{type_name}"
        )))
        .h(px(24.0))
        .px_2p5()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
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
        .child(type_name)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_listener_form_type(type_name.to_owned(), cx);
        }))
        .into_any_element()
}

fn form_rule_option(
    rule_val: Option<&'static str>,
    label: SharedString,
    current: Option<&str>,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = match (rule_val, current) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    let target = rule_val.map(|s| s.to_owned());
    let id = SharedString::from(format!(
        "form-listener-rule-{}",
        rule_val.unwrap_or("default")
    ));
    div()
        .id(id)
        .h(px(24.0))
        .px_2()
        .rounded_sm()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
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
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_listener_form_rule(target.clone(), cx);
        }))
        .into_any_element()
}
