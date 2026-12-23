//! 窗口操作：枚举、按规则匹配、摆位、点击、等待关闭。
//!
//! 规则语义：
//! - 初筛：`ClassNameWildcards`（fnmatch 语义）、`Name/Title`、`ProcessId/PID`，
//!   键前缀 `!` 取反，`OR*` 表示任一子规则命中；
//! - 尾筛：`FinalSelect` 是一组"方法"，每个方法是一组条件（尺寸的 max/min/equals/greater/less），
//!   依次尝试，直到选出唯一一个。

use std::ffi::c_void;

use serde_json::Value;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, PostMessageW, SetWindowPos, ShowWindow, SWP_NOSIZE, SWP_SHOWWINDOW,
    SW_MAXIMIZE, SW_RESTORE, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION,
};

use crate::util::{from_wide, glob_match};
use crate::win::ffi::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};

pub type Hwnd = i64;

pub fn is_window(hwnd: Hwnd) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe { IsWindow(hwnd as HWND) != 0 }
}

pub fn is_visible(hwnd: Hwnd) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe { IsWindowVisible(hwnd as HWND) != 0 }
}

pub fn pid_of(hwnd: Hwnd) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd as HWND, &mut pid);
    }
    pid
}

pub fn class_name(hwnd: Hwnd) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        String::new()
    } else {
        from_wide(&buf[..n as usize])
    }
}

pub fn title(hwnd: Hwnd) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        String::new()
    } else {
        from_wide(&buf[..n as usize])
    }
}

/// (left, top, width, height)
pub fn rect(hwnd: Hwnd) -> (i32, i32, i32, i32) {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetWindowRect(hwnd as HWND, &mut r) };
    if ok == 0 {
        return (0, 0, 0, 0);
    }
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// DWM 视觉边界（不含 Win11 那圈隐形边框）
pub fn visual_rect(hwnd: Hwnd) -> (i32, i32, i32, i32) {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd as HWND,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if ok != 0 {
        return rect(hwnd);
    }
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

pub fn frame_delta(hwnd: Hwnd) -> (i32, i32, i32, i32) {
    let (wx, wy, ww, wh) = rect(hwnd);
    let (vx, vy, vw, vh) = visual_rect(hwnd);
    (vx - wx, vy - wy, (wx + ww) - (vx + vw), (wy + wh) - (vy + vh))
}

pub fn windows_of_pid(pid: u32) -> Vec<Hwnd> {
    let mut all: Vec<Hwnd> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_cb), &mut all as *mut Vec<Hwnd> as LPARAM);
    }
    all.into_iter().filter(|&h| pid_of(h) == pid).collect()
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let list = &mut *(lparam as *mut Vec<Hwnd>);
    list.push(hwnd as i64);
    1
}

// ==================== 规则匹配 ====================

pub fn find_by_rules(pid: u32, rules: &[Value]) -> Vec<Hwnd> {
    let hwnds = windows_of_pid(pid);
    for rule in rules {
        let Some(obj) = rule.as_object() else { continue };
        let mut matched: Vec<Hwnd> = hwnds
            .iter()
            .copied()
            .filter(|&h| matches_rule(h, obj))
            .collect();
        if matched.is_empty() {
            continue;
        }
        if matched.len() > 1 {
            if let Some(methods) = obj.get("FinalSelect").and_then(|v| v.as_array()) {
                for method in methods {
                    let Some(conds) = method.as_object() else {
                        continue;
                    };
                    let mut elected = matched.clone();
                    for (k, v) in conds {
                        elected = final_select(elected, k, v);
                        if elected.len() <= 1 {
                            break;
                        }
                    }
                    if elected.len() == 1 {
                        return elected;
                    }
                }
            }
        }
        if !matched.is_empty() {
            // 多个命中时优先"可见 + 面积大"的窗口（隐藏的同类窗通常不可用）
            matched.sort_by_key(|&h| {
                let vis = if is_visible(h) { 1 } else { 0 };
                (std::cmp::Reverse(vis), -area(h))
            });
            return matched;
        }
    }
    Vec::new()
}

fn area(hwnd: Hwnd) -> i64 {
    let (_, _, w, h) = rect(hwnd);
    w as i64 * h as i64
}

fn matches_rule(hwnd: Hwnd, rule: &serde_json::Map<String, Value>) -> bool {
    for (key, value) in rule {
        let negate = key.starts_with('!');
        let k = if negate { &key[1..] } else { key.as_str() };
        let lower = k.to_ascii_lowercase();
        let mut matched = if lower.starts_with("or") {
            value
                .as_array()
                .map(|arr| {
                    arr.iter().any(|sub| {
                        sub.as_object()
                            .map(|o| matches_rule(hwnd, o))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        } else if lower == "classnamewildcards" || lower == "classnames" || lower == "classname" {
            match_any_wildcard(&class_name(hwnd), value)
        } else if lower == "name" || lower == "title" {
            match_any_wildcard(&title(hwnd), value)
        } else if lower == "processid" || lower == "pid" {
            value.as_u64().map(|v| v as u32) == Some(pid_of(hwnd))
        } else if lower == "finalselect" {
            continue;
        } else {
            // 未知条件（UIA 属性）→ 按"不限制"处理
            continue;
        };
        if negate {
            matched = !matched;
        }
        if !matched {
            return false;
        }
    }
    true
}

fn match_any_wildcard(text: &str, value: &Value) -> bool {
    match value {
        Value::String(s) => glob_match(text, s),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .any(|p| glob_match(text, p)),
        _ => false,
    }
}

fn final_select(candidates: Vec<Hwnd>, key: &str, value: &Value) -> Vec<Hwnd> {
    let negate = key.starts_with('!');
    let k = if negate { &key[1..] } else { key };
    let extreme = k.ends_with("Extreme") || k.ends_with("End");
    let equals = k.ends_with("Equals");
    let greater = k.ends_with("Greater");
    let less = k.ends_with("Less");
    let metric = k
        .replace("Extreme", "")
        .replace("End", "")
        .replace("Equals", "")
        .replace("Greater", "")
        .replace("Less", "");

    let metric_of = |h: Hwnd| -> i64 {
        let (_, _, w, hh) = rect(h);
        if metric.starts_with("Width") {
            w as i64
        } else if metric.starts_with("Height") {
            hh as i64
        } else {
            w as i64 * hh as i64
        }
    };

    let filtered: Vec<Hwnd> = if extreme {
        if candidates.is_empty() {
            return candidates;
        }
        let want_max = value.as_str().map(|s| s.eq_ignore_ascii_case("max")).unwrap_or(false);
        let mut best = if want_max { i64::MIN } else { i64::MAX };
        for &h in &candidates {
            let v = metric_of(h);
            if (want_max && v > best) || (!want_max && v < best) {
                best = v;
            }
        }
        candidates
            .iter()
            .copied()
            .filter(|&h| metric_of(h) == best)
            .collect()
    } else if equals || greater || less {
        let num = value.as_i64().unwrap_or(-1);
        candidates
            .iter()
            .copied()
            .filter(|&h| {
                let v = metric_of(h);
                (equals && v == num) || (greater && v > num) || (less && v < num)
            })
            .collect()
    } else {
        return candidates;
    };

    if !negate {
        return filtered;
    }
    let mut rest = candidates;
    rest.retain(|h| !filtered.contains(h));
    rest
}

/// 等某个 pid 上**新出现**的窗口（排除启动前已存在的），返回 0 表示超时。
pub fn wait_for_new_window(
    pid: u32,
    rules: &[Value],
    exclude: &[Hwnd],
    timeout_secs: u64,
) -> Hwnd {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if !crate::win::proc::is_alive(pid) {
            return 0;
        }
        for h in find_by_rules(pid, rules) {
            if !exclude.contains(&h) && is_visible(h) && !is_offscreen(h) {
                return h;
            }
        }
        if std::time::Instant::now() >= deadline {
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
}

/// 托盘/最小化窗口会被放到 (-32000, -32000)，它们不是可交互窗口
pub fn is_offscreen(hwnd: Hwnd) -> bool {
    let (x, _, _, _) = rect(hwnd);
    x <= -30000
}

/// 兜底：该进程**最小的可用可见窗口**（登录窗远小于主窗）。
///
/// 增加面积上限：若只剩下主窗（已登录），不会误判成登录窗 —— 宁可不点，也不乱点。
pub fn smallest_usable_window(pid: u32, exclude: &[Hwnd]) -> Hwnd {
    let (sw, sh) = screen_size();
    let max_area = (sw as i64 * sh as i64) * 6 / 10;
    let mut list: Vec<Hwnd> = windows_of_pid(pid)
        .into_iter()
        .filter(|&h| {
            is_visible(h) && !exclude.contains(&h) && !is_offscreen(h) && {
                let a = area(h);
                a > 4000 && a < max_area
            }
        })
        .collect();
    list.sort_by_key(|&h| area(h));
    list.first().copied().unwrap_or(0)
}

/// 兜底：该进程最大的可见顶层窗口（类名规则完全不中时用）
pub fn largest_visible_window(pid: u32, exclude: &[Hwnd]) -> Hwnd {
    let mut list: Vec<Hwnd> = windows_of_pid(pid)
        .into_iter()
        .filter(|&h| is_visible(h) && !exclude.contains(&h) && area(h) > 0)
        .collect();
    list.sort_by_key(|&h| -area(h));
    list.first().copied().unwrap_or(0)
}

// ==================== 摆位与交互 ====================

pub fn move_window(hwnd: Hwnd, x: i32, y: i32) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe {
        SetWindowPos(
            hwnd as HWND,
            std::ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_SHOWWINDOW,
        ) != 0
    }
}

pub fn place_window(hwnd: Hwnd, x: i32, y: i32, w: i32, h: i32) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe {
        SetWindowPos(
            hwnd as HWND,
            std::ptr::null_mut(),
            x,
            y,
            w,
            h,
            SWP_SHOWWINDOW,
        ) != 0
    }
}

pub fn maximize(hwnd: Hwnd) -> bool {
    unsafe { ShowWindow(hwnd as HWND, SW_MAXIMIZE) != 0 }
}

pub fn restore(hwnd: Hwnd) -> bool {
    unsafe { ShowWindow(hwnd as HWND, SW_RESTORE) != 0 }
}

/// 抬到最前并尝试置前（后台进程置前可能被系统拒绝，此时至少已抬到顶层）
pub fn bring_to_front(hwnd: Hwnd) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    if hwnd == 0 || !is_window(hwnd) {
        return false;
    }
    unsafe {
        SetWindowPos(
            hwnd as HWND,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        SetForegroundWindow(hwnd as HWND) != 0
    }
}

/// 当前前台窗口
pub fn foreground() -> Hwnd {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    unsafe { GetForegroundWindow() as Hwnd }
}

/// 微信式「标题栏双击」唤出。
///
/// 微信 4.x 是自绘标题栏：托盘图标同名无法区分账号，`ShowWindow`/`SetWindowPos` 又会把
/// Electron 之外的窗口推到"出来了但卡住"的状态。实测最稳的一条是**对着指定 hwnd 的
/// 标题栏连点两下**（作用在目标窗口上，按账号精确）。
pub fn wake_by_titlebar_double_click(hwnd: Hwnd) -> bool {
    if hwnd == 0 || !is_window(hwnd) {
        return false;
    }
    let (_, _, w, _) = rect(hwnd);
    let x = (w.max(40) / 2).min(200);
    for _ in 0..2 {
        click_in_window(hwnd, x, 12);
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    std::thread::sleep(std::time::Duration::from_millis(120));
    is_visible(hwnd)
}

/// 后台点击（客户区坐标，不移动真实鼠标）
pub fn click_in_window(hwnd: Hwnd, cx: i32, cy: i32) -> bool {
    if hwnd == 0 || !is_window(hwnd) {
        return false;
    }
    let lparam = (((cy & 0xFFFF) as isize) << 16) | ((cx & 0xFFFF) as isize);
    unsafe {
        PostMessageW(hwnd as HWND, 0x0201, 1, lparam); // WM_LBUTTONDOWN
        std::thread::sleep(std::time::Duration::from_millis(30));
        PostMessageW(hwnd as HWND, 0x0202, 0, lparam); // WM_LBUTTONUP
    }
    true
}

pub fn close_windows(hwnds: &[Hwnd]) -> Vec<Hwnd> {
    for &h in hwnds {
        if h != 0 && is_window(h) {
            unsafe {
                PostMessageW(h as HWND, WM_CLOSE, 0, 0);
            }
        }
    }
    wait_close(hwnds, 5);
    hwnds
        .iter()
        .copied()
        .filter(|&h| h != 0 && is_window(h))
        .collect()
}

/// 请微信走"系统关机/注销"式的正常退出流程（落盘登录态）。
///
/// 微信 4.x 把 `WM_CLOSE` 当"最小化到托盘"处理，并不会真正退出；而系统关机/注销时发的
/// `WM_QUERYENDSESSION` → `WM_ENDSESSION(TRUE)` 会触发它自己的退出流程。这里把这两条消息
/// 依次投递给该进程的顶层窗口（不抢前台、不移动鼠标）。返回是否至少投递成功一个窗口。
pub fn request_exit(hwnd: Hwnd) -> bool {
    if hwnd == 0 || !is_window(hwnd) {
        return false;
    }
    let pid = pid_of(hwnd);
    let mut targets: Vec<Hwnd> = if pid != 0 {
        windows_of_pid(pid)
    } else {
        Vec::new()
    };
    if !targets.contains(&hwnd) {
        targets.push(hwnd);
    }
    let mut sent = false;
    for &h in &targets {
        if h != 0 && is_window(h) {
            unsafe {
                PostMessageW(h as HWND, WM_QUERYENDSESSION, 0, 0);
            }
            sent = true;
        }
    }
    if !sent {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(150));
    if !is_window(hwnd) || (pid != 0 && !crate::win::proc::is_alive(pid)) {
        return true; // 已经自己退了
    }
    for &h in &targets {
        if h != 0 && is_window(h) {
            unsafe {
                PostMessageW(h as HWND, WM_ENDSESSION, 1, 0);
            }
        }
    }
    true
}

pub fn wait_close(hwnds: &[Hwnd], timeout_secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    loop {
        if hwnds.iter().all(|&h| h == 0 || !is_window(h)) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

pub fn screen_size() -> (i32, i32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics;
    unsafe {
        let w = GetSystemMetrics(0);
        let h = GetSystemMetrics(1);
        (if w > 0 { w } else { 1920 }, if h > 0 { h } else { 1080 })
    }
}

/// 多窗口摆位：每行放得下几个就横排几个，行与行之间按 0.618 的错位量下移。
pub fn layout_positions(n: usize, w: i32, h: i32, sw: i32, sh: i32) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    if n == 0 || w <= 0 || h <= 0 {
        return out;
    }
    let max_col = (sw / w).max(1);
    let per_row = (n as i32).min(max_col) as usize;
    let gap = ((sw - per_row as i32 * w) / (per_row as i32 + 1)).max(0);
    let all_w = per_row as i32 * w + (per_row as i32 - 1) * gap;
    let start_x = (sw - all_w) / 2;
    let start_y = (sh - h) / 2 - 25;
    for i in 0..n {
        let col = (i % per_row) as i32;
        let row = (i / per_row) as i32;
        out.push((
            start_x + col * (w + gap),
            start_y + ((row as f64 - 0.618) * w as f64) as i32,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_centers_first_row() {
        let p = layout_positions(3, 300, 400, 1920, 1080);
        assert_eq!(p.len(), 3);
        assert!(p[0].0 >= 0);
    }
}
