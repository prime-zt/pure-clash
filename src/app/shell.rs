//! 应用级生命周期外壳：持有长期业务实体、托盘和可重建的主窗口句柄。
//!
//! GPUI 事件循环使用 `QuitMode::Explicit` 后，最后一个窗口关闭不会结束进程。
//! 本模块负责在零窗口状态下继续持有业务状态，并统一处理托盘、第二实例和
//! macOS Dock 的重新打开请求。

use gpui::{
    App, Context, Entity, Global, Subscription, WindowHandle, WindowId, prelude::*, px, size,
};
#[cfg(target_os = "windows")]
use gpui::{WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions};

#[cfg(any(target_os = "windows", target_os = "linux"))]
use crate::platform::{SystemTray, TrayAction, show_main_window};
#[cfg(target_os = "windows")]
use crate::platform::{
    TrayRect, compute_tray_popover_placement, cursor_in_popover_or_tray, cursor_in_tray_rect,
    position_popup_window,
};

use super::PureClash;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use super::TrayTexts;
#[cfg(target_os = "windows")]
use super::{
    Page,
    tray_popover::{POPOVER_HEIGHT, POPOVER_SHADOW_PADDING, POPOVER_WIDTH, TrayPopover},
};

/// Windows 托盘悬浮触发延迟，防止鼠标快速划过图标时频繁闪出弹窗。
#[cfg(target_os = "windows")]
const TRAY_HOVER_SHOW_DELAY: std::time::Duration = std::time::Duration::from_millis(180);
/// 鼠标离开悬浮卡片与托盘图标后的宽限时长，留出跨缝隙移入卡片的操作缓冲。
#[cfg(target_os = "windows")]
const TRAY_HOVER_HIDE_GRACE: std::time::Duration = std::time::Duration::from_millis(320);
/// 悬浮卡片打开期间的鼠标位置轮询间隔；弹窗关闭后立即停止，零后台开销。
#[cfg(target_os = "windows")]
const TRAY_HOVER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(80);

/// 存入 GPUI 全局状态的应用外壳句柄，保证零窗口期间外壳和业务实体仍然存活。
struct AppShellGlobal(Entity<AppShell>);

impl Global for AppShellGlobal {}

/// 与进程同生命周期的应用外壳；窗口句柄为空时代表当前处于零窗口状态。
pub(crate) struct AppShell {
    runtime: Entity<PureClash>,
    main_window: Option<WindowHandle<PureClash>>,
    /// 异步创建主窗口是否在途；以布尔状态配合 detach 任务接收结果，避免丢弃外层 Task 时漏掉窗口销毁。
    main_window_opening: bool,
    /// 标记应用已进入退出流程，拦截在途异步建窗回调重新挂载或激活主窗口。
    quitting: bool,
    #[cfg(target_os = "windows")]
    tray_popover: Option<WindowHandle<TrayPopover>>,
    /// 异步创建托盘悬浮卡片是否在途；配合 `tray_watch_generation` 确保已收起时的窗口必定销毁。
    #[cfg(target_os = "windows")]
    tray_popover_opening: bool,
    #[cfg(target_os = "windows")]
    tray_hover_active: bool,
    #[cfg(target_os = "windows")]
    tray_show_generation: u64,
    #[cfg(target_os = "windows")]
    tray_watch_generation: u64,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    system_tray: Option<SystemTray>,
    /// 缓存上次下发给系统托盘的文案；避免每秒连接轮询触发无意义的 D-Bus / Win32 刷新。
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    last_tray_texts: Option<TrayTexts>,
    /// 观察业务状态刷新托盘；必须持有订阅，否则离开构造函数后监听会失效。
    _runtime_observer: Subscription,
    /// 窗口销毁后清空句柄；按 WindowId 匹配，避免旧窗口事件影响新窗口。
    _window_closed_observer: Subscription,
}

impl AppShell {
    /// 创建并注册应用外壳。业务实体只初始化一次，窗口重建不会重复启动内核或轮询。
    pub(crate) fn install(runtime: Entity<PureClash>, cx: &mut App) -> Entity<Self> {
        let shell = cx.new(|cx| {
            let runtime_observer = cx.observe(&runtime, |this: &mut AppShell, _, cx| {
                this.refresh_tray_texts(cx);
            });
            let shell = cx.weak_entity();
            let window_closed_observer = cx.on_window_closed(move |cx, window_id| {
                // `remove_window()` 会同步触发关闭回调；延迟到当前 update 结束后再更新
                // AppShell，避免在 AppShell 自身 update 中关闭弹窗时触发重入 panic。
                let shell = shell.clone();
                cx.defer(move |cx| {
                    let _ = shell.update(cx, |this, _| this.on_window_closed(window_id));
                });
            });

            Self {
                runtime,
                main_window: None,
                main_window_opening: false,
                quitting: false,
                #[cfg(target_os = "windows")]
                tray_popover: None,
                #[cfg(target_os = "windows")]
                tray_popover_opening: false,
                #[cfg(target_os = "windows")]
                tray_hover_active: false,
                #[cfg(target_os = "windows")]
                tray_show_generation: 0,
                #[cfg(target_os = "windows")]
                tray_watch_generation: 0,
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                system_tray: None,
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                last_tray_texts: None,
                _runtime_observer: runtime_observer,
                _window_closed_observer: window_closed_observer,
            }
        });
        cx.set_global(AppShellGlobal(shell.clone()));
        shell
    }

    /// 从 GPUI 全局状态处理 macOS Dock reopen 等没有直接持有外壳句柄的入口。
    pub(crate) fn open_global(cx: &mut App) {
        let shell = cx
            .try_global::<AppShellGlobal>()
            .map(|global| global.0.clone());
        if let Some(shell) = shell {
            let _ = shell.update(cx, |this, cx| this.open_or_focus_main_window(cx));
        }
    }

    /// 经统一退出路径安全结束应用（恢复系统代理并回收内核），供安装更新前退出使用。
    pub(crate) fn quit_global(cx: &mut App) {
        let shell = cx
            .try_global::<AppShellGlobal>()
            .map(|global| global.0.clone());
        if let Some(shell) = shell {
            let _ = shell.update(cx, |this, cx| this.request_quit(cx));
        } else {
            cx.quit();
        }
    }

    /// 初始化应用外壳。登录自启只安装托盘；交互启动同时创建主窗口。
    pub(crate) fn start(&mut self, show_window: bool, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let tray_ready = self.install_system_tray(cx);

        if show_window {
            self.open_or_focus_main_window(cx);
        }

        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if !show_window && !tray_ready {
            // 零窗口模式若没有托盘将无法恢复或退出，立即清理业务资源并结束进程。
            log_error!("tray", "后台模式托盘初始化失败，清理内核并退出");
            self.request_quit(cx);
        }
    }

    /// 已有窗口时恢复并激活；窗口已销毁时把同一个长期业务实体挂到新窗口。
    pub(crate) fn open_or_focus_main_window(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }

        #[cfg(target_os = "windows")]
        self.close_tray_popover(cx);

        if let Some(window_handle) = self.main_window
            && window_handle
                .update(cx, |_, window, _| {
                    #[cfg(any(target_os = "windows", target_os = "linux"))]
                    show_main_window(window);

                    #[cfg(target_os = "macos")]
                    window.activate_window();
                })
                .is_ok()
        {
            let _ = self
                .runtime
                .update(cx, |runtime, _| runtime.allow_interactive_elevation());
            return;
        }

        if self.main_window_opening {
            // 已有异步建窗请求在途，避免连续点击托盘或二次唤起创建重复主窗口。
            return;
        }

        self.main_window = None;
        self.main_window_opening = true;
        let bounds = gpui::Bounds::centered(None, size(px(1080.0), px(700.0)), cx);
        let runtime = self.runtime.clone();
        let opening = cx.open_window(
            crate::platform::main_window_options(bounds),
            move |window, _| {
                window.set_window_title("Pure Clash");
                runtime
            },
        );
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |this, cx| {
                this.main_window_opening = false;
                match result {
                    Ok(window_handle) => {
                        if this.quitting {
                            // 退出期间若异步建窗刚好完成，立即销毁且不再激活或检查更新。
                            cx.defer(move |cx| {
                                let _ = window_handle.update(cx, |_, window, _| {
                                    window.remove_window();
                                });
                            });
                            return;
                        }
                        this.main_window = Some(window_handle);
                        cx.activate(true);
                        // Linux 登录自启不弹 polkit；用户明确打开窗口后，后续启用 TUN
                        // 才允许走交互授权。内核启动本身不会等待窗口。
                        let _ = this.runtime.update(cx, |runtime, cx| {
                            runtime.allow_interactive_elevation();
                            runtime.check_startup_updates(cx);
                        });
                    }
                    Err(error) => log_error!("app", "无法创建 Pure Clash 主窗口：{error:#}"),
                }
            });
        })
        .detach();
    }

    /// 托盘悬浮卡片快捷跳转至主窗口指定页面并收起悬浮窗。
    #[cfg(target_os = "windows")]
    pub(super) fn open_page_in_main_window(&mut self, page: Page, cx: &mut Context<Self>) {
        let _ = self
            .runtime
            .update(cx, |runtime, cx| runtime.navigate_to(page, cx));
        self.open_or_focus_main_window(cx);
    }

    /// 关闭事件只清除当前窗口句柄；业务实体、托盘和 GPUI 事件循环继续存活。
    fn on_window_closed(&mut self, window_id: WindowId) {
        if self
            .main_window
            .is_some_and(|handle| handle.window_id() == window_id)
        {
            self.main_window = None;
        }
        #[cfg(target_os = "windows")]
        if self
            .tray_popover
            .is_some_and(|handle| handle.window_id() == window_id)
        {
            self.tray_popover = None;
            self.tray_watch_generation = self.tray_watch_generation.wrapping_add(1);
        }
    }

    /// 托盘“退出”的唯一真实退出路径：先恢复系统状态并回收内核，再结束 GPUI。
    fn request_quit(&mut self, cx: &mut App) {
        self.quitting = true;
        #[cfg(target_os = "windows")]
        self.close_tray_popover(cx);
        let _ = self.runtime.update(cx, |runtime, _| runtime.shutdown());
        cx.quit();
    }

    #[cfg(target_os = "windows")]
    fn on_tray_hover_enter(&mut self, rect: TrayRect, cx: &mut Context<Self>) {
        if self.quitting
            || self.tray_popover.is_some()
            || self.tray_popover_opening
            || self.tray_hover_active
        {
            // 退出中、已处于悬停延时、异步建窗中或悬浮卡片已打开，忽略连续的 Move 通知。
            return;
        }
        self.tray_hover_active = true;
        self.tray_show_generation = self.tray_show_generation.wrapping_add(1);
        let generation = self.tray_show_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TRAY_HOVER_SHOW_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if !this.quitting
                    && this.tray_show_generation == generation
                    && this.tray_hover_active
                    && this.tray_popover.is_none()
                    && !this.tray_popover_opening
                {
                    // 弹出前用 Win32 GetCursorPos 二次确认指针仍在图标上，防止快速划过弹出幽灵窗。
                    if cursor_in_tray_rect(rect) {
                        this.open_tray_popover(rect, cx);
                    } else {
                        this.tray_hover_active = false;
                    }
                }
            });
        })
        .detach();
    }

    #[cfg(target_os = "windows")]
    fn on_tray_hover_leave(&mut self) {
        self.tray_hover_active = false;
        self.tray_show_generation = self.tray_show_generation.wrapping_add(1);
    }

    #[cfg(target_os = "windows")]
    fn open_tray_popover(&mut self, rect: TrayRect, cx: &mut Context<Self>) {
        let placement = compute_tray_popover_placement(
            rect,
            POPOVER_WIDTH,
            POPOVER_HEIGHT,
            POPOVER_SHADOW_PADDING,
            &cx.displays(),
        );
        let runtime = self.runtime.clone();
        let shell = cx.weak_entity();
        let options = WindowOptions {
            kind: WindowKind::PopUp,
            focus: false,
            show: true,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            titlebar: None,
            // Windows 11 DWM 原生为 PopUp 绘制圆角边框与阴影；使用不透明填充可避免双层边框。
            window_background: WindowBackgroundAppearance::Opaque,
            display_id: placement.display_id,
            window_bounds: Some(WindowBounds::Windowed(placement.logical_bounds)),
            ..Default::default()
        };
        let watch_generation = self.tray_watch_generation;
        self.tray_popover_opening = true;
        let opening = cx.open_window(options, move |window, cx| {
            position_popup_window(window, placement.physical_x, placement.physical_y);
            cx.new(|cx| TrayPopover::new(runtime, shell, cx))
        });
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |this, cx| {
                this.tray_popover_opening = false;
                match result {
                    Ok(window_handle) => {
                        if this.quitting || this.tray_watch_generation != watch_generation {
                            // 异步建窗期间已被右键菜单/主窗口激活/退出显式收起，立即销毁。
                            cx.defer(move |cx| {
                                let _ = window_handle.update(cx, |_, window, _| {
                                    window.remove_window();
                                });
                            });
                            return;
                        }
                        this.tray_popover = Some(window_handle);
                        this.start_tray_popover_watch(rect, cx);
                    }
                    Err(error) => {
                        this.tray_hover_active = false;
                        log_warn!("tray", "无法创建托盘悬浮卡片：{error:#}");
                    }
                }
            });
        })
        .detach();
    }

    /// 悬浮卡片打开期间定时检查指针是否已离开图标与卡片区域；移开超过宽限期即销毁弹窗。
    #[cfg(target_os = "windows")]
    fn start_tray_popover_watch(&mut self, rect: TrayRect, cx: &mut Context<Self>) {
        self.tray_watch_generation = self.tray_watch_generation.wrapping_add(1);
        let generation = self.tray_watch_generation;
        cx.spawn(async move |this, cx| {
            let mut outside_since: Option<std::time::Instant> = None;
            loop {
                cx.background_executor()
                    .timer(TRAY_HOVER_POLL_INTERVAL)
                    .await;
                let keep_watching = this
                    .update(cx, |this, cx| {
                        if this.tray_watch_generation != generation {
                            return false;
                        }
                        let Some(handle) = this.tray_popover else {
                            return false;
                        };
                        let inside = handle
                            .update(cx, |_, window, _| cursor_in_popover_or_tray(window, rect))
                            .unwrap_or(false);
                        if inside {
                            outside_since = None;
                            true
                        } else {
                            let since = *outside_since.get_or_insert_with(std::time::Instant::now);
                            if since.elapsed() >= TRAY_HOVER_HIDE_GRACE {
                                this.close_tray_popover(cx);
                                false
                            } else {
                                true
                            }
                        }
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
            }
        })
        .detach();
    }

    /// 销毁当前托盘悬浮卡片并终止待执行定时任务，保持后台低内存占用。
    #[cfg(target_os = "windows")]
    pub(super) fn close_tray_popover(&mut self, cx: &mut App) {
        self.tray_hover_active = false;
        self.tray_show_generation = self.tray_show_generation.wrapping_add(1);
        // 递增代次使在途异步建窗回调识别为过期并自动销毁，不能提前清空 `tray_popover_opening`。
        self.tray_watch_generation = self.tray_watch_generation.wrapping_add(1);
        if let Some(handle) = self.tray_popover.take() {
            // 延迟销毁窗口，避免 `remove_window()` 同步触发 `on_window_closed` 重入 AppShell。
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn install_system_tray(&mut self, cx: &mut Context<Self>) -> bool {
        let (system_tray, actions) = match SystemTray::new() {
            Ok(result) => result,
            Err(error) => {
                log_error!("tray", "初始化系统托盘失败：{error:#}");
                return false;
            }
        };
        self.system_tray = Some(system_tray);
        self.refresh_tray_texts(cx);

        cx.spawn(async move |this, cx| {
            while let Ok(action) = actions.recv().await {
                let result = this.update(cx, |this, cx| match action {
                    TrayAction::OpenMainWindow => {
                        log_debug!("tray", "托盘请求打开主窗口");
                        this.open_or_focus_main_window(cx)
                    }
                    TrayAction::Quit => {
                        log_info!("tray", "托盘请求退出应用");
                        this.request_quit(cx)
                    }
                    #[cfg(target_os = "windows")]
                    TrayAction::HoverEnter(rect) => this.on_tray_hover_enter(rect, cx),
                    #[cfg(target_os = "windows")]
                    TrayAction::HoverLeave => this.on_tray_hover_leave(),
                    #[cfg(target_os = "windows")]
                    TrayAction::DismissPopover => this.close_tray_popover(cx),
                });
                if result.is_err() || action == TrayAction::Quit {
                    break;
                }
            }
        })
        .detach();
        true
    }

    /// 业务实体在有无窗口时都会发出通知；仅当托盘文案实际变化时才刷新系统托盘。
    fn refresh_tray_texts(&mut self, cx: &App) {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if let Some(system_tray) = &self.system_tray {
            let texts = self.runtime.read(cx).tray_texts();
            if self.last_tray_texts.as_ref() == Some(&texts) {
                return;
            }
            if let Err(error) = system_tray.set_tooltip(&texts.tooltip) {
                log_warn!("tray", "更新托盘状态失败：{error:#}");
            }
            system_tray.set_menu_texts(&texts.open, &texts.quit);
            self.last_tray_texts = Some(texts);
        }

        #[cfg(target_os = "macos")]
        let _ = cx;
    }
}
