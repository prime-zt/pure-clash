use anyhow::{Context, Result};
use async_channel::{Receiver, Sender, unbounded};
use rust_i18n::t;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};

use crate::platform::tray::{TrayAction, TrayRect};

const TRAY_ID: &str = "pure-clash-main";
const APP_ICON_RESOURCE_ID: u16 = 1;
const MENU_OPEN_ID: &str = "pure-clash-menu-open";
const MENU_QUIT_ID: &str = "pure-clash-menu-quit";

/// Windows 系统托盘资源；实例存活期间托盘图标保持可见，释放时自动移除。
pub(crate) struct SystemTray {
    icon: TrayIcon,
    open_item: MenuItem,
    quit_item: MenuItem,
}

impl SystemTray {
    /// 创建托盘图标和右键菜单，并返回操作接收端；接收端必须在 GPUI 主线程持续消费。
    pub(crate) fn new() -> Result<(Self, Receiver<TrayAction>)> {
        let (action_sender, action_receiver) = unbounded();
        install_tray_icon_event_handler(action_sender.clone());
        install_menu_event_handler(action_sender);

        // 资源 ID 1 与 build.rs、GPUI Windows 窗口图标使用同一份多分辨率 ICO。
        let icon = Icon::from_resource(APP_ICON_RESOURCE_ID, Some((32, 32)))
            .context("无法从 Pure Clash 可执行文件读取托盘图标")?;
        let open_item = MenuItem::with_id(MENU_OPEN_ID, t!("tray.menu_open"), true, None);
        let quit_item = MenuItem::with_id(MENU_QUIT_ID, t!("tray.menu_quit"), true, None);
        let menu = Menu::new();
        menu.append_items(&[&open_item, &quit_item])
            .context("无法创建 Pure Clash 托盘右键菜单")?;

        // Windows 由自绘悬浮卡片展示实时状态，不设置系统原生 tooltip，
        // 避免系统灰色提示气泡叠加并遮挡悬浮卡片底部按钮。
        let icon = TrayIconBuilder::new()
            .with_id(TRAY_ID)
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .context("无法创建 Pure Clash 系统托盘图标")?;

        Ok((
            Self {
                icon,
                open_item,
                quit_item,
            },
            action_receiver,
        ))
    }

    /// Windows 由自定义悬浮卡片替代系统原生 tooltip；保留同名接口与 Linux 平台对齐。
    pub(crate) fn set_tooltip(&self, _tooltip: &str) -> Result<()> {
        let _ = &self.icon;
        Ok(())
    }

    /// 语言切换后同步更新右键菜单文案。
    pub(crate) fn set_menu_texts(&self, open_text: &str, quit_text: &str) {
        self.open_item.set_text(open_text);
        self.quit_item.set_text(quit_text);
    }
}

fn install_tray_icon_event_handler(action_sender: Sender<TrayAction>) {
    // tray-icon 的回调来自 Win32 消息处理流程，先写入通道，再由 GPUI 主线程操作窗口。
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if event.id() != TRAY_ID {
            return;
        }

        let action = match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => Some(TrayAction::OpenMainWindow),
            // 右键按下时先收起悬浮卡片，避免与随后弹出的原生右键菜单重叠。
            TrayIconEvent::Click {
                button: MouseButton::Right,
                button_state: MouseButtonState::Down,
                ..
            } => Some(TrayAction::DismissPopover),
            // tray-icon 0.24 在快速划过图标时可能漏发 Leave 导致内部 entered 残留；
            // 同时监听 Move，由 AppShell 负责防重与 Win32 GetCursorPos 二次复核。
            TrayIconEvent::Enter { rect, .. } | TrayIconEvent::Move { rect, .. } => {
                Some(TrayAction::HoverEnter(TrayRect {
                    x: rect.position.x.round() as i32,
                    y: rect.position.y.round() as i32,
                    width: rect.size.width as i32,
                    height: rect.size.height as i32,
                }))
            }
            TrayIconEvent::Leave { .. } => Some(TrayAction::HoverLeave),
            _ => None,
        };
        if let Some(action) = action {
            // 通道无界且事件受人工交互触发，不会堆积。
            let _ = action_sender.try_send(action);
        }
    }));
}

fn install_menu_event_handler(action_sender: Sender<TrayAction>) {
    // muda 的菜单事件同样是全局回调，按菜单项 ID 分发到同一个操作通道。
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let action = match event.id.as_ref() {
            MENU_OPEN_ID => Some(TrayAction::OpenMainWindow),
            MENU_QUIT_ID => Some(TrayAction::Quit),
            _ => None,
        };
        if let Some(action) = action {
            let _ = action_sender.try_send(action);
        }
    }));
}
