//! Linux 应用更新：按当前运行来源自动识别 AppImage / deb / rpm，
//! 在主进程退出释放单实例与资源后完成原子替换或系统包升级并自动重启。

use std::{
    env,
    ffi::{CString, OsStr, OsString},
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use anyhow::{Context, Result, bail};

use crate::platform::UpdatePackageKind;

const SYSTEM_INSTALLED_EXE: &str = "/opt/pure-clash/pure-clash";

/// 缓存本进程对应的 Linux 安装来源，避免渲染期间重复探测包管理器。
static DETECTED_PACKAGE_KIND: OnceLock<Option<UpdatePackageKind>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DebTool {
    AptGet,
    Dpkg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RpmTool {
    Dnf,
    Zypper,
    Rpm,
}

/// 识别当前运行的 Linux 安装包形态；源码自编译或未知来源返回 `None`（退回浏览器下载）。
pub(crate) fn detect_update_package_kind() -> Option<UpdatePackageKind> {
    *DETECTED_PACKAGE_KIND.get_or_init(detect_package_kind_uncached)
}

fn detect_package_kind_uncached() -> Option<UpdatePackageKind> {
    if current_appimage_path().is_some() {
        return Some(UpdatePackageKind::LinuxAppImage);
    }

    // 仅当当前进程确实运行在官方包安装路径 `/opt/pure-clash/pure-clash` 时才识别为
    // deb/rpm，避免本机装过发行包时把开发目录 `target/debug/pure-clash` 误判成系统包。
    let current_exe = env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok())?;
    let installed_exe = fs::canonicalize(SYSTEM_INSTALLED_EXE).ok()?;
    if current_exe != installed_exe {
        return None;
    }

    if owns_system_package("dpkg-query", &["-S", SYSTEM_INSTALLED_EXE]) {
        return Some(UpdatePackageKind::LinuxDeb);
    }
    if owns_system_package("rpm", &["-qf", SYSTEM_INSTALLED_EXE]) {
        return Some(UpdatePackageKind::LinuxRpm);
    }
    None
}

/// 在脱离控制终端的独立会话中等待主进程退出，再按包形态执行升级并自动拉起新版。
pub(crate) fn launch_update(installer_path: &Path, log_dir: &Path) -> Result<()> {
    if !installer_path.is_file() {
        bail!("未找到已下载的更新包：{}", installer_path.display());
    }
    let kind = detect_update_package_kind()
        .context("当前 Linux 运行环境不支持应用内自动安装，请前往 GitHub Releases 下载")?;
    let _ = fs::create_dir_all(log_dir);
    let log_file = log_dir.join("updater.log");

    match kind {
        UpdatePackageKind::LinuxAppImage => launch_appimage_update(installer_path, &log_file),
        UpdatePackageKind::LinuxDeb => launch_deb_update(installer_path, &log_file),
        UpdatePackageKind::LinuxRpm => launch_rpm_update(installer_path, &log_file),
        UpdatePackageKind::WindowsNsis | UpdatePackageKind::WindowsPortable => {
            bail!("Linux 不支持 Windows 更新包")
        }
    }
}

fn launch_appimage_update(installer_path: &Path, log_file: &Path) -> Result<()> {
    let target = current_appimage_path()
        .context("无法定位当前运行的 AppImage 路径（缺少有效的 APPIMAGE 环境变量）")?;
    let parent = target.parent().context("当前 AppImage 路径缺少父目录")?;
    if !is_path_writable(parent) {
        bail!(
            "当前 AppImage 所在目录不可写（{}），请移动 AppImage 到用户可写目录后重试",
            parent.display()
        );
    }

    // 先经 mktemp 创建同目录唯一临时文件再原子 mv，既兼容跨分区，也避免 PID 复用或并发冲突；
    // 旧 AppImage 的挂载环境变量与工作目录已在 Rust spawn /bin/sh 前剥离，
    // 防止宿主 /bin/sh 及核心工具链接到旧 FUSE 挂载目录中的共享库。
    let script = r#"
if [ -n "$PC_UPDATER_LOG" ] && ( : >> "$PC_UPDATER_LOG" ) 2>/dev/null; then
    exec 2>>"$PC_UPDATER_LOG"
fi
log_err() {
    printf '%s %s\n' "$(date '+%Y-%m-%dT%H:%M:%S%z' 2>/dev/null || echo 'updater')" "$1" >&2
}
i=0
while [ "$i" -lt 200 ] && kill -0 "$PC_UPDATER_PID" 2>/dev/null; do
    sleep 0.15
    i=$((i + 1))
done
if kill -0 "$PC_UPDATER_PID" 2>/dev/null; then
    log_err "AppImage update aborted: main process (PID $PC_UPDATER_PID) did not exit within 30s"
    exit 1
fi
sleep 0.3
target_dir=$(dirname "$PC_UPDATER_TARGET")
target_name=$(basename "$PC_UPDATER_TARGET")
if staging=$(mktemp "$target_dir/.${target_name}.update.XXXXXX"); then
    if cp -f "$PC_UPDATER_SRC" "$staging" && chmod 0755 "$staging" && mv -f "$staging" "$PC_UPDATER_TARGET"; then
        rm -f "$PC_UPDATER_SRC"
    else
        log_err "AppImage update failed while replacing $PC_UPDATER_TARGET"
        rm -f "$staging"
    fi
else
    log_err "AppImage update failed to create staging file in $target_dir"
fi
exec "$PC_UPDATER_TARGET" >/dev/null 2>&1
"#;

    spawn_detached_shell(
        script,
        parent,
        &[
            ("PC_UPDATER_PID", std::process::id().to_string().into()),
            ("PC_UPDATER_SRC", installer_path.as_os_str().to_os_string()),
            ("PC_UPDATER_TARGET", target.as_os_str().to_os_string()),
            ("PC_UPDATER_LOG", log_file.as_os_str().to_os_string()),
        ],
    )
}

fn launch_deb_update(installer_path: &Path, log_file: &Path) -> Result<()> {
    if !which_bin("pkexec") {
        bail!("系统未安装 pkexec，无法请求管理员授权自动安装 .deb 更新包");
    }
    let tool = detect_deb_tool().context("未找到 apt-get 或 dpkg，无法自动安装 .deb 更新包")?;
    // 通过 `pkexec env DEBIAN_FRONTEND=noninteractive` 保留非交互模式（pkexec 默认会清洗环境）；
    // 同时强制 apt-get 以 root 读取下载目录，避免 `_apt` 沙箱用户无权遍历 0700 的用户主目录。
    let install_cmd = match tool {
        DebTool::AptGet => {
            r#"pkexec env DEBIAN_FRONTEND=noninteractive apt-get -o APT::Sandbox::User=root install -y "$PC_UPDATER_SRC""#
        }
        DebTool::Dpkg => r#"pkexec env DEBIAN_FRONTEND=noninteractive dpkg -i "$PC_UPDATER_SRC""#,
    };
    launch_system_package_update(installer_path, log_file, install_cmd)
}

fn launch_rpm_update(installer_path: &Path, log_file: &Path) -> Result<()> {
    if !which_bin("pkexec") {
        bail!("系统未安装 pkexec，无法请求管理员授权自动安装 .rpm 更新包");
    }
    let tool = detect_rpm_tool().context("未找到 dnf、zypper 或 rpm，无法自动安装 .rpm 更新包")?;
    let install_cmd = match tool {
        // 本地安装包已完成 GitHub 官方 SHA-256 校验，跳过未签名本地 RPM 的 GPG 检查以免失败。
        RpmTool::Dnf => r#"pkexec dnf install -y --setopt=localpkg_gpgcheck=0 "$PC_UPDATER_SRC""#,
        RpmTool::Zypper => {
            r#"pkexec zypper --non-interactive install --allow-unsigned-rpm "$PC_UPDATER_SRC""#
        }
        RpmTool::Rpm => r#"pkexec rpm -Uvh "$PC_UPDATER_SRC""#,
    };
    launch_system_package_update(installer_path, log_file, install_cmd)
}

fn launch_system_package_update(
    installer_path: &Path,
    log_file: &Path,
    install_cmd: &str,
) -> Result<()> {
    let script = format!(
        r#"
if [ -n "$PC_UPDATER_LOG" ] && ( : >> "$PC_UPDATER_LOG" ) 2>/dev/null; then
    exec 2>>"$PC_UPDATER_LOG"
fi
log_err() {{
    printf '%s %s\n' "$(date '+%Y-%m-%dT%H:%M:%S%z' 2>/dev/null || echo 'updater')" "$1" >&2
}}
i=0
while [ "$i" -lt 200 ] && kill -0 "$PC_UPDATER_PID" 2>/dev/null; do
    sleep 0.15
    i=$((i + 1))
done
if kill -0 "$PC_UPDATER_PID" 2>/dev/null; then
    log_err "System package update aborted: main process (PID $PC_UPDATER_PID) did not exit within 30s"
    exit 1
fi
sleep 0.3
if {install_cmd} >/dev/null; then
    rm -f "$PC_UPDATER_SRC"
else
    log_err "System package update failed (exit code $?)"
fi
if [ -x "$PC_UPDATER_APP" ]; then
    exec "$PC_UPDATER_APP" >/dev/null 2>&1
fi
"#
    );

    spawn_detached_shell(
        &script,
        Path::new("/"),
        &[
            ("PC_UPDATER_PID", std::process::id().to_string().into()),
            ("PC_UPDATER_SRC", installer_path.as_os_str().to_os_string()),
            ("PC_UPDATER_APP", SYSTEM_INSTALLED_EXE.into()),
            ("PC_UPDATER_LOG", log_file.as_os_str().to_os_string()),
        ],
    )
}

fn spawn_detached_shell(script: &str, work_dir: &Path, envs: &[(&str, OsString)]) -> Result<()> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", script])
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // 在拉起宿主 /bin/sh 前先清除 AppImage 运行时污染，确保工具链不引用旧 FUSE 挂载目录。
    sanitize_appimage_env(&mut command);
    for (key, value) in envs {
        command.env(key, value);
    }
    // 使用 setsid 独立会话，确保主进程退出后升级脚本和重启的新进程不会被会话信号回收。
    unsafe {
        command.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    command
        .spawn()
        .context("无法启动 Linux 后台更新脚本（/bin/sh）")?;
    Ok(())
}

/// 剥离 AppImage 注入的挂载变量并从路径型环境变量中剔除 `$APPDIR` 前缀条目。
fn sanitize_appimage_env(command: &mut Command) {
    let old_appdir = env::var_os("APPDIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    for key in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        command.env_remove(key);
    }
    if let Some(appdir) = old_appdir {
        for key in ["LD_LIBRARY_PATH", "PATH", "XDG_DATA_DIRS"] {
            if let Some(value) = env::var_os(key) {
                match strip_appdir_entries(&value, &appdir) {
                    Some(cleaned) => {
                        command.env(key, cleaned);
                    }
                    None => {
                        command.env_remove(key);
                    }
                }
            }
        }
    }
}

/// 从冒号分隔的路径列表中按路径段精确剔除位于 `appdir` 下的条目，避免误删同前缀目录。
fn strip_appdir_entries(value: &OsStr, appdir: &Path) -> Option<OsString> {
    let kept: Vec<PathBuf> = env::split_paths(value)
        .filter(|entry| !entry.as_os_str().is_empty() && !entry.starts_with(appdir))
        .collect();
    if kept.is_empty() {
        None
    } else {
        env::join_paths(kept).ok()
    }
}

fn current_appimage_path() -> Option<PathBuf> {
    let value = env::var_os("APPIMAGE").filter(|value| !value.is_empty())?;
    let path = PathBuf::from(value);
    (path.is_absolute() && path.is_file()).then_some(path)
}

fn is_path_writable(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

fn owns_system_package(program: &str, args: &[&str]) -> bool {
    if !which_bin(program) {
        return false;
    }
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn detect_deb_tool() -> Option<DebTool> {
    if which_bin("apt-get") {
        Some(DebTool::AptGet)
    } else if which_bin("dpkg") {
        Some(DebTool::Dpkg)
    } else {
        None
    }
}

fn detect_rpm_tool() -> Option<RpmTool> {
    if which_bin("dnf") {
        Some(RpmTool::Dnf)
    } else if which_bin("zypper") {
        Some(RpmTool::Zypper)
    } else if which_bin("rpm") {
        Some(RpmTool::Rpm)
    } else {
        None
    }
}

fn which_bin(bin: &str) -> bool {
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|dir| {
        fs::metadata(dir.join(bin))
            .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_only_matching_appdir_entries_from_path_lists() {
        let appdir = Path::new("/tmp/.mount_PureCl123");
        let cleaned = strip_appdir_entries(
            OsStr::new("/tmp/.mount_PureCl123/usr/lib:/usr/lib:/tmp/.mount_PureCl1234/lib:"),
            appdir,
        )
        .expect("应保留非 APPDIR 路径");
        assert_eq!(
            cleaned,
            OsString::from("/usr/lib:/tmp/.mount_PureCl1234/lib")
        );

        assert_eq!(
            strip_appdir_entries(
                OsStr::new("/tmp/.mount_PureCl123:/tmp/.mount_PureCl123/usr/bin"),
                appdir,
            ),
            None
        );
    }
}
