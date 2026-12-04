//! 进程虚拟内存里已映射文件的枚举。
//!
//! 微信 4.x 每个账号进程会把 `xwechat_files\<wxid>\db_storage\...` 下的数据库
//! mmap 进自己的地址空间；据此可以在「不是本程序启动」的情况下反查 pid → 账号，
//! 用于恢复运行态、读取昵称与头像缓存。

use std::collections::HashMap;
use std::ffi::c_void;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{
    VirtualQueryEx, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEMORY_BASIC_INFORMATION,
};
use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

use crate::util::from_wide;

/// 枚举某个进程里所有「有名字的映射文件」路径（设备路径形式，如
/// `\Device\HarddiskVolume3\...\xwechat_files\wxid_x\db_storage\contact\contact.db`）。
pub fn mapped_files(pid: u32) -> Vec<String> {
    let mut out = Vec::new();
    if pid == 0 {
        return out;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if h.is_null() {
            return out;
        }
        let mut addr: usize = 0;
        let mut buf = vec![0u16; 1024];
        while addr < 0x7fff_ffff_ffff {
            let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            let got = VirtualQueryEx(
                h,
                addr as *const c_void,
                &mut mbi,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            );
            if got == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize.max(0x1000);
            if mbi.State == MEM_COMMIT && (mbi.Type == MEM_MAPPED || mbi.Type == MEM_IMAGE) {
                let n = K32GetMappedFileNameW(
                    h,
                    mbi.BaseAddress,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                );
                if n > 0 {
                    out.push(from_wide(&buf[..n as usize]));
                }
            }
            let next = base.saturating_add(size);
            if next <= addr {
                break;
            }
            addr = next;
        }
        CloseHandle(h);
    }
    out
}

/// 从映射路径里提取 `xwechat_files\<account>\...` 的 account 段。
pub fn account_in_path(path: &str, data_dir_name: &str) -> Option<String> {
    if data_dir_name.is_empty() {
        return None;
    }
    let lower = path.to_lowercase();
    let marker = format!("\\{}\\", data_dir_name.to_lowercase());
    let i = lower.find(&marker)?;
    let rest = &path[i + marker.len()..];
    let acc = rest.split('\\').next().unwrap_or("").trim();
    if acc.is_empty() || acc.eq_ignore_ascii_case("all_users") {
        return None;
    }
    Some(acc.to_string())
}

fn parse_utf8_id(data: &[u8], start: usize) -> Option<String> {
    let mut end = start;
    while end < data.len() && end - start < 80 {
        let b = data[end];
        if b.is_ascii_alphanumeric() || b == b'_' {
            end += 1;
        } else {
            break;
        }
    }
    if end - start < 6 {
        return None;
    }
    std::str::from_utf8(&data[start..end]).ok().map(|s| s.to_string())
}

fn parse_utf16_id(data: &[u8], start: usize) -> Option<String> {
    let mut out = String::new();
    let mut i = start;
    while i + 1 < data.len() && out.len() < 80 {
        let lo = data[i];
        let hi = data[i + 1];
        if hi != 0 || !(lo.is_ascii_alphanumeric() || lo == b'_') {
            break;
        }
        out.push(lo as char);
        i += 2;
    }
    if out.len() < 6 {
        None
    } else {
        Some(out)
    }
}

fn find_account(data: &[u8], candidates: &HashMap<String, String>) -> Option<String> {
    const N1: &[u8] = b"wxid_";
    const N2: &[u8] = b"w\x00x\x00i\x00d\x00_\x00";
    let mut i = 0;
    while i + N1.len() <= data.len() {
        if &data[i..i + N1.len()] == N1 {
            if let Some(id) = parse_utf8_id(data, i) {
                if let Some(hit) = candidates.get(&id.to_lowercase()) {
                    return Some(hit.clone());
                }
            }
        }
        if i + N2.len() <= data.len() && &data[i..i + N2.len()] == N2 {
            if let Some(id) = parse_utf16_id(data, i) {
                if let Some(hit) = candidates.get(&id.to_lowercase()) {
                    return Some(hit.clone());
                }
            }
        }
        i += 1;
    }
    None
}

/// 兜底：在进程可读内存里扫 `wxid_xxx`，命中已知账号即返回。
/// 用于数据库没有以映射文件形式出现、但进程里仍保留账号路径/配置的情况。
pub fn scan_accounts(pid: u32, candidates: &HashMap<String, String>) -> Option<String> {
    if pid == 0 || candidates.is_empty() {
        return None;
    }
    const CHUNK: usize = 1 << 20;
    const OVERLAP: usize = 160;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut addr: usize = 0;
        let mut buf = vec![0u8; CHUNK + OVERLAP];
        let mut carry = 0usize;
        let mut found = None;
        while addr < 0x7fff_ffff_ffff {
            let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            let got = VirtualQueryEx(
                h,
                addr as *const c_void,
                &mut mbi,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            );
            if got == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize.max(0x1000);
            let guard = mbi.Protect & 0x100;
            let noaccess = mbi.Protect & 0x01;
            if mbi.State == MEM_COMMIT && guard == 0 && noaccess == 0 {
                let mut off = 0usize;
                while off < size {
                    let n = CHUNK.min(size - off);
                    let mut read = 0usize;
                    let ok = ReadProcessMemory(
                        h,
                        (base + off) as *const c_void,
                        buf.as_mut_ptr().add(carry) as *mut c_void,
                        n,
                        &mut read,
                    );
                    if ok != 0 && read > 0 {
                        let total = carry + read;
                        if let Some(a) = find_account(&buf[..total], candidates) {
                            found = Some(a);
                            break;
                        }
                        carry = OVERLAP.min(total);
                        buf.copy_within(total - carry..total, 0);
                    } else {
                        carry = 0;
                    }
                    off += n;
                }
            }
            if found.is_some() {
                break;
            }
            let next = base.saturating_add(size);
            if next <= addr {
                break;
            }
            addr = next;
        }
        CloseHandle(h);
        found
    }
}
