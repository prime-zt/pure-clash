//! 连接页：controller 实时连接列表、搜索筛选、表头排序、会话累计流量与连接关闭操作。

use std::cmp::Ordering;

use gpui::{AnyElement, Context, SharedString, Styled, div, px};
use rust_i18n::t;

use super::overview::integration_error_banner;
use super::*;
use crate::assets::{ICON_MESSAGE, ICON_SEARCH, ICON_WINDOW_CLOSE};
use crate::mihomo::controller::ConnectionItem;
use crate::theme::{FontWeightExt, Palette};

/// 连接页支持点击表头排序的六列。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConnectionSortColumn {
    Process,
    Target,
    Chain,
    Rule,
    Download,
    Upload,
}

impl ConnectionSortColumn {
    /// 点击未激活列时的默认排序方向：流量列优先降序看大流量，文本列优先升序浏览。
    fn default_direction(self) -> SortDirection {
        match self {
            Self::Download | Self::Upload => SortDirection::Desc,
            Self::Process | Self::Target | Self::Chain | Self::Rule => SortDirection::Asc,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    fn flipped(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }

    fn indicator(self) -> &'static str {
        match self {
            Self::Asc => "↑",
            Self::Desc => "↓",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ConnectionSort {
    pub(super) column: ConnectionSortColumn,
    pub(super) direction: SortDirection,
}

impl Default for ConnectionSort {
    /// 默认按下载流量从高到低排序，打开连接页即可一眼定位高流量连接。
    fn default() -> Self {
        Self {
            column: ConnectionSortColumn::Download,
            direction: SortDirection::Desc,
        }
    }
}

impl ConnectionSort {
    /// 表头点击三态循环：未选中 -> 列默认方向 -> 反向 -> 恢复默认建立时间倒序（`None`）。
    pub(super) fn toggled(current: Option<Self>, column: ConnectionSortColumn) -> Option<Self> {
        let default = column.default_direction();
        match current {
            Some(sort) if sort.column == column && sort.direction == default => Some(Self {
                column,
                direction: default.flipped(),
            }),
            Some(sort) if sort.column == column => None,
            _ => Some(Self {
                column,
                direction: default,
            }),
        }
    }
}

enum SortKey {
    Bytes(u64),
    Text(Option<String>),
}

/// 按搜索关键词模糊筛选（进程、目标、节点名称三列）并按表头选定列排序；
/// 无排序时保持建立时间倒序（最新连接在前），同值条目亦保持最新在前防止轮询抖动。
pub(super) fn filter_and_sort_connections<'a>(
    connections: &'a [ConnectionItem],
    query: &str,
    sort: Option<ConnectionSort>,
) -> Vec<&'a ConnectionItem> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();

    let filtered: Vec<&'a ConnectionItem> = connections
        .iter()
        .rev()
        .filter(|connection| matches_connection_query(connection, &tokens))
        .collect();

    let Some(sort) = sort else {
        return filtered;
    };

    // 先按 O(N) 预计算排序键，避免 O(N log N) 比较阶段重复分配大小写转换字符串。
    let mut keyed: Vec<(&'a ConnectionItem, SortKey)> = filtered
        .into_iter()
        .map(|connection| (connection, sort_key_for(connection, sort.column)))
        .collect();
    keyed.sort_by(|(_, left), (_, right)| compare_sort_keys(left, right, sort.direction));
    keyed
        .into_iter()
        .map(|(connection, _)| connection)
        .collect()
}

/// 大小写不敏感模糊匹配：空格分隔的多关键词须全部命中进程、目标或出口节点名之一。
fn matches_connection_query(connection: &ConnectionItem, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let process = connection.metadata.process.to_lowercase();
    let target = if has_target(connection) {
        connection.target().to_lowercase()
    } else {
        String::new()
    };
    let node = connection.chain().to_lowercase();

    tokens
        .iter()
        .all(|token| process.contains(token) || target.contains(token) || node.contains(token))
}

fn has_target(connection: &ConnectionItem) -> bool {
    !connection.metadata.host.is_empty() || !connection.metadata.destination_ip.is_empty()
}

fn sort_key_for(connection: &ConnectionItem, column: ConnectionSortColumn) -> SortKey {
    match column {
        ConnectionSortColumn::Process => SortKey::Text(
            (!connection.metadata.process.is_empty())
                .then(|| connection.metadata.process.to_lowercase()),
        ),
        ConnectionSortColumn::Target => {
            SortKey::Text(has_target(connection).then(|| connection.target().to_lowercase()))
        }
        ConnectionSortColumn::Chain => SortKey::Text(Some(connection.chain().to_lowercase())),
        ConnectionSortColumn::Rule => SortKey::Text(
            (!connection.rule.is_empty()).then(|| connection.rule_label().to_lowercase()),
        ),
        ConnectionSortColumn::Download => SortKey::Bytes(connection.download),
        ConnectionSortColumn::Upload => SortKey::Bytes(connection.upload),
    }
}

fn compare_sort_keys(left: &SortKey, right: &SortKey, direction: SortDirection) -> Ordering {
    match (left, right) {
        (SortKey::Bytes(left), SortKey::Bytes(right)) => match direction {
            SortDirection::Asc => left.cmp(right),
            SortDirection::Desc => right.cmp(left),
        },
        // 缺失值（进程/目标/规则为空）无论升降序均置于末尾，确保有效条目始终在前。
        (SortKey::Text(None), SortKey::Text(None)) => Ordering::Equal,
        (SortKey::Text(None), SortKey::Text(Some(_))) => Ordering::Greater,
        (SortKey::Text(Some(_)), SortKey::Text(None)) => Ordering::Less,
        (SortKey::Text(Some(left)), SortKey::Text(Some(right))) => match direction {
            SortDirection::Asc => left.cmp(right),
            SortDirection::Desc => right.cmp(left),
        },
        _ => Ordering::Equal,
    }
}

pub(super) fn render_connections(
    app: &PureClash,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let query = app.connections_search.read(cx).content().to_owned();
    let has_query = !query.trim().is_empty();
    let filtered = filter_and_sort_connections(&app.connections, &query, app.connection_sort);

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
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .child(section_heading(
                            tr("connections.title"),
                            tr("connections.detail"),
                            ICON_MESSAGE,
                            palette,
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(div().text_xs().text_color(palette.muted).child(
                                    SharedString::from(format!(
                                        "{} ↓ {} · ↑ {}",
                                        tr("connections.total"),
                                        format_bytes(app.download_total),
                                        format_bytes(app.upload_total),
                                    )),
                                ))
                                .child(close_all_button(app, palette, cx)),
                        ),
                )
                .child(connections_toolbar(
                    app,
                    &query,
                    has_query,
                    filtered.len(),
                    app.connections.len(),
                    palette,
                    cx,
                ))
                .child(connections_header(app.connection_sort, palette, cx))
                .children(if app.connections.is_empty() {
                    vec![connections_empty(app, palette)]
                } else if filtered.is_empty() {
                    vec![connections_filter_empty(palette, cx)]
                } else {
                    // 先筛选再排序，超出上限的连接只渲染条数提示。
                    let mut rows: Vec<AnyElement> = filtered
                        .iter()
                        .take(CONNECTIONS_RENDER_LIMIT)
                        .map(|connection| connection_row(connection, palette, cx))
                        .collect();
                    let remaining = filtered.len().saturating_sub(rows.len());
                    if remaining > 0 {
                        rows.push(
                            div()
                                .h(px(36.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(palette.muted)
                                .child(
                                    t!("connections.more", count = remaining.to_string())
                                        .into_owned(),
                                )
                                .into_any_element(),
                        );
                    }
                    rows
                }),
        )
        .into_any_element()
}

fn connections_toolbar(
    app: &PureClash,
    query: &str,
    has_query: bool,
    matched_count: usize,
    total_count: usize,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let count_label = if total_count == 0 {
        None
    } else if has_query {
        Some(
            t!(
                "connections.count_filtered",
                matched = matched_count,
                total = total_count
            )
            .into_owned(),
        )
    } else {
        Some(t!("connections.count_total", count = total_count).into_owned())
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
                .bg(palette.surface_alt)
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
                        .child(app.connections_search.clone()),
                )
                .when(!query.is_empty(), |bar| {
                    bar.child(
                        div()
                            .id("connections-search-clear")
                            .size(px(20.0))
                            .rounded_sm()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|style| style.bg(palette.surface))
                            .child(icon(ICON_WINDOW_CLOSE, palette.muted, 11.0))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.clear_connections_search(cx)),
                            ),
                    )
                }),
        )
        .when_some(count_label, |bar, label| {
            bar.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(SharedString::from(label)),
            )
        })
        .into_any_element()
}

fn close_all_button(app: &PureClash, palette: Palette, cx: &mut Context<PureClash>) -> AnyElement {
    let available = app.mihomo_running() && !app.connections.is_empty();
    div()
        .id("connections-close-all")
        .px_3()
        .h(px(28.0))
        .rounded_sm()
        .flex()
        .items_center()
        .map(|button| {
            if available {
                button.cursor_pointer()
            } else {
                button.opacity(0.5)
            }
        })
        .bg(palette.surface_alt)
        .text_xs()
        .text_color(palette.muted)
        .child(tr("connections.close_all"))
        .on_click(cx.listener(|this, _, _, cx| {
            if this.mihomo_running() && !this.connections.is_empty() {
                this.close_all_connections(cx);
            }
        }))
        .into_any_element()
}

fn connections_header(
    current_sort: Option<ConnectionSort>,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    div()
        .mt_3()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .h(px(34.0))
        .bg(palette.surface_alt)
        .text_xs()
        .text_color(palette.muted)
        .child(
            sortable_header_cell(
                "connections-sort-process",
                tr("connections.process"),
                ConnectionSortColumn::Process,
                current_sort,
                palette,
                cx,
            )
            .w(px(110.0)),
        )
        .child(
            sortable_header_cell(
                "connections-sort-target",
                tr("connections.target"),
                ConnectionSortColumn::Target,
                current_sort,
                palette,
                cx,
            )
            .flex_1()
            .min_w_0(),
        )
        .child(
            sortable_header_cell(
                "connections-sort-chain",
                tr("connections.chain"),
                ConnectionSortColumn::Chain,
                current_sort,
                palette,
                cx,
            )
            .w(px(80.0)),
        )
        .child(
            sortable_header_cell(
                "connections-sort-rule",
                tr("connections.rule"),
                ConnectionSortColumn::Rule,
                current_sort,
                palette,
                cx,
            )
            .w(px(110.0)),
        )
        .child(
            sortable_header_cell(
                "connections-sort-download",
                tr("connections.download"),
                ConnectionSortColumn::Download,
                current_sort,
                palette,
                cx,
            )
            .w(px(76.0)),
        )
        .child(
            sortable_header_cell(
                "connections-sort-upload",
                tr("connections.upload"),
                ConnectionSortColumn::Upload,
                current_sort,
                palette,
                cx,
            )
            .w(px(76.0)),
        )
        .child(div().w(px(36.0)))
        .into_any_element()
}

fn sortable_header_cell(
    id: &'static str,
    label: SharedString,
    column: ConnectionSortColumn,
    current_sort: Option<ConnectionSort>,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> gpui::Stateful<gpui::Div> {
    let active_dir = current_sort
        .filter(|sort| sort.column == column)
        .map(|sort| sort.direction);
    let display = match active_dir {
        Some(direction) => SharedString::from(format!("{label} {}", direction.indicator())),
        None => label,
    };

    div()
        .id(id)
        .h_full()
        .flex()
        .items_center()
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|cell| {
            if active_dir.is_some() {
                cell.font_medium().text_color(palette.accent)
            } else {
                cell.hover(|style| style.text_color(palette.text))
            }
        })
        .child(display)
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_connection_sort(column, cx)))
}

/// 内核未运行或暂无连接时的引导空态。
fn connections_empty(app: &PureClash, palette: Palette) -> AnyElement {
    div()
        .py(px(36.0))
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(palette.text)
                .child(if app.mihomo_running() {
                    tr("connections.empty")
                } else {
                    tr("connections.empty_no_core")
                }),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(tr("connections.empty_hint")),
        )
        .into_any_element()
}

/// 存在活跃连接但当前搜索关键词无匹配时的空态，提供一键清空筛选入口。
fn connections_filter_empty(palette: Palette, cx: &mut Context<PureClash>) -> AnyElement {
    div()
        .py(px(36.0))
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_sm()
                .text_color(palette.text)
                .child(tr("connections.filter_empty")),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(tr("connections.filter_empty_hint")),
        )
        .child(
            div()
                .id("connections-empty-clear-filter")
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
                .child(tr("connections.clear_filter"))
                .on_click(cx.listener(|this, _, _, cx| this.clear_connections_search(cx))),
        )
        .into_any_element()
}

pub(super) fn connection_row(
    connection: &ConnectionItem,
    palette: Palette,
    cx: &mut Context<PureClash>,
) -> AnyElement {
    let process = if connection.metadata.process.is_empty() {
        "—".to_owned()
    } else {
        connection.metadata.process.clone()
    };
    div()
        .min_h(px(52.0))
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(palette.border)
        .text_xs()
        .child(
            div()
                .w(px(110.0))
                .text_color(palette.text)
                .text_ellipsis()
                .whitespace_nowrap()
                .child(process),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(palette.text)
                .text_ellipsis()
                .whitespace_nowrap()
                .child(SharedString::from(connection.target())),
        )
        .child(
            div()
                .w(px(80.0))
                .text_ellipsis()
                .whitespace_nowrap()
                .text_color(palette.muted)
                .child(SharedString::from(connection.chain().to_owned())),
        )
        .child(
            div()
                .w(px(110.0))
                .text_ellipsis()
                .whitespace_nowrap()
                .text_color(palette.muted)
                .child(SharedString::from(connection.rule_label())),
        )
        .child(
            div()
                .w(px(76.0))
                .text_color(palette.muted)
                .child(SharedString::from(format_bytes(connection.download))),
        )
        .child(
            div()
                .w(px(76.0))
                .text_color(palette.muted)
                .child(SharedString::from(format_bytes(connection.upload))),
        )
        .child({
            let id = connection.id.clone();
            div()
                .id(SharedString::from(format!(
                    "connection-close-{}",
                    connection.id
                )))
                .w(px(36.0))
                .flex()
                .justify_center()
                .cursor_pointer()
                .child(icon(ICON_WINDOW_CLOSE, palette.muted, 13.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_connection(id.clone(), cx);
                }))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mihomo::controller::ConnectionMetadata;

    fn sample_connection(
        id: &str,
        process: &str,
        host: &str,
        ip: &str,
        port: &str,
        chains: &[&str],
        rule: &str,
        download: u64,
        upload: u64,
    ) -> ConnectionItem {
        ConnectionItem {
            id: id.into(),
            upload,
            download,
            chains: chains.iter().map(|s| (*s).to_owned()).collect(),
            rule: rule.into(),
            rule_payload: String::new(),
            metadata: ConnectionMetadata {
                host: host.into(),
                destination_ip: ip.into(),
                destination_port: port.into(),
                process: process.into(),
            },
        }
    }

    #[test]
    fn sort_toggle_cycles_default_opposite_and_reset() {
        // 初始默认选中下载列从高到低排序。
        assert_eq!(
            ConnectionSort::default(),
            ConnectionSort {
                column: ConnectionSortColumn::Download,
                direction: SortDirection::Desc
            }
        );

        // 流量列默认降序 -> 升序 -> 恢复时间倒序。
        let s1 = ConnectionSort::toggled(None, ConnectionSortColumn::Download);
        assert_eq!(
            s1,
            Some(ConnectionSort {
                column: ConnectionSortColumn::Download,
                direction: SortDirection::Desc
            })
        );
        let s2 = ConnectionSort::toggled(s1, ConnectionSortColumn::Download);
        assert_eq!(
            s2,
            Some(ConnectionSort {
                column: ConnectionSortColumn::Download,
                direction: SortDirection::Asc
            })
        );
        assert_eq!(
            ConnectionSort::toggled(s2, ConnectionSortColumn::Download),
            None
        );

        // 文本列默认升序 -> 降序 -> 恢复默认；切到其他列立即采用新列默认方向。
        let p1 = ConnectionSort::toggled(s1, ConnectionSortColumn::Process);
        assert_eq!(
            p1,
            Some(ConnectionSort {
                column: ConnectionSortColumn::Process,
                direction: SortDirection::Asc
            })
        );
        let p2 = ConnectionSort::toggled(p1, ConnectionSortColumn::Process);
        assert_eq!(
            p2,
            Some(ConnectionSort {
                column: ConnectionSortColumn::Process,
                direction: SortDirection::Desc
            })
        );
        assert_eq!(
            ConnectionSort::toggled(p2, ConnectionSortColumn::Process),
            None
        );
    }

    #[test]
    fn filter_fuzzy_matches_process_target_and_node_only() {
        let items = vec![
            sample_connection(
                "1",
                "chrome.exe",
                "api.github.com",
                "",
                "443",
                &["1-德国Vless", "PROXY"],
                "DomainSuffix",
                100,
                50,
            ),
            sample_connection("2", "Code.exe", "", "1.1.1.1", "53", &[], "Match", 200, 80),
            sample_connection(
                "3",
                "",
                "example.com",
                "",
                "80",
                &["HK-Trojan"],
                "RuleOnlyKeyword",
                300,
                90,
            ),
        ];

        let ids = |q: &str| -> Vec<&str> {
            filter_and_sort_connections(&items, q, None)
                .into_iter()
                .map(|c| c.id.as_str())
                .collect()
        };

        // 默认无搜索保持最新连接在前（倒序）。
        assert_eq!(ids("   "), vec!["3", "2", "1"]);
        // 大小写不敏感匹配进程、目标域名/IP/端口、出口节点名（含空链路回退 DIRECT）。
        assert_eq!(ids("CHROME"), vec!["1"]);
        assert_eq!(ids("github"), vec!["1"]);
        assert_eq!(ids("1.1.1.1"), vec!["2"]);
        assert_eq!(ids("德国"), vec!["1"]);
        assert_eq!(ids("trojan"), vec!["3"]);
        assert_eq!(ids("direct"), vec!["2"]);
        // 多关键词按空格拆分且全部命中三列之一。
        assert_eq!(ids("chrome vless 443"), vec!["1"]);
        assert_eq!(ids("chrome trojan"), Vec::<&str>::new());
        // 规则列不参与这三列搜索筛选。
        assert_eq!(ids("RuleOnlyKeyword"), Vec::<&str>::new());
    }

    #[test]
    fn sort_orders_numeric_and_text_columns_with_empty_values_last() {
        let items = vec![
            sample_connection(
                "old-zero",
                "",
                "b.example.com",
                "",
                "443",
                &["NodeB"],
                "",
                20,
                10,
            ),
            sample_connection(
                "mid",
                "zeta.exe",
                "a.example.com",
                "",
                "443",
                &["NodeA"],
                "Match",
                100,
                50,
            ),
            sample_connection(
                "new-tie",
                "Alpha.exe",
                "c.example.com",
                "",
                "443",
                &["NodeA"],
                "DomainSuffix",
                20,
                5,
            ),
        ];

        let sort_ids = |column, direction| -> Vec<&str> {
            filter_and_sort_connections(&items, "", Some(ConnectionSort { column, direction }))
                .into_iter()
                .map(|c| c.id.as_str())
                .collect()
        };

        // 数值按字节大小排序（100 > 20），同值保持最新在前（new-tie 在 old-zero 前）。
        assert_eq!(
            sort_ids(ConnectionSortColumn::Download, SortDirection::Desc),
            vec!["mid", "new-tie", "old-zero"]
        );
        assert_eq!(
            sort_ids(ConnectionSortColumn::Download, SortDirection::Asc),
            vec!["new-tie", "old-zero", "mid"]
        );
        assert_eq!(
            sort_ids(ConnectionSortColumn::Upload, SortDirection::Desc),
            vec!["mid", "old-zero", "new-tie"]
        );

        // 文本列大小写不敏感排序，空进程始终排在末尾。
        assert_eq!(
            sort_ids(ConnectionSortColumn::Process, SortDirection::Asc),
            vec!["new-tie", "mid", "old-zero"]
        );
        assert_eq!(
            sort_ids(ConnectionSortColumn::Process, SortDirection::Desc),
            vec!["mid", "new-tie", "old-zero"]
        );
        assert_eq!(
            sort_ids(ConnectionSortColumn::Chain, SortDirection::Asc),
            vec!["new-tie", "mid", "old-zero"]
        );
        assert_eq!(
            sort_ids(ConnectionSortColumn::Rule, SortDirection::Asc),
            vec!["new-tie", "mid", "old-zero"]
        );
    }
}
