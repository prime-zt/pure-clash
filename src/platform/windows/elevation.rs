//! Windows 内核提权启动：TUN 需要管理员权限，经 UAC 弹窗获得用户显式授权。
//!
//! 应用本体保持普通权限运行（不静默提权）；只有启用 TUN 需要拉起内核时
//! 才通过 `runas` 动词触发 UAC，用户拒绝或取消即启动失败并回退。
//!
//! 在标准 UAC（Medium → High）拆分令牌下，`ShellExecuteExW` 返回的进程句柄仅含
//! `SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION`，低权限主进程无法直接
//! `TerminateProcess` 或挂接 Job Object。因此主进程创建受控命名停止事件并传入自身
//! PID，由高权限助手监听停止事件和父进程退出，可靠回收内核。

use std::{
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use uuid::Uuid;
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, S_FALSE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetExitCodeProcess, GetProcessId, SetEvent, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_UNICODE, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::elevated_helper::{HELPER_ARG, STOP_EVENT_PREFIX};

/// 提权助手进程；助手用独立 Job 守护内核，并监听主进程退出与停止事件。
#[derive(Debug)]
pub(crate) struct ElevatedProcess {
    handle: isize,
    pid: u32,
    /// 手动重置停止事件；主进程通知高权限助手干净终止内核并冲刷日志。
    stop_event: OwnedHandle,
}

impl ElevatedProcess {
    /// 以原始句柄形式提供给 Job Object（同权限场景）与终止逻辑使用。
    pub(crate) fn handle(&self) -> isize {
        self.handle
    }

    /// 进程 ID；供运行日志记录。
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    /// 进程是否仍然存活；`WaitForSingleObject` 立即返回且未触发即存活。
    pub(crate) fn is_running(&self) -> bool {
        let running = unsafe { WaitForSingleObject(self.handle as _, 0) == WAIT_TIMEOUT };
        if !running {
            let mut code = 0;
            if unsafe { GetExitCodeProcess(self.handle as _, &mut code) } != 0 {
                log_warn!(
                    "kernel",
                    "提权助手已退出（pid {}，退出码 0x{code:08X}），详细输出见 log/tun-kernel.log",
                    self.pid
                );
            }
        }
        running
    }

    /// 通知高权限助手优雅停止内核并等待退出；超时后仅在同权限可用时尝试强杀，
    /// 若仍存活则返回错误，不再静默吞掉失败导致孤儿内核失控。
    pub(crate) fn terminate(&self) -> Result<()> {
        log_info!(
            "kernel",
            "请求提权助手回收内核（helper pid {}），诊断输出保留在 log/tun-kernel.log",
            self.pid
        );
        if unsafe { SetEvent(self.stop_event.as_raw_handle() as HANDLE) } == 0 {
            log_warn!(
                "kernel",
                "触发提权助手停止事件失败：{}",
                std::io::Error::last_os_error()
            );
        }
        if unsafe { WaitForSingleObject(self.handle as _, 5000) } == WAIT_OBJECT_0 {
            return Ok(());
        }

        // 兜底：若助手卡死且当前令牌具备终止权限，尝试直接终止。
        if unsafe { TerminateProcess(self.handle as _, 1) } != 0
            && unsafe { WaitForSingleObject(self.handle as _, 2000) } == WAIT_OBJECT_0
        {
            return Ok(());
        }
        if unsafe { WaitForSingleObject(self.handle as _, 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        bail!(
            "提权内核助手未能在超时内退出（helper pid {}，错误 {}）",
            self.pid,
            std::io::Error::last_os_error()
        )
    }
}

impl Drop for ElevatedProcess {
    fn drop(&mut self) {
        // 句柄释放前补发一次停止事件，兜底未显式调用 terminate 的清理路径。
        unsafe {
            SetEvent(self.stop_event.as_raw_handle() as HANDLE);
            CloseHandle(self.handle as _);
        }
    }
}

/// 经 UAC 弹窗以管理员身份启动内核；用户取消 UAC 即返回错误。
pub(crate) fn launch_elevated(
    exe: &Path,
    data_dir: &Path,
    config_file: &Path,
    allow_interactive: bool,
) -> Result<ElevatedProcess> {
    if !allow_interactive {
        return Err(anyhow!("当前启动阶段禁止弹出 Windows UAC"));
    }
    // ShellExecuteExW 可能依赖 Shell 扩展和 COM；专用启动线程显式使用 STA，
    // 避免未初始化 COM 时出现不稳定的 UAC/文件关联行为。
    let _com = ComApartment::initialize_sta()?;
    // ShellExecute 无法直接继承 stdout/stderr 管道，改为提权当前程序的专用
    // 助手模式。只传版本目录名、父 PID 与受控事件名，助手自行解析固定路径。
    let paths = crate::platform::AppPaths::from_current_exe()?;
    let version = exe
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .context("无法从内核路径解析版本")?;
    let expected_exe = crate::kernel::bundled_path(&paths, version)?;
    ensure!(
        expected_exe == exe
            && paths.mihomo_data_dir == data_dir
            && paths.runtime_mihomo_config_file == config_file,
        "提权助手只允许使用当前安装的内核与运行配置"
    );

    let stop_event_name = format!("{STOP_EVENT_PREFIX}{}", Uuid::new_v4().simple());
    let stop_event_wide = wide(&stop_event_name);
    let stop_event_raw = unsafe { CreateEventW(ptr::null(), 1, 0, stop_event_wide.as_ptr()) };
    if stop_event_raw.is_null() {
        return Err(std::io::Error::last_os_error()).context("无法创建提权助手停止事件");
    }
    // SAFETY: `stop_event_raw` 为刚创建的有效句柄，由 `OwnedHandle` 独占管理。
    let stop_event = unsafe { OwnedHandle::from_raw_handle(stop_event_raw as _) };

    let args = format!(
        "{HELPER_ARG} {version} {} {stop_event_name}",
        std::process::id()
    );
    let helper = std::env::current_exe()?;
    let verb = wide("runas");
    let file: Vec<u16> = helper.as_os_str().encode_wide().chain(Some(0)).collect();
    let parameters = wide(&args);
    let directory: Vec<u16> = data_dir.as_os_str().encode_wide().chain(Some(0)).collect();
    log_info!(
        "kernel",
        "发起 UAC 提权助手（内核版本 {version}），stdout/stderr 将逐行写入 log/tun-kernel.log"
    );
    let started = std::time::Instant::now();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // NOCLOSEPROCESS 让结构体带回句柄；NOASYNC 确保调用返回时已拿到结果。
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_UNICODE,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        lpDirectory: directory.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    let launched = unsafe { ShellExecuteExW(&mut info) };
    if launched == 0 || info.hProcess.is_null() {
        return Err(anyhow!(
            "内核提权启动被取消或失败（最后系统错误 {}）",
            std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
        ));
    }
    let pid = unsafe { GetProcessId(info.hProcess) };
    log_info!(
        "kernel",
        "UAC 提权助手已创建（helper pid {pid}，授权/启动耗时 {}ms）",
        started.elapsed().as_millis()
    );
    Ok(ElevatedProcess {
        handle: info.hProcess as isize,
        pid,
        stop_event,
    })
}

/// 当前线程的 COM STA 生命周期；每次成功初始化都必须配对 CoUninitialize。
struct ComApartment;

impl ComApartment {
    fn initialize_sta() -> Result<Self> {
        let result = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        if result != S_OK && result != S_FALSE {
            return Err(anyhow!(
                "无法初始化 Windows Shell STA（HRESULT 0x{result:08X}）"
            ));
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// UTF-16 编码并以 NUL 结尾的 Windows 字符串。
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
