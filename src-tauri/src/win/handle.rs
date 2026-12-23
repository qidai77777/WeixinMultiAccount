//! 句柄操作 —— 互斥体查杀的核心（纯 Win32，不依赖 handle.exe）。
//!
//! 流程：
//! 1. `NtQuerySystemInformation(SystemExtendedHandleInformation)` 枚举系统全部句柄；
//! 2. 只挑目标进程的句柄 → `DuplicateHandle` 复制到本进程 → `NtQueryObject` 问名字/类型；
//! 3. 名字按通配词匹配（`fnmatch(name, wc) || fnmatch(name, "*"+wc+"*")`，因为真实互斥体名带
//!    `\Sessions\1\BaseNamedObjects\` 前缀）；
//! 4. 关闭 = `DuplicateHandle(源进程, 句柄, NULL, NULL, 0, FALSE, DUPLICATE_CLOSE_SOURCE)`。
//!
//! 两个关键设计：
//! - **先问类型再问名字**：`NtQueryObject(ObjectNameInformation)` 在命名管道上会阻塞，
//!   而 `ObjectTypeInformation` 不会。只对 `Mutant` / `File` 查名字，天然避开这个坑；
//! - 保留"已知无互斥体 PID"长期缓存：批量启动时越开越快。

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{CloseHandle, DuplicateHandle, HANDLE};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};

use crate::util::glob_match;
use crate::win::ffi::{
    NtQueryObject, NtQuerySystemInformation, DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS,
    OBJECT_NAME_INFORMATION, OBJECT_TYPE_INFORMATION, STATUS_INFO_LENGTH_MISMATCH,
    SYSTEM_EXTENDED_HANDLE_INFORMATION,
};

#[derive(Debug, Clone)]
pub struct HandleRef {
    pub pid: u32,
    pub handle: usize,
    pub name: String,
    pub kind: String,
}

impl std::fmt::Display for HandleRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "pid={} handle=0x{:x} type={} name={}",
            self.pid, self.handle, self.kind, self.name
        )
    }
}

fn clean_cache() -> &'static Mutex<HashMap<u32, u64>> {
    static CACHE: OnceLock<Mutex<HashMap<u32, u64>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn mark_clean(pids: &[u32]) {
    let now = crate::config::now_ms();
    let mut g = clean_cache().lock().unwrap_or_else(|e| e.into_inner());
    for &p in pids {
        g.insert(p, now);
    }
}

pub fn filter_clean(pids: &[u32]) -> Vec<u32> {
    let g = clean_cache().lock().unwrap_or_else(|e| e.into_inner());
    pids.iter().copied().filter(|p| !g.contains_key(p)).collect()
}

pub fn clean_cache_size() -> usize {
    clean_cache().lock().map(|g| g.len()).unwrap_or(0)
}

/// 找 + 关一步到位（先全部找完再统一关闭，避免关闭导致后续枚举失效）。
pub fn kill_by_name(pids: &[u32], wildcards: &[String], budget_ms: u64) -> usize {
    kill_by_name_ex(pids, wildcards, budget_ms, true)
}

/// 同 [`kill_by_name`]，`use_cache = false` 时不走"已知无互斥体 PID"缓存也不登记。
///
/// 用于"只清某个同名实例的私有句柄"：这类进程之前可能已被登记为干净（比如它作为别的
/// 实例的 pre 进程被扫过），但它自己的实例互斥体/配置文件句柄还在，必须现扫现关。
pub fn kill_by_name_ex(
    pids: &[u32],
    wildcards: &[String],
    budget_ms: u64,
    use_cache: bool,
) -> usize {
    if pids.is_empty() || wildcards.is_empty() {
        return 0;
    }
    let cancel = AtomicBool::new(false);
    let candidates = if use_cache {
        filter_clean(pids)
    } else {
        pids.to_vec()
    };
    if candidates.is_empty() {
        return 0;
    }
    let found = find_handles(&candidates, wildcards, budget_ms, &cancel);
    let closed = close_handles(&found);
    if use_cache {
        let cleaned: Vec<u32> = found.iter().map(|h| h.pid).collect();
        mark_clean(&cleaned);
    }
    closed
}

pub fn find_handles(
    pids: &[u32],
    wildcards: &[String],
    budget_ms: u64,
    cancel: &AtomicBool,
) -> Vec<HandleRef> {
    let mut out = Vec::new();
    if pids.is_empty() {
        return out;
    }
    let Some(buf) = query_handle_table() else {
        return out;
    };
    let pid_filter: HashSet<u32> = pids.iter().copied().collect();
    let ptr = std::mem::size_of::<usize>();
    let entry_size = if ptr == 8 { 40 } else { 28 };
    let header_size = ptr * 2;
    let count = unsafe { *(buf.as_ptr() as *const usize) };
    let deadline = if budget_ms == 0 {
        None
    } else {
        Some(std::time::Instant::now() + std::time::Duration::from_millis(budget_ms))
    };

    let mut procs: HashMap<u32, HANDLE> = HashMap::new();
    let base = buf.as_ptr();

    for i in 0..count {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Some(d) = deadline {
            if std::time::Instant::now() > d {
                log::warn!("[句柄] 本轮超预算，已扫 {i}/{count}，命中 {}", out.len());
                break;
            }
        }
        let off = header_size + i * entry_size;
        let pid = unsafe { *((base.add(off + ptr)) as *const u32) };
        let handle = unsafe { *((base.add(off + ptr * 2)) as *const usize) };
        if handle == 0 || !pid_filter.contains(&pid) {
            continue;
        }
        let proc = match procs.get(&pid) {
            Some(&h) => h,
            None => {
                let h = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
                procs.insert(pid, h);
                h
            }
        };
        if proc.is_null() {
            continue;
        }
        // 类型先问（不会阻塞），只对 Mutant / File 继续问名字
        let Some(kind) = query_unicode(proc, handle, OBJECT_TYPE_INFORMATION) else {
            continue;
        };
        if !(kind.eq_ignore_ascii_case("Mutant") || kind.eq_ignore_ascii_case("File")) {
            continue;
        }
        let Some(name) = query_unicode(proc, handle, OBJECT_NAME_INFORMATION) else {
            continue;
        };
        if match_any(&name, wildcards) {
            out.push(HandleRef {
                pid,
                handle,
                name,
                kind,
            });
        }
    }

    for (_, h) in procs {
        if !h.is_null() {
            unsafe { CloseHandle(h) };
        }
    }
    out
}

pub fn close_handles(items: &[HandleRef]) -> usize {
    if items.is_empty() {
        return 0;
    }
    let mut procs: HashMap<u32, HANDLE> = HashMap::new();
    let mut closed = 0usize;
    for h in items {
        let proc = match procs.get(&h.pid) {
            Some(&p) => p,
            None => {
                let p = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, h.pid) };
                procs.insert(h.pid, p);
                p
            }
        };
        if proc.is_null() {
            continue;
        }
        let ok = unsafe {
            DuplicateHandle(
                proc,
                h.handle as HANDLE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                0,
                DUPLICATE_CLOSE_SOURCE,
            )
        };
        if ok != 0 {
            closed += 1;
        }
    }
    for (_, p) in procs {
        if !p.is_null() {
            unsafe { CloseHandle(p) };
        }
    }
    closed
}

/// 枚举系统句柄表（缓冲不足时按返回长度扩张重试）
fn query_handle_table() -> Option<Vec<u8>> {
    let mut len: u32 = 1 << 20;
    for _ in 0..10 {
        let mut buf = vec![0u8; len as usize];
        let mut ret = 0u32;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_EXTENDED_HANDLE_INFORMATION,
                buf.as_mut_ptr() as *mut c_void,
                len,
                &mut ret,
            )
        };
        if status == 0 {
            return Some(buf);
        }
        if status == STATUS_INFO_LENGTH_MISMATCH {
            len = (len * 4).max(ret + 0x10000);
            continue;
        }
        log::warn!("[句柄] NtQuerySystemInformation 返回 0x{:x}", status as u32);
        return None;
    }
    None
}

/// 复制句柄到本进程 → 读出 UNICODE_STRING → 关掉副本
fn query_unicode(proc: HANDLE, handle: usize, class: u32) -> Option<String> {
    let mut dup: HANDLE = std::ptr::null_mut();
    let ok = unsafe {
        DuplicateHandle(
            proc,
            handle as HANDLE,
            GetCurrentProcess(),
            &mut dup,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 || dup.is_null() {
        return None;
    }
    let result = query_unicode_inner(dup, class);
    unsafe { CloseHandle(dup) };
    result
}

fn query_unicode_inner(dup: HANDLE, class: u32) -> Option<String> {
    let mut size: u32 = if class == OBJECT_NAME_INFORMATION {
        0x2000
    } else {
        0x400
    };
    for _ in 0..4 {
        let mut buf = vec![0u8; size as usize];
        let mut ret = 0u32;
        let status = unsafe {
            NtQueryObject(
                dup,
                class,
                buf.as_mut_ptr() as *mut c_void,
                size,
                &mut ret,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            size = (size * 4).max(ret + 0x40);
            continue;
        }
        if status != 0 {
            return None;
        }
        let length = u16::from_le_bytes([buf[0], buf[1]]) as usize;
        if length == 0 {
            return None;
        }
        let ptr_size = std::mem::size_of::<usize>();
        let buf_off = if ptr_size == 8 { 8 } else { 4 };
        let str_ptr = unsafe {
            *((buf.as_ptr().add(buf_off)) as *const *const u16)
        };
        if str_ptr.is_null() {
            return None;
        }
        let chars = length / 2;
        let slice = unsafe { std::slice::from_raw_parts(str_ptr, chars) };
        return Some(String::from_utf16_lossy(slice));
    }
    None
}

/// 通配匹配：完全匹配 或 包含匹配（真实互斥体名带 `\Sessions\1\BaseNamedObjects\` 前缀）
pub fn match_any(name: &str, wildcards: &[String]) -> bool {
    wildcards.iter().any(|wc| {
        if wc.is_empty() {
            return false;
        }
        glob_match(name, wc) || glob_match(name, &format!("*{wc}*"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_matches_prefixed_names() {
        let wc = vec!["XWeChat_App_Instance_Identity_Mutex_Name".to_string()];
        assert!(match_any(
            r"\Sessions\1\BaseNamedObjects\XWeChat_App_Instance_Identity_Mutex_Name",
            &wc
        ));
        assert!(!match_any(r"\Sessions\1\BaseNamedObjects\Other", &wc));
    }
}
