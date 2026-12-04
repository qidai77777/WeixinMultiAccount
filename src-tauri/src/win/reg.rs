//! 注册表读取（只读，用于路径探测）。

use std::ffi::c_void;

use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};

use crate::util::to_wide;

pub fn read_string(root: *mut c_void, sub_key: &str, value: &str) -> Option<String> {
    let sub = to_wide(sub_key);
    let val = to_wide(value);
    let mut buf = vec![0u8; 4096];
    let mut len = buf.len() as u32;
    let mut ty = 0u32;
    let status = unsafe {
        RegGetValueW(
            root,
            sub.as_ptr(),
            val.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            &mut ty,
            buf.as_mut_ptr() as *mut c_void,
            &mut len,
        )
    };
    if status != 0 {
        return None;
    }
    let wide: Vec<u16> = buf[..len as usize]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    if wide.is_empty() {
        return None;
    }
    Some(String::from_utf16_lossy(&wide).trim().to_string())
}

/// 微信 4.x 安装路径：HKCU 优先，其次卸载项（InstallLocation / DisplayIcon）。
pub fn weixin_install_path() -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();

    if let Some(v) = read_string(HKEY_CURRENT_USER, r"Software\Tencent\Weixin", "InstallPath") {
        candidates.push(v);
    }
    const UNINSTALL: &str =
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Weixin";
    if let Some(v) = read_string(HKEY_LOCAL_MACHINE, UNINSTALL, "InstallLocation") {
        candidates.push(v);
    }
    if let Some(v) = read_string(HKEY_LOCAL_MACHINE, UNINSTALL, "DisplayIcon") {
        // "C:\...\Weixin.exe,0" → 去掉图标序号
        candidates.push(v.split(',').next().unwrap_or(&v).to_string());
    }

    for c in candidates {
        let p = std::path::Path::new(&c);
        if p.is_file() {
            return Some(c);
        }
        if p.is_dir() {
            let exe = p.join("Weixin.exe");
            if exe.is_file() {
                return Some(exe.to_string_lossy().to_string());
            }
        }
    }
    None
}
