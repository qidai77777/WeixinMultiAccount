//! 微信 4.x 资料补全：昵称（UI Automation）与头像（本地 `all_users\head_imgs` 缓存）。
//!
//! 微信 4.x 的头像缓存按「登录账号」分目录：`<data_dir>\all_users\head_imgs\<hash>\<hash>`。
//! 目录名不是 wxid，但目录的创建/修改时间与账号数据目录高度同步，因此用时间最近匹配
//! 把 `账号 → 头像目录` 绑定下来并写入 SwAccData（`avatar_dir`），之后离线也能出图。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use serde::Serialize;
use serde_json::{Map, Value};
use windows::core::IUnknown;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants,
};

use crate::account::{self, RuntimeMap};
use crate::config::{Config, SwConfig};
use crate::win::{mem, proc, window};

#[derive(Debug, Clone, Serialize)]
pub struct AvatarPayload {
    pub data: String,
    pub ver: u64,
}

fn json_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn head_root(cfg: &SwConfig) -> PathBuf {
    Path::new(&cfg.data_dir)
        .join("all_users")
        .join("head_imgs")
}

fn diff_secs(a: SystemTime, b: SystemTime) -> u64 {
    a.duration_since(b)
        .map(|d| d.as_secs())
        .unwrap_or_else(|e| e.duration().as_secs())
}

fn is_image(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut h = [0u8; 12];
    let n = f.read(&mut h).unwrap_or(0);
    if n < 4 {
        return false;
    }
    (h[0] == 0xFF && h[1] == 0xD8 && h[2] == 0xFF)
        || (h[0] == 0x89 && h[1] == 0x50 && h[2] == 0x4E && h[3] == 0x47)
        || (h[0] == b'G' && h[1] == b'I' && h[2] == b'F')
        || (n >= 12 && &h[0..4] == b"RIFF" && &h[8..12] == b"WEBP")
}

fn mime_of(path: &Path) -> &'static str {
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return "image/jpeg",
    };
    use std::io::Read;
    let mut h = [0u8; 12];
    let n = f.read(&mut h).unwrap_or(0);
    if n >= 4 && h[0] == 0x89 && h[1] == 0x50 {
        return "image/png";
    }
    if n >= 12 && &h[0..4] == b"RIFF" && &h[8..12] == b"WEBP" {
        return "image/webp";
    }
    if n >= 3 && h[0] == b'G' && h[1] == b'I' && h[2] == b'F' {
        return "image/gif";
    }
    "image/jpeg"
}

/// 返回目录里最新的一张头像图（path, ver, size）。
fn newest_image(dir: &Path) -> Option<(PathBuf, u64, u64)> {
    let mut best: Option<(PathBuf, u64, u64, SystemTime)> = None;
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let Ok(md) = e.metadata() else { continue };
        if !md.is_file() || md.len() < 1024 || !is_image(&p) {
            continue;
        }
        let modified = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let secs = modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let ver = (secs << 20) ^ md.len();
        if best
            .as_ref()
            .map(|(_, _, size, t)| md.len() > *size || (md.len() == *size && modified > *t))
            .unwrap_or(true)
        {
            best = Some((p, ver, md.len(), modified));
        }
    }
    best.map(|(p, v, s, _)| (p, v, s))
}

fn avatar_file(cfg: &SwConfig, dir_name: &str) -> Option<(PathBuf, u64)> {
    if dir_name.trim().is_empty() {
        return None;
    }
    let dir = head_root(cfg).join(dir_name);
    let (p, ver, _) = newest_image(&dir)?;
    Some((p, ver))
}

/// 给 AccountView 用的版本号：0 表示没有可用头像。
pub fn avatar_ver(cfg: &SwConfig, data: &Value) -> u64 {
    let dir = json_str(data, "avatar_dir");
    avatar_file(cfg, &dir).map(|(_, v)| v).unwrap_or(0)
}

fn cache() -> &'static Mutex<HashMap<String, (u64, String)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (u64, String)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn account_avatar(config: &Config, cfg: &SwConfig, acc: &str) -> Option<AvatarPayload> {
    let data = config.acc_map().get(acc).cloned().unwrap_or_else(|| Value::Object(Map::new()));
    let dir = json_str(&data, "avatar_dir");
    let (path, ver) = avatar_file(cfg, &dir)?;
    let key = path.to_string_lossy().to_string();
    if let Ok(guard) = cache().lock() {
        if let Some((v, s)) = guard.get(&key) {
            if *v == ver {
                return Some(AvatarPayload {
                    data: s.clone(),
                    ver,
                });
            }
        }
    }
    let bytes = fs::read(&path).ok()?;
    let url = format!(
        "data:{};base64,{}",
        mime_of(&path),
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    );
    if let Ok(mut guard) = cache().lock() {
        guard.insert(key, (ver, url.clone()));
    }
    Some(AvatarPayload { data: url, ver })
}

// ==================== pid → 账号 ====================

fn mapped_cache() -> &'static Mutex<Option<(Instant, HashMap<u32, String>)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, HashMap<u32, String>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn mapped_accounts(cfg: &SwConfig, force: bool) -> HashMap<u32, String> {    if !force {
        if let Ok(guard) = mapped_cache().lock() {
            if let Some((t, map)) = guard.as_ref() {
                if t.elapsed() < Duration::from_secs(30) {
                    return map.clone();
                }
            }
        }
    }
    let data_name = Path::new(&cfg.data_dir)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut out = HashMap::new();
    if !data_name.is_empty() {
        let mut candidates: HashMap<String, String> = HashMap::new();
        let mut coexist: HashMap<String, String> = HashMap::new();
        for (id, kind) in account::scan_ids(cfg) {
            if kind == "origin" {
                candidates.insert(id.to_lowercase(), id);
            } else {
                coexist.insert(id.to_lowercase(), id);
            }
        }
        for pid in account::weixin_pids(cfg) {
            let mut hit = proc::image_path(pid)
                .and_then(|p| {
                    Path::new(&p)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                })
                .and_then(|name| coexist.get(&name.to_lowercase()).cloned());
            if hit.is_none() {
                for p in mem::mapped_files(pid) {
                    if let Some(acc) = mem::account_in_path(&p, &data_name) {
                        if Path::new(&cfg.data_dir).join(&acc).is_dir() {
                            hit = Some(acc);
                            break;
                        }
                    }
                }
            }
            if hit.is_none() {
                hit = mem::scan_accounts(pid, &candidates);
            }
            if let Some(acc) = hit {
                out.insert(pid, acc);
            }
        }
    }
    if let Ok(mut guard) = mapped_cache().lock() {
        *guard = Some((Instant::now(), out.clone()));
    }
    out
}

/// 从一个运行中的微信进程反查它实际登录的数据目录（wxid）。
/// 共存 exe 的账号 id 是 `Weixi1.exe`，头像缓存却按 wxid 数据目录组织，
/// 所以需要额外拿到进程对应的 wxid，才能复用原生账号的头像匹配逻辑。
fn origin_for_pid(cfg: &SwConfig, pid: u32) -> Option<String> {
    let data_name = Path::new(&cfg.data_dir)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    if data_name.is_empty() {
        return None;
    }
    for p in mem::mapped_files(pid) {
        if let Some(acc) = mem::account_in_path(&p, &data_name) {
            if Path::new(&cfg.data_dir).join(&acc).is_dir() {
                return Some(acc);
            }
        }
    }
    let candidates: HashMap<String, String> = account::scan_ids(cfg)
        .into_iter()
        .filter(|(_, kind)| kind == "origin")
        .map(|(id, _)| (id.to_lowercase(), id))
        .collect();
    mem::scan_accounts(pid, &candidates)
}

fn main_hwnd(cfg: &SwConfig, pid: u32) -> Option<i64> {
    let version = crate::weixin::version_of(&cfg.inst_path)
        .map(|v| crate::weixin::short_version(&v))
        .unwrap_or_default();
    let rules = crate::weixin::wnd_rules("main", &version);
    let hits = window::find_by_rules(pid, &rules);
    if let Some(&h) = hits.first() {
        return Some(h);
    }
    // 规则没命中（例如版本档案差异）时，退回按 Win32 类名/标题找最大的 Qt 窗口
    let mut best: Option<(i64, i64)> = None;
    for h in window::windows_of_pid(pid) {
        let class = window::class_name(h);
        if !class.starts_with("Qt") {
            continue;
        }
        if !window::title(h).contains("微信") {
            continue;
        }
        let (_, _, w, hh) = window::rect(h);
        let area = (w.max(0) as i64) * (hh.max(0) as i64);
        if best.map(|(_, a)| area > a).unwrap_or(true) {
            best = Some((h, area));
        }
    }
    best.map(|(h, _)| h)
}

// ==================== 昵称（UIA） ====================

fn uia() -> Option<IUIAutomation> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        CoCreateInstance::<_, IUIAutomation>(
            &CUIAutomation,
            None::<&IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
        .ok()
    }
}

/// 读微信主窗口左上角「自己的头像按钮」的 Name，即当前账号昵称。
pub fn nickname_of_window(hwnd: i64) -> Option<String> {
    if hwnd == 0 || !window::is_window(hwnd) {
        return None;
    }
    let auto = uia()?;
    unsafe {
        let root = auto.ElementFromHandle(HWND(hwnd as _)).ok()?;
        let cond = auto.CreateTrueCondition().ok()?;
        let arr = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let n = arr.Length().ok()?;
        for i in 0..n {
            let el = match arr.GetElement(i) {
                Ok(e) => e,
                Err(_) => continue,
            };
            let class = el
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            if class != "mmui::ContactHeadView" {
                continue;
            }
            let name = el
                .CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let name = name.trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn read_stamp() -> &'static Mutex<HashMap<String, Instant>> {
    static LAST: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(HashMap::new()))
}

fn should_read(acc: &str, force: bool) -> bool {
    if force {
        return true;
    }
    match read_stamp().lock() {
        Ok(g) => g
            .get(acc)
            .map(|t| t.elapsed() >= Duration::from_secs(60))
            .unwrap_or(true),
        Err(_) => true,
    }
}

fn mark_read(acc: &str) {
    if let Ok(mut g) = read_stamp().lock() {
        g.insert(acc.to_string(), Instant::now());
    }
}

// ==================== 头像目录匹配 ====================

fn assign_avatar_dirs(
    cfg: &SwConfig,
    acc_map: &Map<String, Value>,
) -> Vec<(String, String)> {
    let root = head_root(cfg);
    let mut dirs: Vec<(String, SystemTime, SystemTime)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if !p.is_dir() || name == "0" {
                continue;
            }
            if newest_image(&p).is_none() {
                continue;
            }
            let Ok(md) = fs::metadata(&p) else { continue };
            dirs.push((
                name,
                md.created().unwrap_or(SystemTime::UNIX_EPOCH),
                md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            ));
        }
    }
    if dirs.is_empty() {
        return Vec::new();
    }

    let mut claimed: HashSet<String> = HashSet::new();
    let mut need: Vec<(String, SystemTime, SystemTime)> = Vec::new();
    for (id, kind) in account::scan_ids(cfg) {
        if kind != "origin" || !Path::new(&cfg.data_dir).join(&id).is_dir() {
            continue;
        }
        let data = acc_map.get(&id).cloned().unwrap_or_else(|| Value::Object(Map::new()));
        let stored = json_str(&data, "avatar_dir");
        if !stored.is_empty() && avatar_file(cfg, &stored).is_some() {
            claimed.insert(stored);
            continue;
        }
        let p = Path::new(&cfg.data_dir).join(&id);
        let Ok(md) = fs::metadata(&p) else { continue };
        need.push((
            id,
            md.created().unwrap_or(SystemTime::UNIX_EPOCH),
            md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        ));
    }

    let mut pairs: Vec<(u64, String, String)> = Vec::new();
    for (id, created, modified) in &need {
        for (dir, dc, dm) in &dirs {
            if claimed.contains(dir) {
                continue;
            }
            let score = diff_secs(*created, *dc).min(diff_secs(*modified, *dm));
            if score <= 7 * 24 * 3600 {
                pairs.push((score, id.clone(), dir.clone()));
            }
        }
    }
    pairs.sort_by_key(|(s, _, _)| *s);

    let mut out = Vec::new();
    let mut assigned: HashSet<String> = HashSet::new();
    for (_, id, dir) in pairs {
        if assigned.contains(&id) || claimed.contains(&dir) {
            continue;
        }
        assigned.insert(id.clone());
        claimed.insert(dir.clone());
        out.push((id, dir));
    }
    out
}

// ==================== 对外同步 ====================

/// 补全运行态 / 昵称 / 头像目录；返回是否写入了配置。
pub fn sync(config: &Config, cfg: &SwConfig, runtime: &RuntimeMap, force: bool) -> bool {
    let mapped = mapped_accounts(cfg, force);
    let mut changed = false;

    let mut rt_snapshot: HashMap<String, account::Runtime> = HashMap::new();
    if let Ok(mut rt) = runtime.lock() {
        for (pid, acc) in &mapped {
            if let Some(hwnd) = main_hwnd(cfg, *pid) {
                let e = rt.entry(acc.clone()).or_default();
                if e.pid != *pid || e.hwnd != hwnd {
                    e.pid = *pid;
                    e.hwnd = hwnd;
                    changed = true;
                }
            }
        }
        rt_snapshot = rt.clone();
    }

    let acc_map = config.acc_map();
    let coexist_ids: HashSet<String> = account::scan_ids(cfg)
        .into_iter()
        .filter(|(_, kind)| kind == "coexist")
        .map(|(id, _)| id.to_lowercase())
        .collect();

    // 共存 exe → 实际 wxid：绑定后才能复用原生账号的头像目录
    for (pid, acc) in &mapped {
        if !coexist_ids.contains(&acc.to_lowercase()) {
            continue;
        }
        let Some(r) = rt_snapshot.get(acc) else { continue };
        if r.hwnd == 0 || !window::is_window(r.hwnd) {
            continue;
        }
        let stored = acc_map
            .get(acc)
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        let old_wxid = json_str(&stored, "wxid");
        let wxid = if old_wxid.is_empty() || force || should_read(acc, false) {
            origin_for_pid(cfg, *pid).unwrap_or_else(|| old_wxid.clone())
        } else {
            old_wxid.clone()
        };
        if wxid.is_empty() {
            continue;
        }

        let mut patch = Map::new();
        let wxid_changed = !old_wxid.is_empty() && old_wxid != wxid;
        if old_wxid != wxid {
            patch.insert("wxid".into(), Value::String(wxid.clone()));
        }
        let src = acc_map
            .get(&wxid)
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        let src_avatar = json_str(&src, "avatar_dir");
        let cur_avatar = json_str(&stored, "avatar_dir");
        if !src_avatar.is_empty() && (cur_avatar.is_empty() || wxid_changed) {
            patch.insert("avatar_dir".into(), Value::String(src_avatar));
        }
        let src_name = json_str(&src, "nickname");
        if wxid_changed {
            // 换了登录账号，旧昵称不能继续沿用；下一轮 UIA 会补新值。
            patch.insert(
                "nickname".into(),
                if src_name.is_empty() {
                    Value::Null
                } else {
                    Value::String(src_name)
                },
            );
        } else if json_str(&stored, "nickname").is_empty() && !src_name.is_empty() {
            patch.insert("nickname".into(), Value::String(src_name));
        }
        if patch.is_empty() {
            continue;
        }
        if config.update_acc(acc, patch).is_ok() {
            config.log("INFO", format!("[资料] {acc} 绑定 wxid → {wxid}"));
            changed = true;
        }
    }

    let coexist_wxid: HashMap<String, String> = config
        .acc_map()
        .into_iter()
        .filter(|(id, _)| coexist_ids.contains(&id.to_lowercase()))
        .filter_map(|(id, data)| {
            let wxid = json_str(&data, "wxid");
            (!wxid.is_empty()).then_some((id, wxid))
        })
        .collect();

    // 已从列表移除的本地账号如果又被登录（原生或独立实例），重新恢复显示。
    for (acc, r) in &rt_snapshot {
        if r.hwnd == 0 || !window::is_window(r.hwnd) {
            continue;
        }
        let wxid = if coexist_ids.contains(&acc.to_lowercase()) {
            coexist_wxid.get(acc).cloned()
        } else if acc.to_ascii_lowercase().starts_with("wxid") {
            Some(acc.clone())
        } else {
            None
        };
        let Some(wxid) = wxid else { continue };
        let deleted = acc_map
            .get(&wxid)
            .map(|v| {
                v.get("deleted")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if deleted {
            let mut patch = Map::new();
            patch.insert("deleted".into(), Value::Bool(false));
            if config.update_acc(&wxid, patch).is_ok() {
                changed = true;
            }
        }
    }

    for (acc, r) in &rt_snapshot {
        if r.hwnd == 0 || !window::is_window(r.hwnd) || !should_read(acc, force) {
            continue;
        }
        mark_read(acc);
        let Some(name) = nickname_of_window(r.hwnd) else {
            continue;
        };
        let old = acc_map
            .get(acc)
            .map(|v| json_str(v, "nickname"))
            .unwrap_or_default();
        if old != name {
            let mut patch = Map::new();
            patch.insert("nickname".into(), Value::String(name.clone()));
            if config.update_acc(acc, patch).is_ok() {
                config.log("INFO", format!("[资料] {acc} 昵称 → {name}"));
                changed = true;
            }
        }
        // 共存实例和原生记录是同一个 wxid：把 UIA 读到的昵称回写到原生记录，
        // 保证合并后的账号卡同时有昵称和头像。
        if let Some(wxid) = coexist_wxid.get(acc) {
            let native_name = json_str(&config.acc_entry(wxid), "nickname");
            if native_name != name {
                let mut patch = Map::new();
                patch.insert("nickname".into(), Value::String(name.clone()));
                if config.update_acc(wxid, patch).is_ok() {
                    config.log("INFO", format!("[资料] {wxid} 昵称 ← 共存 {acc}"));
                    changed = true;
                }
            }
        }
    }

    for (acc, dir) in assign_avatar_dirs(cfg, &config.acc_map()) {
        let mut patch = Map::new();
        patch.insert("avatar_dir".into(), Value::String(dir.clone()));
        if config.update_acc(&acc, patch).is_ok() {
            config.log("INFO", format!("[资料] {acc} 头像目录 → {dir}"));
            changed = true;
        }
    }

    changed
}

#[test]
#[ignore]
fn probe_profile() {
    use std::sync::{Arc, Mutex as StdMutex};
    let config = Config::new();
    let cfg = config.sw_config();
    let rt: RuntimeMap = Arc::new(StdMutex::new(HashMap::new()));
    let changed = sync(&config, &cfg, &rt, true);
    println!("changed={changed}");
    for a in account::account_views(&cfg, &config.acc_map(), &rt) {
        println!(
            "[{}] nick={} avatar_ver={} running={} pid={} hwnd=0x{:x}",
            a.id, a.nickname, a.avatar_ver, a.running, a.pid, a.hwnd
        );
    }
    for (acc, r) in rt.lock().unwrap().iter() {
        println!("runtime {acc} pid={} hwnd=0x{:x}", r.pid, r.hwnd);
    }
}
