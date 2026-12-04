//! 少量 Win32 API 的原生声明。
//!
//! `windows-sys` 已经覆盖大部分常用函数；这里只补它没有（或版本间路径不稳定）的几个：
//! ntdll 的句柄枚举、advapi32 的 `CreateProcessWithTokenW`、version.dll 的版本资源、dwmapi 的视觉边界。

#![allow(non_snake_case)]

use core::ffi::c_void;

pub type HANDLE = *mut c_void;
pub type HWND = *mut c_void;

pub const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
pub const SYSTEM_EXTENDED_HANDLE_INFORMATION: u32 = 64;
pub const OBJECT_NAME_INFORMATION: u32 = 1;
pub const OBJECT_TYPE_INFORMATION: u32 = 2;

pub const PROCESS_DUP_HANDLE: u32 = 0x0040;
pub const DUPLICATE_CLOSE_SOURCE: u32 = 0x0001;
pub const DUPLICATE_SAME_ACCESS: u32 = 0x0002;

#[link(name = "ntdll")]
extern "system" {
    pub fn NtQuerySystemInformation(
        class: u32,
        buffer: *mut c_void,
        len: u32,
        ret_len: *mut u32,
    ) -> i32;

    pub fn NtQueryObject(
        handle: HANDLE,
        class: u32,
        buffer: *mut c_void,
        len: u32,
        ret_len: *mut u32,
    ) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    pub fn CreateProcessWithTokenW(
        token: HANDLE,
        logon_flags: u32,
        app_name: *const u16,
        cmd_line: *mut u16,
        creation_flags: u32,
        env: *mut c_void,
        current_dir: *const u16,
        startup_info: *mut windows_sys::Win32::System::Threading::STARTUPINFOW,
        process_info: *mut windows_sys::Win32::System::Threading::PROCESS_INFORMATION,
    ) -> i32;
}

#[link(name = "version")]
extern "system" {
    pub fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    pub fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut c_void) -> i32;
    pub fn VerQueryValueW(
        block: *const c_void,
        sub_block: *const u16,
        out: *mut *mut c_void,
        out_len: *mut u32,
    ) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    pub fn DwmGetWindowAttribute(hwnd: HWND, attr: u32, pv: *mut c_void, size: u32) -> i32;
}

pub const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
