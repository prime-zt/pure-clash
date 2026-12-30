//! Windows 系统代理：写入当前用户 `Internet Settings` 注册表并立即生效。
//!
//! 只操作 HKCU，不需要管理员权限；写入后通过 `InternetSetOption` 广播
//! 设置变更与刷新，WinINet/WinHTTP 应用无需重启即可感知新代理。

use anyhow::{Result, anyhow};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::Networking::WinInet::{
    INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use crate::platform::SystemProxySnapshot;

const INTERNET_SETTINGS_PATH: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";

/// 控制写入 Windows 注册表时对 `ProxyOverride` 的操作。
enum ProxyOverrideAction<'a> {
    /// 保持注册表原值不变（用于恢复旧版未接管 `ProxyOverride` 的状态快照）。
    Keep,
    /// 写入指定的绕过列表文本。
    Set(&'a str),
    /// 删除 `ProxyOverride` 键（还原托管前不存在该键的状态）。
    Delete,
}

/// 读取当前用户系统代理状态：(是否开启, 代理服务器地址, 可选 ProxyOverride)。
pub(crate) fn read_system_proxy() -> Result<(bool, String, Option<String>)> {
    let mut key: HKEY = std::ptr::null_mut();
    open_settings_key(KEY_QUERY_VALUE, &mut key)?;
    let outcome = (|| {
        let enabled = read_dword(key, "ProxyEnable").unwrap_or(0) != 0;
        let server = read_optional_string(key, "ProxyServer")
            .unwrap_or(None)
            .unwrap_or_default();
        let override_value = read_optional_string(key, "ProxyOverride")?;
        Ok((enabled, server, override_value))
    })();
    unsafe { RegCloseKey(key) };
    outcome
}

/// 写入当前用户系统代理并立即生效；关闭时 `server` 传空字符串。
fn write_system_proxy(
    enabled: bool,
    server: &str,
    override_action: ProxyOverrideAction<'_>,
) -> Result<()> {
    let mut key: HKEY = std::ptr::null_mut();
    open_settings_key(KEY_SET_VALUE, &mut key)?;
    let outcome = (|| {
        write_dword(key, "ProxyEnable", u32::from(enabled))?;
        write_string(key, "ProxyServer", server)?;
        match override_action {
            ProxyOverrideAction::Keep => Ok(()),
            ProxyOverrideAction::Set(value) => write_string(key, "ProxyOverride", value),
            ProxyOverrideAction::Delete => delete_value(key, "ProxyOverride"),
        }
    })();
    unsafe { RegCloseKey(key) };
    outcome?;
    notify_proxy_changed();
    Ok(())
}

/// 将绕过列表格式化为 Windows `ProxyOverride` 要求的分号分隔文本，自动去空并忽略大小写去重。
pub(crate) fn format_proxy_override(bypass: &[String]) -> String {
    let mut deduped: Vec<&str> = Vec::new();
    for entry in bypass {
        let trimmed = entry.trim();
        if trimmed.is_empty() || trimmed.contains([';', '\r', '\n']) {
            continue;
        }
        if !deduped
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            deduped.push(trimmed);
        }
    }
    deduped.join(";")
}

pub(crate) fn capture_system_proxy() -> Result<SystemProxySnapshot> {
    let (prev_enabled, prev_server, prev_override) = read_system_proxy()?;
    Ok(SystemProxySnapshot {
        managed: true,
        prev_enabled,
        prev_server,
        prev_override,
        override_managed: true,
        linux: None,
    })
}

pub(crate) fn set_system_proxy(server: &str, bypass: &[String]) -> Result<()> {
    let override_value = format_proxy_override(bypass);
    write_system_proxy(true, server, ProxyOverrideAction::Set(&override_value))
}

pub(crate) fn restore_system_proxy(snapshot: &SystemProxySnapshot) -> Result<()> {
    let override_action = if snapshot.override_managed {
        match snapshot.prev_override.as_deref() {
            Some(value) => ProxyOverrideAction::Set(value),
            None => ProxyOverrideAction::Delete,
        }
    } else {
        ProxyOverrideAction::Keep
    };
    write_system_proxy(
        snapshot.prev_enabled,
        &snapshot.prev_server,
        override_action,
    )
}

fn open_settings_key(access: u32, key: &mut HKEY) -> Result<()> {
    let path = wide(INTERNET_SETTINGS_PATH);
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, access, key) };
    if status != ERROR_SUCCESS {
        return Err(anyhow!(
            "打开 Internet Settings 注册表项失败：status={status}"
        ));
    }
    Ok(())
}

fn read_dword(key: HKEY, name: &str) -> Result<u32> {
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            wide(name).as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::addr_of_mut!(value).cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(anyhow!("读取注册表值 {name} 失败：status={status}"));
    }
    Ok(value)
}

/// 按注册表实际长度动态读取 `REG_SZ`，避免长 `ProxyOverride` 超过定长缓冲被截断或报错；
/// 键不存在时返回 `Ok(None)`，便于恢复时区分“原本为空字符串”与“原本无此键”。
fn read_optional_string(key: HKEY, name: &str) -> Result<Option<String>> {
    let wide_name = wide(name);
    let mut size: u32 = 0;
    let probe = unsafe {
        RegQueryValueExW(
            key,
            wide_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if probe == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if probe != ERROR_SUCCESS {
        return Err(anyhow!("读取注册表值 {name} 长度失败：status={probe}"));
    }
    if size == 0 {
        return Ok(Some(String::new()));
    }

    let mut buffer = vec![0u8; size as usize];
    let status = unsafe {
        RegQueryValueExW(
            key,
            wide_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(anyhow!("读取注册表值 {name} 失败：status={status}"));
    }
    let bytes = &buffer[..(size as usize).min(buffer.len())];
    // REG_SZ 以 UTF-16 存储并带结尾 NUL，截掉尾巴后成对解码。
    let pairs: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    Ok(Some(String::from_utf16_lossy(&pairs)))
}

fn write_dword(key: HKEY, name: &str, value: u32) -> Result<()> {
    let status = unsafe {
        RegSetValueExW(
            key,
            wide(name).as_ptr(),
            0,
            REG_DWORD,
            value.to_ne_bytes().as_ptr(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(anyhow!("写入注册表值 {name} 失败：status={status}"));
    }
    Ok(())
}

fn write_string(key: HKEY, name: &str, value: &str) -> Result<()> {
    let mut data = wide(value);
    let status = unsafe {
        RegSetValueExW(
            key,
            wide(name).as_ptr(),
            0,
            REG_SZ,
            data.as_mut_ptr().cast(),
            data.len() as u32 * 2,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(anyhow!("写入注册表值 {name} 失败：status={status}"));
    }
    Ok(())
}

fn delete_value(key: HKEY, name: &str) -> Result<()> {
    let status = unsafe { RegDeleteValueW(key, wide(name).as_ptr()) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        return Err(anyhow!("删除注册表值 {name} 失败：status={status}"));
    }
    Ok(())
}

/// 广播设置变更并要求立即刷新，让系统代理即时生效。
fn notify_proxy_changed() {
    unsafe {
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null_mut(),
            0,
        );
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null_mut(),
            0,
        );
    }
}

/// UTF-16 编码并以 NUL 结尾的 Windows 字符串。
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_windows_proxy_override_and_deduplicates() {
        let bypass = vec![
            "localhost".to_owned(),
            "LOCALHOST".to_owned(),
            " 127.* ".to_owned(),
            "*.bing.com".to_owned(),
            "".to_owned(),
            "bad;entry".to_owned(),
            "<local>".to_owned(),
        ];
        assert_eq!(
            format_proxy_override(&bypass),
            "localhost;127.*;*.bing.com;<local>"
        );
        assert_eq!(format_proxy_override(&[]), "");
    }

    /// 直接操作当前用户注册表的往返验证，仅供手动运行：
    /// `cargo test system_proxy_registry_roundtrip -- --ignored`
    #[test]
    #[ignore = "会短暂修改当前用户的系统代理设置"]
    fn system_proxy_registry_roundtrip() {
        let snapshot = capture_system_proxy().expect("应能捕获系统代理");
        set_system_proxy(
            "127.0.0.1:7899",
            &["localhost".to_owned(), "<local>".to_owned()],
        )
        .expect("应能启用系统代理");
        let current = read_system_proxy().expect("应能读回系统代理");

        // 无论后续断言如何，先恢复用户原有设置再校验结果。
        restore_system_proxy(&snapshot).expect("应能恢复系统代理");
        let restored = read_system_proxy().expect("应能读回恢复结果");

        assert_eq!(
            current,
            (
                true,
                "127.0.0.1:7899".to_string(),
                Some("localhost;<local>".to_string()),
            )
        );
        assert_eq!(
            restored,
            (
                snapshot.prev_enabled,
                snapshot.prev_server,
                snapshot.prev_override,
            )
        );
    }
}
