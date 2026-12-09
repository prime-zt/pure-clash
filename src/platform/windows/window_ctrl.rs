use std::rc::Rc;

use gpui::{Bounds, DisplayId, Pixels, PlatformDisplay, Window, point, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::WindowsAndMessaging::{
        GetCursorPos, GetWindowRect, HWND_TOPMOST, IsIconic, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
        SWP_NOSIZE, SetWindowPos, ShowWindowAsync,
    },
};

use crate::platform::tray::TrayRect;

/// Windows 托盘悬浮卡片的定位结果：同时保留逻辑边界（供 GPUI 创建窗口）与物理原点（供精确置顶定位）。
pub(crate) struct PopupPlacement {
    pub(crate) display_id: Option<DisplayId>,
    pub(crate) logical_bounds: Bounds<Pixels>,
    pub(crate) physical_x: i32,
    pub(crate) physical_y: i32,
}

/// 从 GPUI 窗口解析原始 Win32 HWND；非 Win32 后端返回 `None`。
fn hwnd_of_window(window: &Window) -> Option<HWND> {
    // GPUI 的固有 `Window::window_handle` 返回实体句柄，这里必须显式调用 trait 方法。
    let window_handle = HasWindowHandle::window_handle(window).ok()?;
    match window_handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

/// 显示并恢复主窗口，再交给 GPUI 置前。
///
/// 保留 `SW_SHOW` 兜底，兼容窗口管理器或系统会话曾改变窗口可见性的情况。
pub(crate) fn show_main_window(window: &Window) {
    let Some(hwnd) = hwnd_of_window(window) else {
        return;
    };
    // SAFETY: `hwnd` 是当前 GPUI 窗口的有效句柄，先恢复最小化再按原尺寸显示。
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        } else {
            ShowWindowAsync(hwnd, SW_SHOW);
        }
    }
    window.activate_window();
}

/// 按托盘图标所在显示器的工作区与 DPI，计算悬浮卡片的贴边位置。
pub(crate) fn compute_tray_popover_placement(
    tray_rect: TrayRect,
    logical_width: f32,
    logical_height: f32,
    shadow_padding: f32,
    displays: &[Rc<dyn PlatformDisplay>],
) -> PopupPlacement {
    let center = POINT {
        x: tray_rect.x + tray_rect.width / 2,
        y: tray_rect.y + tray_rect.height / 2,
    };
    // SAFETY: `MonitorFromPoint` 与 `GetMonitorInfoW` 只读系统显示器几何信息。
    let monitor = unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    let has_info = !monitor.is_null() && unsafe { GetMonitorInfoW(monitor, &mut info) } != 0;

    let monitor_id = monitor as usize as u64;
    let display = displays
        .iter()
        .find(|display| u64::from(display.id()) == monitor_id)
        .or_else(|| displays.first());

    let (work, scale) = if has_info {
        let mon_width = (info.rcMonitor.right - info.rcMonitor.left) as f32;
        let logical_mon_width = display
            .map(|display| f32::from(display.bounds().size.width))
            .unwrap_or(0.0);
        let scale = if mon_width > 0.0 && logical_mon_width > 0.0 {
            mon_width / logical_mon_width
        } else {
            1.0
        };
        (
            (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            ),
            scale,
        )
    } else {
        let bounds = display
            .map(|display| display.visible_bounds())
            .unwrap_or_else(|| Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(1920.0), px(1040.0)),
            });
        (
            (
                f32::from(bounds.origin.x).round() as i32,
                f32::from(bounds.origin.y).round() as i32,
                f32::from(bounds.origin.x + bounds.size.width).round() as i32,
                f32::from(bounds.origin.y + bounds.size.height).round() as i32,
            ),
            1.0,
        )
    };

    let phys_width = (logical_width * scale).round() as i32;
    let phys_height = (logical_height * scale).round() as i32;
    let shadow_pad_phys = (shadow_padding * scale).round() as i32;
    let gap_phys = (8.0 * scale).round() as i32;
    let (physical_x, physical_y) = place_popup_in_work_area(
        tray_rect,
        work,
        phys_width,
        phys_height,
        shadow_pad_phys,
        gap_phys,
    );

    PopupPlacement {
        display_id: display.map(|display| display.id()),
        logical_bounds: Bounds {
            origin: point(px(physical_x as f32 / scale), px(physical_y as f32 / scale)),
            size: size(px(logical_width), px(logical_height)),
        },
        physical_x,
        physical_y,
    }
}

/// 将悬浮弹窗精确移动到计算好的物理屏幕原点且不抢占焦点，避开 `SetWindowPlacement`
/// 在顶部/左侧任务栏或多屏负坐标下可能产生的工作区坐标偏移。
pub(crate) fn position_popup_window(window: &Window, physical_x: i32, physical_y: i32) {
    let Some(hwnd) = hwnd_of_window(window) else {
        return;
    };
    // SAFETY: `hwnd` 是当前 GPUI 窗口的有效句柄；仅调整位置并保持置顶与无焦点。
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            physical_x,
            physical_y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// 判断鼠标当前是否仍在托盘图标区域内（附带少量边距以兼容高 DPI 坐标舍入）。
pub(crate) fn cursor_in_tray_rect(tray: TrayRect) -> bool {
    let mut cursor = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos 仅向局部 POINT 写入当前屏幕坐标。
    if unsafe { GetCursorPos(&mut cursor) == 0 } {
        return false;
    }
    let margin = 4;
    cursor.x >= tray.x - margin
        && cursor.x <= tray.x + tray.width + margin
        && cursor.y >= tray.y - margin
        && cursor.y <= tray.y + tray.height + margin
}

/// 判断鼠标当前是否仍在悬浮卡片、托盘图标或两者之间的过渡走廊内。
pub(crate) fn cursor_in_popover_or_tray(window: &Window, tray_rect: TrayRect) -> bool {
    let Some(hwnd) = hwnd_of_window(window) else {
        return false;
    };
    let mut cursor = POINT { x: 0, y: 0 };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: 读取当前鼠标位置和有效 GPUI 弹窗的屏幕矩形。
    let ok = unsafe { GetCursorPos(&mut cursor) != 0 && GetWindowRect(hwnd, &mut rect) != 0 };
    if !ok {
        return false;
    }
    point_in_hover_zone(
        (cursor.x, cursor.y),
        (rect.left, rect.top, rect.right, rect.bottom),
        tray_rect,
    )
}

/// 在给定物理工作区内计算悬浮窗左上角坐标，保证可见卡片完整落入工作区且贴近托盘图标。
fn place_popup_in_work_area(
    tray: TrayRect,
    work: (i32, i32, i32, i32),
    width: i32,
    height: i32,
    shadow_pad: i32,
    gap: i32,
) -> (i32, i32) {
    let (work_left, work_top, work_right, work_bottom) = work;
    let tray_center_x = tray.x + tray.width / 2;
    let min_x = work_left + gap - shadow_pad;
    let max_x = (work_right - gap + shadow_pad - width).max(min_x);
    let x = (tray_center_x - width / 2).clamp(min_x, max_x);

    // 优先放在托盘图标上方；顶部任务栏或上方空间不足时自动翻转到图标下方。
    let above_anchor = tray.y.min(work_bottom) - gap;
    let above_y = above_anchor - (height - shadow_pad);
    let min_y = work_top + gap - shadow_pad;
    let max_y = (work_bottom - gap + shadow_pad - height).max(min_y);
    let y = if above_y >= min_y {
        above_y.clamp(min_y, max_y)
    } else {
        let tray_bottom = tray.y + tray.height;
        (tray_bottom.max(work_top) + gap - shadow_pad).clamp(min_y, max_y)
    };
    (x, y)
}

fn point_in_hover_zone(cursor: (i32, i32), win: (i32, i32, i32, i32), tray: TrayRect) -> bool {
    let (cx, cy) = cursor;
    let (left, top, right, bottom) = win;
    let in_window = cx >= left && cx <= right && cy >= top && cy <= bottom;
    if in_window {
        return true;
    }
    let tray_right = tray.x + tray.width;
    let tray_bottom = tray.y + tray.height;
    let in_tray = cx >= tray.x && cx <= tray_right && cy >= tray.y && cy <= tray_bottom;
    if in_tray {
        return true;
    }
    // 图标与弹窗卡片之间允许窄走廊过渡，防止鼠标向上移入卡片时在缝隙处误触发关闭。
    let corridor_left = (tray.x - 24).max(left);
    let corridor_right = (tray_right + 24).min(right);
    if corridor_left <= corridor_right && cx >= corridor_left && cx <= corridor_right {
        if bottom <= tray.y + 8 && cy >= bottom - 2 && cy <= tray.y + 2 {
            return true;
        }
        if top >= tray_bottom - 8 && cy >= tray_bottom - 2 && cy <= top + 2 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_popover_above_bottom_taskbar_and_clamps_right_edge() {
        let tray = TrayRect {
            x: 1860,
            y: 1046,
            width: 24,
            height: 24,
        };
        let (x, y) = place_popup_in_work_area(tray, (0, 0, 1920, 1040), 340, 356, 12, 8);
        // 可见右缘为 x + width - shadow_pad，应贴齐 work_right - gap。
        assert_eq!(x + 340 - 12, 1920 - 8);
        // 可见底缘为 y + height - shadow_pad，应贴齐 work_bottom - gap。
        assert_eq!(y + 356 - 12, 1040 - 8);
    }

    #[test]
    fn flips_popover_below_top_taskbar() {
        let tray = TrayRect {
            x: 1700,
            y: 8,
            width: 24,
            height: 24,
        };
        let (x, y) = place_popup_in_work_area(tray, (0, 40, 1920, 1080), 340, 356, 12, 8);
        assert_eq!(x, 1712 - 170);
        // 可见顶缘为 y + shadow_pad，应位于工作区顶部下移 gap 处。
        assert_eq!(y + 12, 40 + 8);
    }

    #[test]
    fn hover_zone_bridges_gap_between_tray_icon_and_popover() {
        let tray = TrayRect {
            x: 1800,
            y: 1046,
            width: 24,
            height: 24,
        };
        let win = (1580, 680, 1920, 1036);
        assert!(point_in_hover_zone((1812, 1040), win, tray));
        assert!(point_in_hover_zone((1700, 800), win, tray));
        assert!(!point_in_hover_zone((1400, 800), win, tray));
    }
}
