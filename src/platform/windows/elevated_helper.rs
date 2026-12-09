//! UAC 提权助手：只启动当前安装的内核，并从第一行开始捕获 stdout/stderr。
//! 独立 Job Object 保证助手被回收或崩溃时内核不变成孤儿进程；同时监听父进程
//! 退出与受控停止事件，确保标准 UAC 拆分令牌下主进程也能干净停机与异常回收。

use std::{
    io::{BufRead, BufReader, Read},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Command, Stdio},
    ptr,
    sync::Arc,
    thread,
};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    Storage::FileSystem::SYNCHRONIZE,
    System::{
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        Threading::{
            CreateEventW, INFINITE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
            TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

use crate::{
    kernel,
    logging::TunLogWriter,
    platform::{AppPaths, KernelProcessGuard},
};

pub(super) const HELPER_ARG: &str = "--run-elevated-kernel";
pub(super) const STOP_EVENT_PREFIX: &str = "Local\\PureClash.ElevatedStop.";

/// 内部 CLI：只接受安全的内核版本目录名，以及可选的 `<parent_pid> <stop_event>` 守护参数；
/// 路径均从当前 EXE 推导，不接受任意命令、日志路径或配置路径。返回 None 表示普通启动。
pub(crate) fn run_if_requested() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(HELPER_ARG)) {
        return None;
    }
    let paths = match AppPaths::from_current_exe() {
        Ok(paths) => paths,
        Err(_) => return Some(1),
    };
    // 不初始化 app.log，避免助手抢占主程序的会话日志与单实例锁。
    let writer = TunLogWriter::open(&paths.log_dir);
    let result = (|| {
        let version = args.next().context("提权助手缺少内核版本")?;
        let version = version.to_str().context("内核版本不是有效文本")?;
        let signals = match (args.next(), args.next()) {
            (None, None) => None,
            (Some(pid_arg), Some(event_arg)) => {
                if args.next().is_some() {
                    bail!("提权助手参数数量无效");
                }
                let parent_pid: u32 = pid_arg
                    .to_str()
                    .and_then(|value| value.parse().ok())
                    .filter(|pid| *pid > 0)
                    .context("提权助手父进程 PID 无效")?;
                let stop_event_name = event_arg.to_str().context("提权助手停止事件名无效")?;
                if !is_valid_stop_event_name(stop_event_name) {
                    bail!("提权助手停止事件名不符合受控格式");
                }
                match open_lifecycle_signals(parent_pid, stop_event_name) {
                    Ok(signals) => Some(signals),
                    // 非管理员账户经 OTS UAC 切换到其他管理员账号提权时，可能因跨用户 SID
                    // 导致无法打开原用户命名事件/进程同步句柄；降级告警而不阻断 TUN 启动。
                    Err(error)
                        if error.downcast_ref::<std::io::Error>().is_some_and(|io| {
                            io.kind() == std::io::ErrorKind::PermissionDenied
                        }) =>
                    {
                        write(
                            &writer,
                            &format!(
                                "无法附着主进程生命周期信号（可能为跨账号 OTS UAC），降级继续启动：{error:#}"
                            ),
                        );
                        None
                    }
                    Err(error) => return Err(error),
                }
            }
            _ => bail!("提权助手参数数量无效"),
        };

        let executable = kernel::bundled_path(&paths, version)?;
        write(
            &writer,
            &format!(
                "Pure Clash {} TUN 诊断助手启动，helper pid={}，内核版本={version}",
                env!("CARGO_PKG_VERSION"),
                std::process::id()
            ),
        );
        log_environment(&writer);
        let mut command = Command::new(executable);
        command
            .arg("-d")
            .arg(&paths.mihomo_data_dir)
            .arg("-f")
            .arg(&paths.runtime_mihomo_config_file)
            .current_dir(&paths.mihomo_data_dir);
        capture_kernel_with_signals(command, writer.clone(), signals)
    })();
    Some(match result {
        Ok(code) => code,
        Err(error) => {
            write(&writer, &format!("提权助手失败：{error:#}"));
            1
        }
    })
}

fn is_valid_stop_event_name(name: &str) -> bool {
    let Some(suffix) = name.strip_prefix(STOP_EVENT_PREFIX) else {
        return false;
    };
    suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn open_lifecycle_signals(
    parent_pid: u32,
    stop_event_name: &str,
) -> Result<(OwnedHandle, OwnedHandle)> {
    // 高权限助手始终能以 SYNCHRONIZE 打开低权限父进程和同会话命名停止事件。
    let parent_raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent_pid) };
    if parent_raw.is_null() {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("主进程 {parent_pid} 已退出或无法打开同步句柄"));
    }
    // SAFETY: `parent_raw` 是刚打开的有效进程句柄。
    let parent = unsafe { OwnedHandle::from_raw_handle(parent_raw as _) };

    let wide_name: Vec<u16> = stop_event_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let stop_raw = unsafe { OpenEventW(SYNCHRONIZE, 0, wide_name.as_ptr()) };
    if stop_raw.is_null() {
        return Err(std::io::Error::last_os_error()).context("无法打开主进程停止事件");
    }
    // SAFETY: `stop_raw` 是刚打开的有效事件句柄。
    let stop = unsafe { OwnedHandle::from_raw_handle(stop_raw as _) };
    Ok((parent, stop))
}

/// 只记录系统版本和 IPv6 全局策略，不枚举用户名、网卡地址或订阅内容。
fn log_environment(writer: &Option<Arc<TunLogWriter>>) {
    let version_key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    for name in ["ProductName", "DisplayVersion", "CurrentBuildNumber", "UBR"] {
        write(
            writer,
            &format!(
                "Windows {name}={}",
                registry_value(version_key, name, name == "UBR")
            ),
        );
    }
    write(
        writer,
        &format!(
            "IPv6 DisabledComponents={}（缺失表示系统默认值 0）",
            registry_value(
                r"SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters",
                "DisabledComponents",
                true
            )
        ),
    );
}

/// 固定白名单注册值的只读采样；查询失败记录 Win32 状态，不影响内核启动。
fn registry_value(key: &str, name: &str, dword: bool) -> String {
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut data = [0u32; 128];
    let mut size = std::mem::size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            if dword {
                RRF_RT_REG_DWORD
            } else {
                RRF_RT_REG_SZ
            },
            ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return format!("未读取到（Win32={status}）");
    }
    if dword {
        format!("{} (0x{:08X})", data[0], data[0])
    } else {
        let units: Vec<u16> = data
            .iter()
            .flat_map(|value| [*value as u16, (*value >> 16) as u16])
            .take(size as usize / 2)
            .take_while(|unit| *unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }
}

fn write(writer: &Option<Arc<TunLogWriter>>, message: &str) {
    if let Some(writer) = writer {
        writer.write_line("helper", message);
    }
}

#[cfg(test)]
fn capture_kernel(command: Command, writer: Option<Arc<TunLogWriter>>) -> Result<i32> {
    capture_kernel_with_signals(command, writer, None)
}

/// 监视线程 RAII 守护：无论函数正常返回还是中途 `?` 早退，都先唤醒并 join 监视线程，
/// 确保 `child` 句柄在监视线程运行期间始终有效，杜绝句柄释放后使用。
struct WatcherGuard {
    done_event: OwnedHandle,
    join: Option<thread::JoinHandle<()>>,
}

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        unsafe { SetEvent(self.done_event.as_raw_handle() as HANDLE) };
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// 助手持有子进程守护直到退出，并排空两条输出管道；日志失败仍持续读取。
/// 传入父进程与停止事件句柄后，任一信号触发都会在同高权限下立即终止子内核。
fn capture_kernel_with_signals(
    mut command: Command,
    writer: Option<Arc<TunLogWriter>>,
    signals: Option<(OwnedHandle, OwnedHandle)>,
) -> Result<i32> {
    if let Some((_, stop)) = signals.as_ref()
        && unsafe { WaitForSingleObject(stop.as_raw_handle() as HANDLE, 0) } == WAIT_OBJECT_0
    {
        write(&writer, "拉起内核前已收到主进程停止信号，跳过启动");
        return Ok(0);
    }

    let mut guard = KernelProcessGuard::new()?;
    KernelProcessGuard::prepare_command(&mut command);
    let started = std::time::Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("无法创建提权内核子进程")?;
    if let Err(error) = guard.attach(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    write(
        &writer,
        &format!(
            "内核已创建，kernel pid={}，开始捕获 stdout/stderr",
            child.id()
        ),
    );

    // 声明顺序在 `child` 之后：Rust 按逆序析构，保证无论哪条 `?` 路径返回都先停监视线程再关 child 句柄。
    let watcher = if let Some((parent, stop)) = signals {
        let done_raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if done_raw.is_null() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::last_os_error()).context("无法创建助手内部同步事件");
        }
        // SAFETY: `done_raw` 为刚创建的有效匿名事件句柄。
        let done_event = unsafe { OwnedHandle::from_raw_handle(done_raw as _) };
        let done_handle_raw = done_event.as_raw_handle() as isize;
        let child_handle_raw = child.as_raw_handle() as isize;
        let watcher_writer = writer.clone();
        let join = thread::Builder::new()
            .name("tun-lifecycle-watch".to_owned())
            .spawn(move || {
                let handles = [
                    done_handle_raw as HANDLE,
                    parent.as_raw_handle() as HANDLE,
                    stop.as_raw_handle() as HANDLE,
                ];
                let wait = unsafe {
                    WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, INFINITE)
                };
                if wait == WAIT_OBJECT_0 + 1 {
                    write(&watcher_writer, "主进程已退出，立即终止提权内核");
                    unsafe { TerminateProcess(child_handle_raw as HANDLE, 1) };
                } else if wait == WAIT_OBJECT_0 + 2 {
                    write(&watcher_writer, "收到主进程停止信号，立即终止提权内核");
                    unsafe { TerminateProcess(child_handle_raw as HANDLE, 0) };
                }
            })
            .context("无法创建提权助手守护线程")?;
        Some(WatcherGuard {
            done_event,
            join: Some(join),
        })
    } else {
        None
    };

    let stdout = child.stdout.take().context("内核 stdout 管道缺失")?;
    let stderr = child.stderr.take().context("内核 stderr 管道缺失")?;
    let out = pump(stdout, "stdout", writer.clone())?;
    let err = pump(stderr, "stderr", writer.clone())?;
    let status = child.wait().context("等待提权内核退出失败")?;
    drop(watcher);
    // 先释放 Job Object 结束可能继承管道句柄的孙进程，确保日志泵线程立即读到 EOF。
    drop(guard);
    let _ = out.join();
    let _ = err.join();
    write(
        &writer,
        &format!(
            "内核退出：{status}，运行 {}ms",
            started.elapsed().as_millis()
        ),
    );
    Ok(status.code().unwrap_or(1))
}

/// 按行保留 stdout/stderr 来源；非 UTF-8 字节有损解码，避免一行乱码中断后续日志。
fn pump(
    stream: impl Read + Send + 'static,
    source: &'static str,
    writer: Option<Arc<TunLogWriter>>,
) -> Result<thread::JoinHandle<()>> {
    Ok(thread::Builder::new()
        .name(format!("tun-{source}"))
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if let Some(writer) = &writer {
                            writer.write_line(
                                source,
                                String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']),
                            );
                        }
                    }
                    Err(error) => {
                        write(&writer, &format!("读取 {source} 失败：{error}"));
                        break;
                    }
                }
            }
        })
        .context("无法创建 TUN 日志读取线程")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_stop_event_name_format() {
        let valid = format!("{STOP_EVENT_PREFIX}{}", uuid::Uuid::new_v4().simple());
        assert!(is_valid_stop_event_name(&valid));
        assert!(!is_valid_stop_event_name("Local\\OtherEvent"));
        assert!(!is_valid_stop_event_name(&format!(
            "{STOP_EVENT_PREFIX}short"
        )));
        assert!(!is_valid_stop_event_name(&format!(
            "{STOP_EVENT_PREFIX}{}",
            "z".repeat(32)
        )));
    }

    #[test]
    fn captures_both_streams_redacts_and_preserves_exit_code() {
        let root =
            std::env::temp_dir().join(format!("pure-clash-tun-log-{}", uuid::Uuid::new_v4()));
        let writer = TunLogWriter::open(&root).unwrap();
        // 仅运行系统 cmd 输出测试文本，不启动真实内核、不改变网络配置。
        let mut command = Command::new(std::env::var_os("COMSPEC").unwrap());
        command.args([
            "/D",
            "/C",
            "echo token=private-token & echo tun-init-failed 1>&2 & exit /b 7",
        ]);
        assert_eq!(capture_kernel(command, Some(writer.clone())).unwrap(), 7);
        let content = std::fs::read_to_string(root.join("tun-kernel.log")).unwrap();
        assert!(content.contains("[stdout] token=***"));
        assert!(content.contains("[stderr] tun-init-failed"));
        assert!(content.contains("内核退出"));
        assert!(!content.contains("private-token"));
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stop_event_terminates_child_and_flushes_log() {
        let root =
            std::env::temp_dir().join(format!("pure-clash-tun-stop-{}", uuid::Uuid::new_v4()));
        let writer = TunLogWriter::open(&root).unwrap();
        let event_name = format!("{STOP_EVENT_PREFIX}{}", uuid::Uuid::new_v4().simple());
        let wide_name: Vec<u16> = event_name.encode_utf16().chain(Some(0)).collect();
        let stop_raw = unsafe { CreateEventW(ptr::null(), 1, 0, wide_name.as_ptr()) };
        assert!(!stop_raw.is_null());
        let stop_owner = unsafe { OwnedHandle::from_raw_handle(stop_raw as _) };
        let signals = open_lifecycle_signals(std::process::id(), &event_name).unwrap();

        let trigger = thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(250));
            unsafe { SetEvent(stop_owner.as_raw_handle() as HANDLE) };
            // 保持事件对象存活直至子进程收到信号退出。
            thread::sleep(std::time::Duration::from_millis(250));
        });

        let mut command = Command::new(std::env::var_os("COMSPEC").unwrap());
        command.args(["/D", "/C", "ping -n 30 127.0.0.1 >nul"]);
        let code =
            capture_kernel_with_signals(command, Some(writer.clone()), Some(signals)).unwrap();
        trigger.join().unwrap();
        assert_eq!(code, 0);
        let content = std::fs::read_to_string(root.join("tun-kernel.log")).unwrap();
        assert!(content.contains("收到主进程停止信号"));
        drop(writer);
        std::fs::remove_dir_all(root).unwrap();
    }
}
