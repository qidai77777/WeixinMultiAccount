//! 读取 exe/dll 的 Windows 文件版本（资源管理器"详细信息"里的文件版本）。

use std::ffi::c_void;
use std::path::Path;

use crate::util::to_wide;
use crate::win::ffi::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};

#[repr(C)]
struct VsFixedFileInfo {
    signature: u32,
    struc_version: u32,
    file_version_ms: u32,
    file_version_ls: u32,
    product_version_ms: u32,
    product_version_ls: u32,
    file_flags_mask: u32,
    file_flags: u32,
    file_os: u32,
    file_type: u32,
    file_subtype: u32,
    file_date_ms: u32,
    file_date_ls: u32,
}

/// 返回形如 `4.1.0.15` 的版本号；读不到返回 None。
pub fn file_version(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let wide = to_wide(&path.to_string_lossy());

    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr() as *mut c_void) == 0 {
            return None;
        }
        let sub = to_wide(r"\");
        let mut out: *mut c_void = std::ptr::null_mut();
        let mut out_len = 0u32;
        if VerQueryValueW(
            buf.as_ptr() as *const c_void,
            sub.as_ptr(),
            &mut out,
            &mut out_len,
        ) == 0
            || out.is_null()
            || (out_len as usize) < std::mem::size_of::<VsFixedFileInfo>()
        {
            return None;
        }
        let info = &*(out as *const VsFixedFileInfo);
        let file_ver = format!(
            "{}.{}.{}.{}",
            (info.file_version_ms >> 16) & 0xFFFF,
            info.file_version_ms & 0xFFFF,
            (info.file_version_ls >> 16) & 0xFFFF,
            info.file_version_ls & 0xFFFF
        );
        if is_plausible(&file_ver) {
            return Some(file_ver);
        }
        let prod_ver = format!(
            "{}.{}.{}.{}",
            (info.product_version_ms >> 16) & 0xFFFF,
            info.product_version_ms & 0xFFFF,
            (info.product_version_ls >> 16) & 0xFFFF,
            info.product_version_ls & 0xFFFF
        );
        if is_plausible(&prod_ver) {
            return Some(prod_ver);
        }
        None
    }
}

fn is_plausible(v: &str) -> bool {
    let p: Vec<u32> = v.split('.').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 4 || p[0] == 0 {
        return false;
    }
    // 排除 x.0.0.0 且 x 极大（那是构建号塞进主版本位的垃圾值）
    !(p[1] == 0 && p[2] == 0 && p[3] == 0 && p[0] >= 1000)
}
