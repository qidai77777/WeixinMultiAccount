//! 进程操作：枚举、父子过滤、镜像路径、降权启动、结束进程。

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::{
    DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TokenPrimary, TOKEN_ALL_ACCESS,
    TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    TerminateProcess, PROCESS_INFORMATION, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow;

use crate::util::{from_wide, glob_match, to_wide};
use crate::win::ffi::CreateProcessWithTokenW;

/// explorer 代启时拿不到目标 PID，用 -1 语义的 u32::MAX 标记
pub const PID_VIA_EXPLORER: u32 = u32::MAX;

#[derive(Debug, Clone)]
pub struct ProcessEntry {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
}

pub fn snapshot() -> Vec<ProcessEntry> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                out.push(ProcessEntry {
                    pid: entry.th32ProcessID,
                    ppid: entry.th32ParentProcessID,
                    name: from_wide(&entry.szExeFile),
                });
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

/// 按 exe 名通配符枚举 PID（大小写不敏感）
pub fn pids_by_wildcards(wildcards: &[String]) -> Vec<u32> {
    if wildcards.is_empty() {
        return Vec::new();
    }
    snapshot()
        .into_iter()
        .filter(|p| wildcards.iter().any(|w| glob_match(&p.name, w)))
        .map(|p| p.pid)
        .collect()
}

/// 剔除所有后代进程（一个账号的主进程 + 辅助进程会映射同一份账号数据，只保留根进程）
pub fn remove_child_pids(pids: Vec<u32>) -> Vec<u32> {
    if pids.is_empty() {
        return pids;
    }
    let all = snapshot();
    let mut children: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    for p in all {
        children.entry(p.ppid).or_default().push(p.pid);
    }
    let mut removed = std::collections::HashSet::new();
    let mut queue: std::collections::VecDeque<u32> = pids.iter().copied().collect();
    while let Some(pid) = queue.pop_front() {
        if let Some(kids) = children.get(&pid) {
            for &k in kids {
                if removed.insert(k) {
                    queue.push_back(k);
                }
            }
        }
    }
    pids.into_iter().filter(|p| !removed.contains(p)).collect()
}

/// 只保留镜像路径包含关键字的进程
pub fn remove_pids_not_in_path(pids: Vec<u32>, keyword: &str) -> Vec<u32> {
    if keyword.trim().is_empty() {
        return pids;
    }
    let needle = keyword.replace('\\', "/").to_lowercase();
    pids.into_iter()
        .filter(|&pid| {
            image_path(pid)
                .map(|p| p.replace('\\', "/").to_lowercase().contains(&needle))
                .unwrap_or(false)
        })
        .collect()
}

pub fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        Some(from_wide(&buf[..len as usize]))
    }
}

pub fn is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        CloseHandle(h);
        true
    }
}

pub fn terminate(pid: u32) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = TerminateProcess(h, 1);
        CloseHandle(h);
        ok != 0
    }
}

/// 等进程自己退出（最多 `secs` 秒），返回是否已经退出。
pub fn wait_exit(pid: u32, secs: u64) -> bool {
    if pid == 0 {
        return true;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if !is_alive(pid) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// 本进程是否以管理员身份运行（结果缓存）
pub fn is_elevated() -> bool {
    use std::sync::OnceLock;
    static CACHE: OnceLock<bool> = OnceLock::new();
    *CACHE.get_or_init(|| unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        #[repr(C)]
        struct TokenElevation {
            token_is_elevated: u32,
        }
        let mut info = TokenElevation {
            token_is_elevated: 0,
        };
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            token,
            20, // TokenElevation
            &mut info as *mut _ as *mut c_void,
            std::mem::size_of::<TokenElevation>() as u32,
            &mut ret,
        );
        CloseHandle(token);
        ok != 0 && info.token_is_elevated != 0
    })
}

/// **降权启动**：保证微信以普通用户身份运行。
///
/// 1. 本进程非管理员 → 直接 `CreateProcessW`（子进程天然是同完整性）；
/// 2. 本进程是管理员 → 借用 explorer 的令牌 `CreateProcessWithTokenW`；
/// 3. 令牌法失败 → `explorer.exe` 代启（返回 [`PID_VIA_EXPLORER`]）。
pub fn create_process_as_user(exe: &str) -> Result<u32, String> {
    let exe = exe.replace('/', "\\");
    if exe.trim().is_empty() {
        return Err("可执行文件路径为空".into());
    }
    if !std::path::Path::new(&exe).is_file() {
        return Err(format!("找不到程序：{exe}"));
    }
    if !is_elevated() {
        return start_plain(&exe).map_err(|e| format!("启动失败：{e}"));
    }
    match start_with_explorer_token(&exe) {
        Ok(pid) => Ok(pid),
        Err(e) => {
            log::warn!("令牌法启动失败（{e}），改用 explorer 代启");
            start_via_explorer(&exe)
        }
    }
}

fn start_plain(exe: &str) -> Result<u32, String> {
    unsafe {
        let app = to_wide(exe);
        let mut cmd = to_wide(&format!("\"{exe}\""));
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            0,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        );
        if ok == 0 {
            return Err(format!("CreateProcessW 失败，错误码 {}", GetLastError()));
        }
        let pid = pi.dwProcessId;
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        Ok(pid)
    }
}

fn start_with_explorer_token(exe: &str) -> Result<u32, String> {
    unsafe {
        let shell = GetShellWindow();
        if shell.is_null() {
            return Err("GetShellWindow 失败".into());
        }
        let mut explorer_pid = 0u32;
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
            shell,
            &mut explorer_pid,
        );
        if explorer_pid == 0 {
            return Err("取 explorer PID 失败".into());
        }
        let explorer = OpenProcess(PROCESS_QUERY_INFORMATION, 0, explorer_pid);
        if explorer.is_null() {
            return Err("打开 explorer 进程失败".into());
        }
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(explorer, TOKEN_DUPLICATE, &mut token) == 0 {
            CloseHandle(explorer);
            return Err("OpenProcessToken 失败".into());
        }
        let mut primary: HANDLE = std::ptr::null_mut();
        let dup = DuplicateTokenEx(
            token,
            TOKEN_ALL_ACCESS,
            std::ptr::null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        );
        CloseHandle(token);
        CloseHandle(explorer);
        if dup == 0 {
            return Err("DuplicateTokenEx 失败".into());
        }

        let app = to_wide(exe);
        let mut cmd = to_wide(&format!("\"{exe}\""));
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessWithTokenW(
            primary,
            0,
            app.as_ptr(),
            cmd.as_mut_ptr(),
            0,
            std::ptr::null_mut(),
            std::ptr::null(),
            &mut si,
            &mut pi,
        );
        CloseHandle(primary);
        if ok == 0 {
            return Err(format!("CreateProcessWithTokenW 失败，错误码 {}", GetLastError()));
        }
        let pid = pi.dwProcessId;
        CloseHandle(pi.hProcess);
        CloseHandle(pi.hThread);
        Ok(pid)
    }
}

fn start_via_explorer(exe: &str) -> Result<u32, String> {
    std::process::Command::new("explorer.exe")
        .arg(exe)
        .spawn()
        .map(|_| PID_VIA_EXPLORER)
        .map_err(|e| format!("explorer 代启失败：{e}"))
}
