//! 代理页：运行模式切换、策略分组折叠列表与节点选择。

use gpui::{AnyElement, Context, SharedString, Styled, div, px};
use rust_i18n::t;

use super::*;
use crate::assets::{
    ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_CIRCLE_CHECK, ICON_GIT_BRANCH, ICON_SEARCH,
    ICON_WINDOW_CLOSE,
};
use crate::mihomo::controller::{GroupSnapshot, NodeSnapshot};
use crate::theme::{FontWeightExt, Palette};

/// 节点全名提示独立于卡片布局，避免完整文本撑宽三列网格。
struct NodeNameTooltip {
    /// 原始节点名称，不使用界面中的省略文本。
    name: SharedString,
    /// 与触发提示的页面保持一致的主题配色。
    palette: Palette,
}

impl Render for NodeNameTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::platform::apply_ui_font(
            div()
                .max_w(px(480.0))
                .px_3()
                .py_2()
                .rounded_sm()
                .bg(self.palette.surface)
                .border_1()
                .border_color(self.palette.border)
                .shadow_md()
                .text_sm()
                .text_color(self.palette.text)
                // 提示允许换行且不截断，让超长名称也能完整阅读。
                .whitespace_normal()
                .child(self.name.clone()),
        )
    }
}

/// 由 GPUI 管理悬浮延迟和关闭时机，仅在实际显示提示时创建实体。
fn node_name_tooltip(
    name: String,
    palette: Palette,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let name = SharedString::from(name);
    move |_, cx| {
        cx.new(|_| NodeNameTooltip {
            name: name.clone(),
            palette,
        })
        .into()
    }
}

fn group_kind_label(group: &GroupSnapshot) -> &'static str {
    if group.selectable {
        "proxy.kind_selector"
    } else {
        "proxy.kind_auto"
    }
}

pub(super) fn group_auto_expanded(groups: &[GroupSnapshot], name: &str) -> bool {
    let mut budget = PROXY_AUTO_EXPAND_NODE_BUDGET;
    for group in groups {
        if group.nodes.len() > PROXY_AUTO_COLLAPSE_NODES {
            if group.name == name {
                return false;
            }
            continue;
        }
        if group.name == name {
            return group.nodes.len() <= budget;
        }
        budget = budget.saturating_sub(group.nodes.len());
    }
    false
}

pub(super) fn render_proxies(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    // 配置更新与模式切换共用互斥，避免热重载把新模式覆盖回旧值。
    let mode_available = app.mihomo_running() && !app.profile_actions_locked();
    let query = app.proxies_search.read(cx).content().to_owned();
    let tokens = parse_proxy_search_tokens(&query);
    let has_query = !tokens.is_empty();
    let show_groups = !app.groups.is_empty() && app.mode != ProxyMode::Direct;

    let mut matched_groups: Vec<(usize, &GroupSnapshot, Vec<usize>)> = Vec::new();
    let mut matched_nodes_total = 0usize;
    if show_groups && has_query {
        for (index, group) in app.groups.iter().enumerate() {
            let indices = filtered_ordered_node_indices(
                &group.nodes,
                &tokens,
                app.node_sort_by_delay,
                |node| app.node_delay(node).flatten(),
            );
            if !indices.is_empty() {
                matched_nodes_total += indices.len();
                matched_groups.push((index, group, indices));
            }
        }
    }

    div()
        .p_6()
        .when_some(app.proxy_error.as_ref(), |page, error| {
            page.child(super::overview::integration_error_banner(error, palette))
        })
        .child(
            div()
                .p_4()
                .rounded_md()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .child(section_heading(
                            tr("proxy.mode_title"),
                            tr("proxy.mode_detail"),
                            ICON_GIT_BRANCH,
                            palette,
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .id("proxies-sort")
                                        .px_3()
                                        .h(px(28.0))
                                        .rounded_sm()
                                        .flex()
                                        .items_center()
                                        .whitespace_nowrap()
                                        .cursor_pointer()
                                        .bg(if app.node_sort_by_delay {
                                            palette.accent_soft
                                        } else {
                                            palette.surface_alt
                                        })
                                        .text_xs()
                                        .text_color(if app.node_sort_by_delay {
                                            palette.accent
                                        } else {
                                            palette.muted
                                        })
                                        .child(tr(if app.node_sort_by_delay {
                                            "proxy.sort_delay"
                                        } else {
                                            "proxy.sort_default"
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            // 只切换展示方式，保留分组展开状态、已加载数量和当前选择。
                                            this.node_sort_by_delay = !this.node_sort_by_delay;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("proxies-refresh")
                                        .px_3()
                                        .h(px(28.0))
                                        .rounded_sm()
                                        .flex()
                                        .items_center()
                                        .map(|button| {
                                            if mode_available {
                                                button.cursor_pointer()
                                            } else {
                                                button.opacity(0.5)
                                            }
                                        })
                                        .bg(palette.surface_alt)
                                        .text_xs()
                                        .text_color(palette.muted)
                                        .child(tr("proxy.refresh"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.mihomo_running()
                                                && !this.profile_actions_locked()
                                            {
                                                this.proxy_error = None;
                                                this.fetch_runtime_state(cx);
                                            }
                                        })),
                                ),
                        ),
                )
                .child(
                    div().mt_3().flex().gap_2().children(
                        [ProxyMode::Rule, ProxyMode::Global, ProxyMode::Direct]
                            .into_iter()
                            .map(|mode| mode_button(mode, app, mode_available, palette, cx)),
                    ),
                ),
        )
        .children(if app.groups.is_empty() {
            // 内核未运行或尚未拉到分组时展示引导空态。
            vec![
                div()
                    .mt_4()
                    .p_8()
                    .rounded_md()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .bg(palette.surface)
                    .border_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text)
                            .child(if app.proxies_loading {
                                tr("proxy.loading")
                            } else {
                                tr("proxy.empty_title")
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted)
                            .child(tr("proxy.empty_detail")),
                    )
                    .into_any_element(),
            ]
        } else if app.mode == ProxyMode::Direct {
            // 直连模式不经过任何代理节点，分组列表没有操作意义，展示提示。
            vec![direct_mode_hint(palette)]
        } else {
            let mut body = vec![proxies_search_bar(
                app,
                &query,
                has_query,
                matched_nodes_total,
                matched_groups.len(),
                palette,
                cx,
            )];
            if has_query {
                if matched_groups.is_empty() {
                    body.push(proxies_filter_empty(palette, cx));
                } else {
                    body.push(
                        div()
                            .mt_3()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .children(matched_groups.into_iter().map(|(index, group, indices)| {
                                let expanded = app.group_expanded_in_search(group);
                                let rendered = app.group_rendered_count(group);
                                proxy_group_panel(
                                    index,
                                    group,
                                    expanded,
                                    rendered,
                                    Some(&indices),
                                    app,
                                    palette,
                                    cx,
                                )
                            }))
                            .into_any_element(),
                    );
                }
            } else {
                body.push(
                    div()
                        .mt_3()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children(app.groups.iter().enumerate().map(|(index, group)| {
                            let expanded = app.group_expanded(group);
                            let rendered = app.group_rendered_count(group);
                            proxy_group_panel(
                                index, group, expanded, rendered, None, app, palette, cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
            body
        })
        .into_any_element()
}

/// 代理页节点搜索栏：输入关键词实时跨组筛选节点名称与协议，并显示匹配计数。
fn proxies_search_bar(
    app: &PureClash,
    query: &str,
    has_query: bool,
    matched_nodes: usize,
    matched_groups: usize,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let summary = if has_query {
        t!(
            "proxy.search_summary",
            nodes = matched_nodes,
            groups = matched_groups
        )
        .into_owned()
    } else {
        t!("proxy.groups_total", count = app.groups.len()).into_owned()
    };

    div()
        .mt_4()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .max_w(px(360.0))
                .h(px(32.0))
                .px_2p5()
                .rounded_sm()
                .bg(palette.surface)
                .border_1()
                .border_color(palette.border)
                .flex()
                .items_center()
                .gap_2()
                .child(icon(ICON_SEARCH, palette.muted, 14.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_color(palette.text)
                        .child(app.proxies_search.clone()),
                )
                .when(!query.is_empty(), |bar| {
                    bar.child(
                        div()
                            .id("proxies-search-clear")
                            .size(px(20.0))
                            .rounded_sm()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(palette.surface_alt))
                            .child(icon(ICON_WINDOW_CLOSE, palette.muted, 11.0))
                            .on_click(cx.listener(|this, _, _, cx| this.clear_proxies_search(cx))),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(palette.muted)
                .child(summary),
        )
        .into_any_element()
}

/// 搜索无匹配节点时的空态卡片，提供一键清空筛选入口。
fn proxies_filter_empty(palette: Palette, cx: &mut Context<PureClash>) -> AnyElement {
    div()
        .mt_3()
        .p_8()
        .rounded_md()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .text_sm()
                .text_color(palette.text)
                .child(tr("proxy.search_empty")),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(tr("proxy.search_empty_hint")),
        )
        .child(
            div()
                .id("proxies-empty-clear-search")
                .mt_1()
                .h(px(28.0))
                .px_3()
                .rounded_sm()
                .bg(palette.surface_alt)
                .border_1()
                .border_color(palette.border)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_xs()
                .text_color(palette.accent)
                .hover(|style| style.bg(palette.accent_soft))
                .child(tr("proxy.clear_search"))
                .on_click(cx.listener(|this, _, _, cx| this.clear_proxies_search(cx))),
        )
        .into_any_element()
}

/// 直连模式提示卡：该模式下请求不经过代理节点，无需选择分组。
fn direct_mode_hint(palette: Palette) -> AnyElement {
    div()
        .mt_4()
        .p_8()
        .rounded_md()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .text_sm()
                .text_color(palette.text)
                .child(tr("proxy.direct_title")),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(tr("proxy.direct_detail")),
        )
        .into_any_element()
}

fn mode_button(
    mode: ProxyMode,
    app: &PureClash,
    available: bool,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let active = mode == app.mode;
    div()
        .id(mode.label())
        .map(|button| {
            if available {
                button.cursor_pointer()
            } else {
                button.opacity(0.5)
            }
        })
        .flex_1()
        .min_h(px(56.0))
        .p_3()
        .rounded_sm()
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
        .child(
            div()
                .text_sm()
                .font_medium()
                .text_color(if active { palette.accent } else { palette.text })
                .child(mode.label()),
        )
        .child(
            div()
                .mt_1()
                .text_xs()
                .text_color(palette.muted)
                .child(mode.detail()),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
        .into_any_element()
}

fn proxy_group_panel(
    group_index: usize,
    group: &GroupSnapshot,
    expanded: bool,
    rendered: usize,
    filtered_indices: Option<&[usize]>,
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let searching = filtered_indices.is_some();
    let group_name = group.name.clone();
    let test_name = group.name.clone();
    let more_source = group.name.clone();
    let group_testing = group
        .nodes
        .iter()
        .any(|node| app.delay_testing.contains(&node.name));
    let nodes_count_label = match filtered_indices {
        Some(indices) => t!(
            "proxy.nodes_filtered",
            matched = indices.len().to_string(),
            total = group.nodes.len().to_string()
        )
        .into_owned(),
        None => t!("proxy.nodes", count = group.nodes.len().to_string()).into_owned(),
    };
    div()
        .p_4()
        .rounded_md()
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
        .child(
            div()
                .id(SharedString::from(format!("proxy-group-{group_index}")))
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                // 整个标题栏（含空白、当前节点、数量和箭头）都可展开/收起。
                .on_click(cx.listener(move |this, _, _, cx| {
                    if searching {
                        this.toggle_group_expanded_in_search(group_name.clone(), cx);
                    } else {
                        this.toggle_group_expanded(group_name.clone(), cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_base()
                                .font_semibold()
                                .text_color(palette.text)
                                .child(group.name.clone()),
                        )
                        .child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .rounded_sm()
                                .bg(palette.surface_alt)
                                .text_xs()
                                .text_color(palette.muted)
                                .child(tr(group_kind_label(group))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        // 整组测速：一次请求更新组内全部节点延迟。
                        .child(
                            div()
                                .id(SharedString::from(format!("proxy-test-{group_index}")))
                                .px_2()
                                .py(px(3.0))
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .bg(palette.surface_alt)
                                .text_xs()
                                .text_color(if group_testing {
                                    palette.accent
                                } else {
                                    palette.muted
                                })
                                .child(if group_testing {
                                    tr("proxy.testing")
                                } else {
                                    tr("proxy.test")
                                })
                                .on_click({
                                    let name = test_name.clone();
                                    cx.listener(move |this, _, _, cx| {
                                        // 测速是独立操作，不向标题栏冒泡触发折叠。
                                        cx.stop_propagation();
                                        this.test_group_delay(name.clone(), cx);
                                    })
                                }),
                        )
                        .children((!expanded && !group.now.is_empty()).then(|| {
                            div()
                                .id(SharedString::from(format!("proxy-current-{group_index}")))
                                .max_w(px(240.0))
                                .truncate()
                                .text_xs()
                                .text_color(palette.muted)
                                .tooltip(node_name_tooltip(group.now.clone(), palette))
                                .child(group.now.clone())
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(nodes_count_label),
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
        // 折叠时不渲染节点行；展开时按页渲染普通网格，剩余节点通过
        // “显示更多”加载，单次布局量有硬上界，滚动只保留页面一层。
        .children(expanded.then(|| {
            // 搜索态复用外层已筛选排序的下标；常规态延迟到展开时再排序，避免折叠大组白算。
            let indices = match filtered_indices {
                Some(indices) => indices.to_vec(),
                None => ordered_node_indices(&group.nodes, app.node_sort_by_delay, |node| {
                    app.node_delay(node).flatten()
                }),
            };
            let total_visible = indices.len();
            let rendered = rendered.min(total_visible);
            let mut list = div().mt_3().child(
                // 所有节点共用等宽列（minmax(0, 1fr)），避免逐行 Flex 被长名称
                // 撑宽；末行不足三项时仍与上方列对齐，不拉伸剩余卡片。
                div().grid().grid_cols(PROXY_NODE_COLUMNS).gap_2().children(
                    indices.into_iter().take(rendered).map(|node_index| {
                        proxy_node_row(
                            group_index,
                            node_index,
                            &group.nodes[node_index],
                            group.now.as_str(),
                            app,
                            palette,
                            cx,
                        )
                    }),
                ),
            );
            if rendered < total_visible {
                let more_name = more_source.clone();
                let remaining = total_visible - rendered;
                list = list.child(
                    div()
                        .id(SharedString::from(format!("proxy-more-{group_index}")))
                        .mt_3()
                        .h(px(32.0))
                        .rounded_sm()
                        .bg(palette.surface_alt)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(t!("proxy.show_more", count = remaining.to_string()).into_owned())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.show_more_nodes(more_name.clone(), cx)
                        })),
                );
            }
            list
        }))
        .into_any_element()
}

/// 拆解代理页搜索关键词（空白分隔、大小写不敏感）。
fn parse_proxy_search_tokens(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// 大小写不敏感模糊匹配：空格分隔的多关键词须全部命中节点名称或协议类型之一。
fn matches_proxy_node(node: &NodeSnapshot, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let name = node.name.to_lowercase();
    let kind = node.kind.to_lowercase();
    tokens
        .iter()
        .all(|token| name.contains(token) || kind.contains(token))
}

/// 先按搜索关键词筛选，再按需按有效延迟升序排列；始终保留原分组内真实下标，
/// 确保点击切换节点和持久化记忆不受搜索或排序影响。
fn filtered_ordered_node_indices(
    nodes: &[NodeSnapshot],
    tokens: &[String],
    by_delay: bool,
    delay: impl Fn(&NodeSnapshot) -> Option<u64>,
) -> Vec<usize> {
    let mut indices: Vec<_> = (0..nodes.len())
        .filter(|&index| matches_proxy_node(&nodes[index], tokens))
        .collect();
    if by_delay {
        indices.sort_by_key(
            |&index| match delay(&nodes[index]).filter(|&value| value > 0) {
                Some(value) => (false, value),
                None => (true, 0),
            },
        );
    }
    indices
}

/// 生成展示用的原始下标，避免排序改变节点点击目标、持久化选择或缺失节点回退顺序。
/// 有效延迟升序；未知/超时置后，同延迟与未知节点均保持配置原序。
fn ordered_node_indices(
    nodes: &[NodeSnapshot],
    by_delay: bool,
    delay: impl Fn(&NodeSnapshot) -> Option<u64>,
) -> Vec<usize> {
    filtered_ordered_node_indices(nodes, &[], by_delay, delay)
}

fn proxy_node_row(
    group_index: usize,
    node_index: usize,
    node: &NodeSnapshot,
    selected_name: &str,
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let selected = node.name == selected_name;
    div()
        .id(SharedString::from(format!(
            "proxy-node-{group_index}-{node_index}"
        )))
        // 卡片必须允许收缩，长名称只在内部省略，不能反过来撑大网格列。
        .min_w_0()
        .min_h(px(48.0))
        .px_3()
        .rounded_sm()
        .flex()
        .items_center()
        .gap_3()
        .cursor_pointer()
        .bg(if selected {
            palette.accent_soft
        } else {
            palette.surface
        })
        .border_1()
        .border_color(if selected {
            palette.accent
        } else {
            palette.border
        })
        .child(div().size_2().flex_none().rounded_full().bg(if selected {
            palette.success
        } else {
            palette.border
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "proxy-node-name-{group_index}-{node_index}"
                        )))
                        .truncate()
                        .text_sm()
                        .font_medium()
                        .text_color(palette.text)
                        .tooltip(node_name_tooltip(node.name.clone(), palette))
                        .child(node.name.clone()),
                )
                .child(
                    div()
                        .mt_1()
                        .truncate()
                        .text_xs()
                        .text_color(palette.muted)
                        .child(node.kind.to_lowercase()),
                ),
        )
        .children(node_delay_badge(app, node, palette, cx))
        .when(selected, |row| {
            row.child(icon(ICON_CIRCLE_CHECK, palette.success, 16.0))
        })
        .on_click(cx.listener(move |this, _, _, cx| this.select_node(group_index, node_index, cx)))
        .into_any_element()
}

/// 节点延迟徽标：测速中显示省略号，有结果按延迟分色，点击单独重测该节点。
/// 无数据时不渲染，保持未测速节点的行高稳定。
fn node_delay_badge(
    app: &PureClash,
    node: &NodeSnapshot,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> Option<AnyElement> {
    let testing = app.delay_testing.contains(&node.name);
    let (label, color) = if testing {
        (tr("proxy.testing"), palette.muted)
    } else {
        match app.node_delay(node) {
            None => return None,
            Some(None) => (tr("proxy.timeout"), rgb(0xd15b5b)),
            Some(Some(delay)) => {
                let label = SharedString::from(format!("{delay} ms"));
                // 常见面板配色：<200 优秀，<500 可用，更高偏红提示。
                let color = if delay < 200 {
                    palette.success
                } else if delay < 500 {
                    palette.text
                } else {
                    rgb(0xd15b5b)
                };
                (label, color)
            }
        }
    };
    let node_name = node.name.clone();
    Some(
        div()
            .id(SharedString::from(format!("proxy-delay-{}", node.name)))
            .px_2()
            .py(px(2.0))
            .rounded_sm()
            .flex_none()
            // 中英文测速状态均保持单行，不因名称变长而换行挤高卡片。
            .whitespace_nowrap()
            .cursor_pointer()
            .bg(palette.surface_alt)
            .text_xs()
            .text_color(color)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                // 点击徽标只重测该节点，不触发整行的节点选择。
                cx.stop_propagation();
                this.test_node_delay(node_name.clone(), cx);
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy_group(name: &str, node_count: usize) -> GroupSnapshot {
        GroupSnapshot {
            name: name.to_string(),
            now: String::new(),
            selectable: true,
            nodes: (0..node_count)
                .map(|index| NodeSnapshot {
                    name: format!("节点{index}"),
                    kind: "vless".into(),
                    delay: None,
                })
                .collect(),
        }
    }

    #[test]
    fn search_filter_matches_name_and_protocol_preserving_indices_and_delay_order() {
        let nodes = vec![
            NodeSnapshot {
                name: "🇭🇰 香港 01 | IEPL".into(),
                kind: "Vless".into(),
                delay: Some(45),
            },
            NodeSnapshot {
                name: "🇯🇵 日本 02 | 东京".into(),
                kind: "Trojan".into(),
                delay: Some(120),
            },
            NodeSnapshot {
                name: "🇯🇵 日本 01 | 大阪".into(),
                kind: "Vless".into(),
                delay: Some(60),
            },
            NodeSnapshot {
                name: "🇺🇸 美国 GPT".into(),
                kind: "Hysteria2".into(),
                delay: None,
            },
        ];

        // 空白搜索返回全部节点原序。
        let empty = parse_proxy_search_tokens("   ");
        assert_eq!(
            filtered_ordered_node_indices(&nodes, &empty, false, |node| node.delay),
            [0, 1, 2, 3]
        );

        // 单关键词匹配中文名称并结合延迟升序，仍保留原下标（日本 01 在下标 2，日本 02 在下标 1）。
        let jp = parse_proxy_search_tokens("日本");
        assert_eq!(
            filtered_ordered_node_indices(&nodes, &jp, true, |node| node.delay),
            [2, 1]
        );

        // 多关键词 AND 组合：同时跨节点名称与协议类型大小写不敏感匹配。
        let multi = parse_proxy_search_tokens("VLESS 日本");
        assert_eq!(
            filtered_ordered_node_indices(&nodes, &multi, false, |node| node.delay),
            [2]
        );

        let ascii = parse_proxy_search_tokens("gpt hysteria2");
        assert_eq!(
            filtered_ordered_node_indices(&nodes, &ascii, true, |node| node.delay),
            [3]
        );

        let none = parse_proxy_search_tokens("新加坡");
        assert!(filtered_ordered_node_indices(&nodes, &none, false, |node| node.delay).is_empty());
    }

    #[test]
    fn delay_sort_preserves_node_identity_and_default_order() {
        let mut group = proxy_group("测试", 6);
        for (node, delay) in
            group
                .nodes
                .iter_mut()
                .zip([None, Some(200), Some(50), Some(0), Some(50), Some(10)])
        {
            node.delay = delay;
        }
        let sorted = ordered_node_indices(&group.nodes, true, |node| node.delay);
        assert_eq!(sorted, [5, 2, 4, 1, 0, 3]);
        // 分页在排序之后截取，点击仍使用原始下标，不能把第一张卡误当成节点0。
        assert_eq!(group.nodes[sorted[0]].name, "节点5");
        assert_eq!(&sorted[..3], &[5, 2, 4]);
        assert_eq!(
            ordered_node_indices(&group.nodes, false, |_| None),
            [0, 1, 2, 3, 4, 5]
        );
        // 最新测速失败应覆盖历史快值，原本最快的节点随结果变化移到末尾。
        assert_eq!(
            ordered_node_indices(&group.nodes, true, |node| {
                if node.name == "节点5" {
                    None
                } else {
                    node.delay
                }
            }),
            [2, 4, 1, 0, 3, 5]
        );
    }

    #[test]

    fn groups_follow_config_order_with_global_first() {
        let mut groups = vec![
            proxy_group("美国", 2),
            proxy_group("GLOBAL", 3),
            proxy_group("自动选择", 1),
            proxy_group("香港", 2),
        ];
        let order = vec![
            "香港".to_string(),
            "美国".to_string(),
            "自动选择".to_string(),
        ];
        order_groups(&mut groups, &order);

        let names: Vec<&str> = groups.iter().map(|group| group.name.as_str()).collect();
        // GLOBAL 置顶，其余严格按配置定义顺序。
        assert_eq!(names, vec!["GLOBAL", "香港", "美国", "自动选择"]);

        // 顺序表缺失（解析失败兜底）时保持快照原序，只是 GLOBAL 仍在首位。
        let mut fallback = vec![proxy_group("美国", 1), proxy_group("GLOBAL", 1)];
        order_groups(&mut fallback, &[]);
        let names: Vec<&str> = fallback.iter().map(|group| group.name.as_str()).collect();
        assert_eq!(names, vec!["GLOBAL", "美国"]);
    }

    #[test]
    fn oversized_group_defaults_collapsed() {
        let groups = vec![proxy_group("大分组", 200), proxy_group("小分组", 5)];
        assert!(!group_auto_expanded(&groups, "大分组"));
        assert!(group_auto_expanded(&groups, "小分组"));
        // 不在列表中的组名按折叠处理。
        assert!(!group_auto_expanded(&groups, "未知分组"));
    }

    #[test]
    fn auto_expand_stops_at_node_budget() {
        // 8 个 20 节点的组，预算 120 只够前 6 个自动展开。
        let groups: Vec<GroupSnapshot> = (0..8)
            .map(|index| proxy_group(&format!("g{index}"), 20))
            .collect();
        assert!(group_auto_expanded(&groups, "g0"));
        assert!(group_auto_expanded(&groups, "g5"));
        assert!(!group_auto_expanded(&groups, "g6"));
        assert!(!group_auto_expanded(&groups, "g7"));
    }
}
