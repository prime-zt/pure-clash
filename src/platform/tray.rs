/// 托盘图标在屏幕上的物理像素矩形，用于定位 Windows 悬浮卡片。
#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrayRect {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

/// 托盘向 GPUI 主线程发送的用户操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayAction {
    /// 单击托盘图标或选择菜单项，显示并激活应用主窗口。
    OpenMainWindow,
    /// 选择菜单项退出，真实结束应用并回收内核。
    Quit,
    /// Windows 鼠标移入托盘图标，携带图标所在屏幕物理矩形以弹出悬浮卡片。
    #[cfg(target_os = "windows")]
    HoverEnter(TrayRect),
    /// Windows 鼠标离开托盘图标，取消待触发弹窗或交给悬浮窗宽限期检测收起。
    #[cfg(target_os = "windows")]
    HoverLeave,
    /// 右键按下等交互发生前立即收起悬浮卡片，避免与系统右键菜单重叠。
    #[cfg(target_os = "windows")]
    DismissPopover,
}

#[cfg(target_os = "linux")]
pub(crate) use crate::platform::linux::SystemTray;
/// 各平台提供同名 `SystemTray`：`new` / `set_tooltip` / `set_menu_texts`，
/// 实例存活期间托盘图标保持可见，释放时自动移除。
#[cfg(target_os = "windows")]
pub(crate) use crate::platform::windows::SystemTray;
