//! Windows 应用更新安装启动器：自动区分 NSIS 安装版与便携 ZIP，
//! 等待主进程完全退出释放文件锁后完成原地升级并自动重启应用。

use std::{
    fs::{self, OpenOptions},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use anyhow::{Context, Result, bail};
use uuid::Uuid;
use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

use crate::platform::UpdatePackageKind;

const APP_EXE_NAME: &str = "pure-clash.exe";
const UNINSTALLER_NAME: &str = "Uninstall.exe";

/// 缓存本进程对应的 Windows 分发形态，避免渲染期间重复查磁盘。
static DETECTED_PACKAGE_KIND: OnceLock<Option<UpdatePackageKind>> = OnceLock::new();

/// 识别当前运行的 Windows 分发形态：
/// - 同目录存在 `Uninstall.exe` → NSIS 安装版；
/// - 否则若同目录带有随包 `kernel/` 和 `geodata/` → 便携 ZIP；
/// - 其余（如 Cargo `target\debug` 开发运行）返回 `None`，退回浏览器手动下载。
pub(crate) fn detect_update_package_kind() -> Option<UpdatePackageKind> {
    *DETECTED_PACKAGE_KIND.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let exe_dir = exe.parent()?;
        detect_package_kind_in_dir(exe_dir)
    })
}

fn detect_package_kind_in_dir(exe_dir: &Path) -> Option<UpdatePackageKind> {
    if exe_dir.join(UNINSTALLER_NAME).is_file() {
        return Some(UpdatePackageKind::WindowsNsis);
    }
    if exe_dir.join("kernel").is_dir() && exe_dir.join("geodata").is_dir() {
        return Some(UpdatePackageKind::WindowsPortable);
    }
    None
}

/// 按当前分发形态启动后台更新：NSIS 执行 `/S /D=<当前目录>`，便携包原地解压覆盖程序与随包资源。
pub(crate) fn launch_update(installer_path: &Path, log_dir: &Path) -> Result<()> {
    if !installer_path.is_file() {
        bail!("未找到已下载的更新包：{}", installer_path.display());
    }
    let current_exe = std::env::current_exe().context("无法确定当前可执行文件路径")?;
    let exe_dir =
        normalize_windows_dir(current_exe.parent().context("当前可执行文件缺少所在目录")?);
    let kind = detect_update_package_kind()
        .context("当前运行目录不支持应用内自动安装，请前往 GitHub Releases 下载")?;
    let _ = fs::create_dir_all(log_dir);
    let log_file = strip_extended_prefix(&log_dir.join("updater.log"));

    match kind {
        UpdatePackageKind::WindowsNsis => launch_nsis_update(installer_path, &exe_dir, &log_file),
        UpdatePackageKind::WindowsPortable => {
            launch_portable_update(installer_path, &exe_dir, &log_file)
        }
        _ => bail!("Windows 不支持当前更新包类型"),
    }
}

// 等待主进程彻底释放 pure-clash.exe / pc-mihomo.exe 镜像锁后再执行静默安装；
// 若 30 秒内主进程未退出则写日志并中止，避免在程序仍运行时覆盖文件；
// 静默安装成功则清理临时安装包并自动拉起新版本，若静默安装失败则记录退出码并打开交互向导兜底。
const NSIS_UPDATE_SCRIPT: &str = "\
$ErrorActionPreference = 'SilentlyContinue'; \
function Write-UpdaterLog([string]$msg) { \
  try { \
    if ($env:PC_UPDATER_LOG) { \
      $enc = New-Object System.Text.UTF8Encoding($false); \
      $line = (Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK') + ' ' + $msg + [Environment]::NewLine; \
      [System.IO.File]::AppendAllText($env:PC_UPDATER_LOG, $line, $enc) \
    } \
  } catch {} \
}; \
$pidVal = [int]$env:PC_UPDATER_PID; \
if ($pidVal -gt 0) { \
  $exited = $false; \
  $deadline = (Get-Date).AddSeconds(30); \
  while ((Get-Date) -lt $deadline) { \
    if (-not (Get-Process -Id $pidVal -ErrorAction SilentlyContinue)) { $exited = $true; break }; \
    Start-Sleep -Milliseconds 150 \
  }; \
  if (-not $exited) { \
    Write-UpdaterLog ('NSIS update aborted: main process (PID ' + $pidVal + ') did not exit within 30s'); \
    exit 1 \
  } \
}; \
Start-Sleep -Milliseconds 400; \
$installer = $env:PC_UPDATER_INSTALLER; \
$installDir = $env:PC_UPDATER_DIR; \
$relaunch = $env:PC_UPDATER_APP; \
$argLine = '/S /D=' + $installDir; \
$proc = Start-Process -FilePath $installer -ArgumentList $argLine -PassThru -Wait; \
if ($proc -and $proc.ExitCode -eq 0) { \
  Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue; \
  if ($relaunch -and (Test-Path -LiteralPath $relaunch)) { \
    Start-Process -FilePath $relaunch \
  } \
} else { \
  $code = if ($proc) { $proc.ExitCode } else { 'unknown' }; \
  Write-UpdaterLog ('NSIS silent install failed (exit code ' + $code + '), falling back to interactive installer'); \
  if ($installer -and (Test-Path -LiteralPath $installer)) { \
    Start-Process -FilePath $installer \
  } \
}";

// 显式校验 ZIP 条目落点防止路径穿越，并使用带短重试的 .NET File.Copy 避开
// PowerShell 通配符坑以及杀软/退出瞬间短暂文件锁；异常写入 updater.log 便于排查。
const PORTABLE_UPDATE_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
function Write-UpdaterLog([string]$msg) { \
  try { \
    if ($env:PC_UPDATER_LOG) { \
      $enc = New-Object System.Text.UTF8Encoding($false); \
      $line = (Get-Date -Format 'yyyy-MM-ddTHH:mm:ssK') + ' ' + $msg + [Environment]::NewLine; \
      [System.IO.File]::AppendAllText($env:PC_UPDATER_LOG, $line, $enc) \
    } \
  } catch {} \
}; \
function Copy-WithRetry([string]$src, [string]$dst) { \
  for ($attempt = 1; $attempt -le 5; $attempt++) { \
    try { \
      [System.IO.File]::Copy($src, $dst, $true); \
      return \
    } catch { \
      if ($attempt -eq 5) { throw }; \
      Start-Sleep -Milliseconds 300 \
    } \
  } \
}; \
$pidVal = [int]$env:PC_UPDATER_PID; \
if ($pidVal -gt 0) { \
  $exited = $false; \
  $deadline = (Get-Date).AddSeconds(30); \
  while ((Get-Date) -lt $deadline) { \
    if (-not (Get-Process -Id $pidVal -ErrorAction SilentlyContinue)) { $exited = $true; break }; \
    Start-Sleep -Milliseconds 150 \
  }; \
  if (-not $exited) { \
    Write-UpdaterLog ('Portable update aborted: main process (PID ' + $pidVal + ') did not exit within 30s'); \
    exit 1 \
  } \
}; \
Start-Sleep -Milliseconds 400; \
$zipPath = $env:PC_UPDATER_ZIP; \
$targetDir = $env:PC_UPDATER_DIR; \
$relaunch = $env:PC_UPDATER_APP; \
$staging = Join-Path $targetDir ('.update-staging-' + [Guid]::NewGuid().ToString('N')); \
$updated = $false; \
try { \
  Add-Type -AssemblyName System.IO.Compression.FileSystem; \
  [void][System.IO.Directory]::CreateDirectory($staging); \
  $stagingFull = [System.IO.Path]::GetFullPath($staging).TrimEnd('\\') + '\\'; \
  $archive = [System.IO.Compression.ZipFile]::OpenRead($zipPath); \
  try { \
    foreach ($entry in $archive.Entries) { \
      if ([string]::IsNullOrEmpty($entry.Name)) { continue }; \
      $dest = [System.IO.Path]::GetFullPath((Join-Path $staging $entry.FullName)); \
      if (-not $dest.StartsWith($stagingFull, [System.StringComparison]::OrdinalIgnoreCase)) { \
        throw 'Unsafe ZIP entry path' \
      }; \
      [void][System.IO.Directory]::CreateDirectory([System.IO.Path]::GetDirectoryName($dest)); \
      [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true) \
    } \
  } finally { \
    $archive.Dispose() \
  }; \
  $payload = Join-Path $staging 'pure-clash'; \
  if (-not (Test-Path -LiteralPath (Join-Path $payload 'pure-clash.exe'))) { $payload = $staging }; \
  if (-not (Test-Path -LiteralPath (Join-Path $payload 'pure-clash.exe'))) { throw 'Missing pure-clash.exe in archive' }; \
  foreach ($fileName in @('pure-clash.exe', 'LICENSE')) { \
    $srcFile = Join-Path $payload $fileName; \
    if (Test-Path -LiteralPath $srcFile) { \
      Copy-WithRetry $srcFile (Join-Path $targetDir $fileName) \
    } \
  }; \
  foreach ($dirName in @('kernel', 'geodata')) { \
    $srcSub = Join-Path $payload $dirName; \
    if (Test-Path -LiteralPath $srcSub) { \
      $srcPrefix = [System.IO.Path]::GetFullPath($srcSub).TrimEnd('\\') + '\\'; \
      $dstSub = Join-Path $targetDir $dirName; \
      foreach ($srcFile in [System.IO.Directory]::GetFiles($srcSub, '*', [System.IO.SearchOption]::AllDirectories)) { \
        $rel = [System.IO.Path]::GetFullPath($srcFile).Substring($srcPrefix.Length); \
        $dstFile = Join-Path $dstSub $rel; \
        [void][System.IO.Directory]::CreateDirectory([System.IO.Path]::GetDirectoryName($dstFile)); \
        Copy-WithRetry $srcFile $dstFile \
      } \
    } \
  }; \
  $updated = $true \
} catch { \
  Write-UpdaterLog ('Portable update failed: ' + $_.Exception.Message) \
} finally { \
  if ($updated) { \
    Remove-Item -LiteralPath $zipPath -Force -ErrorAction SilentlyContinue \
  }; \
  Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue; \
  if ($relaunch -and (Test-Path -LiteralPath $relaunch)) { \
    Start-Process -FilePath $relaunch -ErrorAction SilentlyContinue \
  } \
}";

/// 在无窗口后台进程中等待当前 Pure Clash 退出，再以 NSIS `/S /D=<当前目录>` 静默升级并重启。
///
/// 路径全部经 UTF-16 环境变量传递给内建 Windows PowerShell，避开空格或中文路径的
/// 命令行转义问题；NSIS 约定 `/D=` 必须无引号且位于参数末尾。
fn launch_nsis_update(installer_path: &Path, install_dir: &Path, log_file: &Path) -> Result<()> {
    let installer = strip_extended_prefix(installer_path);
    let relaunch_exe = install_dir.join(APP_EXE_NAME);

    spawn_hidden_powershell(
        NSIS_UPDATE_SCRIPT,
        &[
            ("PC_UPDATER_PID", std::process::id().to_string().into()),
            ("PC_UPDATER_INSTALLER", installer.into_os_string()),
            ("PC_UPDATER_DIR", install_dir.as_os_str().to_os_string()),
            ("PC_UPDATER_APP", relaunch_exe.into_os_string()),
            ("PC_UPDATER_LOG", log_file.as_os_str().to_os_string()),
        ],
    )
}

/// 便携 ZIP 原地升级：主进程退出后在临时目录解包并按白名单覆盖 `pure-clash.exe`、
/// `LICENSE`、`kernel/` 与 `geodata/`，保留 `config/`、`data/`、`log/` 且不写注册表或快捷方式。
fn launch_portable_update(zip_path: &Path, portable_dir: &Path, log_file: &Path) -> Result<()> {
    ensure_dir_writable(portable_dir)?;
    let zip = strip_extended_prefix(zip_path);
    let relaunch_exe = portable_dir.join(APP_EXE_NAME);

    spawn_hidden_powershell(
        PORTABLE_UPDATE_SCRIPT,
        &[
            ("PC_UPDATER_PID", std::process::id().to_string().into()),
            ("PC_UPDATER_ZIP", zip.into_os_string()),
            ("PC_UPDATER_DIR", portable_dir.as_os_str().to_os_string()),
            ("PC_UPDATER_APP", relaunch_exe.into_os_string()),
            ("PC_UPDATER_LOG", log_file.as_os_str().to_os_string()),
        ],
    )
}

fn spawn_hidden_powershell(script: &str, envs: &[(&str, std::ffi::OsString)]) -> Result<()> {
    let powershell = system_powershell_path();
    let mut command = Command::new(&powershell);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    for (key, value) in envs {
        command.env(key, value);
    }
    command
        .spawn()
        .with_context(|| format!("无法启动 Windows 后台更新程序（{}）", powershell.display()))?;
    Ok(())
}

/// 启动便携更新前预检目录可写性，避免退出后因只读目录升级失败。
fn ensure_dir_writable(dir: &Path) -> Result<()> {
    let probe = dir.join(format!(
        ".pure-clash-update-probe-{}",
        Uuid::new_v4().simple()
    ));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .with_context(|| {
            format!(
                "当前便携目录不可写（{}），请移到可写目录后重试",
                dir.display()
            )
        })?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// 优先定位系统目录内建的 Windows PowerShell 5.1，避免受用户 PATH 影响。
fn system_powershell_path() -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("powershell.exe")
}

/// 去掉 `\\?\` 扩展路径前缀与末尾反斜杠，确保 NSIS `/D=` 与 PowerShell 路径拼接正确。
fn normalize_windows_dir(path: &Path) -> PathBuf {
    let stripped = strip_extended_prefix(path);
    let text = stripped.to_string_lossy();
    // 保留形如 `C:\` 的盘符根目录，其余路径去掉末尾分隔符。
    if text.len() > 3 && (text.ends_with('\\') || text.ends_with('/')) {
        PathBuf::from(text.trim_end_matches(['\\', '/']))
    } else {
        stripped
    }
}

fn strip_extended_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_extended_prefix_and_trailing_slashes_for_nsis() {
        assert_eq!(
            normalize_windows_dir(Path::new(r"\\?\C:\Programs\Pure Clash\")),
            PathBuf::from(r"C:\Programs\Pure Clash")
        );
        assert_eq!(
            normalize_windows_dir(Path::new(r"C:\")),
            PathBuf::from(r"C:\")
        );
    }

    #[test]
    fn distinguishes_nsis_portable_and_dev_directories() {
        let root = std::env::temp_dir().join(format!(
            "pure-clash-updater-kind-{}",
            Uuid::new_v4().simple()
        ));
        let dev_dir = root.join("dev");
        let portable_dir = root.join("portable");
        let nsis_dir = root.join("nsis");
        fs::create_dir_all(&dev_dir).unwrap();
        fs::create_dir_all(portable_dir.join("kernel")).unwrap();
        fs::create_dir_all(portable_dir.join("geodata")).unwrap();
        fs::create_dir_all(nsis_dir.join("kernel")).unwrap();
        fs::create_dir_all(nsis_dir.join("geodata")).unwrap();
        fs::write(nsis_dir.join(UNINSTALLER_NAME), b"stub").unwrap();

        assert_eq!(detect_package_kind_in_dir(&dev_dir), None);
        assert_eq!(
            detect_package_kind_in_dir(&portable_dir),
            Some(UpdatePackageKind::WindowsPortable)
        );
        assert_eq!(
            detect_package_kind_in_dir(&nsis_dir),
            Some(UpdatePackageKind::WindowsNsis)
        );

        fs::remove_dir_all(root).unwrap();
    }
}
