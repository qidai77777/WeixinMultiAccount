//! 微信 4.x 能力档案（唯一数据源：`assets/weixin.json`）。
//!
//! 包含窗口类名规则、互斥体通配词、配置文件地址、共存渠道、
//! 防撤回/共存补丁规则、路径探测与检查规则。
//! 档案内置在应用中，离线可用，不依赖远程配置。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;

pub const SW_ID: &str = "Weixin";
pub const APP_NAME: &str = "微信多开";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

static PROFILE: OnceLock<Value> = OnceLock::new();

pub fn profile() -> &'static Value {
    PROFILE.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/weixin.json"))
            .expect("内置微信 4.x 档案解析失败")
    })
}

pub fn at(path: &[&str]) -> Option<&'static Value> {
    let mut cur = profile();
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

pub fn text(path: &[&str]) -> String {
    at(path)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

pub fn list(path: &[&str]) -> Vec<String> {
    at(path)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn alias() -> String {
    let a = text(&["alias"]);
    if a.is_empty() {
        SW_ID.to_string()
    } else {
        a
    }
}

pub fn exe_name() -> String {
    text(&["executable"])
}

/// 安装目录（`inst_path` 的父目录）
pub fn install_dir(inst_path: &str) -> Option<PathBuf> {
    if inst_path.trim().is_empty() {
        return None;
    }
    let p = Path::new(inst_path);
    if p.is_dir() {
        Some(p.to_path_buf())
    } else {
        p.parent().map(|x| x.to_path_buf())
    }
}

/// 把档案里的地址模板（`%dll_dir%/Weixin.dll`）解析成真实路径。
pub fn resolve_addr(addr: &str, inst_path: &str, data_dir: &str, dll_dir: &str) -> String {
    let mut s = addr.replace('\\', "/");
    let inst_dir = install_dir(inst_path)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    s = s.replace("%inst_path%", inst_path.replace('\\', "/").as_str());
    s = s.replace("%inst_dir%", &inst_dir);
    s = s.replace("%data_dir%", data_dir.replace('\\', "/").as_str());
    s = s.replace("%dll_dir%", dll_dir.replace('\\', "/").as_str());
    s = s.replace("%sw_id%", SW_ID);
    s
}

// ==================== 路径检查（对应远程配置 path_check） ====================

#[derive(Debug, Clone, serde::Serialize)]
pub struct PathCheck {
    pub kind: String,
    pub ok: bool,
    pub level: String, // ok / warn / error
    pub message: String,
    pub normalized: String,
}

pub fn check_path(kind: &str, path: &str) -> PathCheck {
    let p = path.trim();
    let mk = |ok: bool, level: &str, message: String, normalized: String| PathCheck {
        kind: kind.to_string(),
        ok,
        level: level.to_string(),
        message,
        normalized,
    };

    if p.is_empty() {
        return mk(false, "error", "路径为空".into(), String::new());
    }
    let pb = Path::new(p);
    let normalized = p.replace('\\', "/");

    match kind {
        "inst_path" => {
            if !pb.exists() {
                return mk(false, "error", "文件不存在".into(), normalized);
            }
            let name = pb
                .file_name()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !name.starts_with("weixin") || !name.ends_with(".exe") {
                return mk(
                    false,
                    "warn",
                    "文件名应以 Weixin 开头、.exe 结尾".into(),
                    normalized,
                );
            }
            mk(true, "ok", "已找到微信主程序".into(), normalized)
        }
        "data_dir" => {
            if !pb.is_dir() {
                return mk(false, "error", "目录不存在".into(), normalized);
            }
            if !pb.join("all_users").is_dir() {
                return mk(
                    false,
                    "warn",
                    "目录下没有 all_users，可能不是微信 4.x 数据目录".into(),
                    normalized,
                );
            }
            mk(true, "ok", "数据目录有效".into(), normalized)
        }
        "dll_dir" => {
            if !pb.is_dir() {
                return mk(false, "error", "目录不存在".into(), normalized);
            }
            if !pb.join("Weixin.dll").is_file() {
                return mk(
                    false,
                    "warn",
                    "目录下没有 Weixin.dll（应选择版本号子目录）".into(),
                    normalized,
                );
            }
            mk(true, "ok", "版本资源目录有效".into(), normalized)
        }
        _ => mk(false, "error", "未知路径类型".into(), normalized),
    }
}

/// 读取文件版本（4 段），并给出 3 段短版本（补丁适配表按 3 段索引）。
pub fn version_of(inst_path: &str) -> Option<String> {
    if inst_path.trim().is_empty() {
        return None;
    }
    let raw = crate::win::version::file_version(Path::new(inst_path))?;
    Some(raw)
}

/// `4.1.0.15` → `4.1.0`
pub fn short_version(v: &str) -> String {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() >= 3 {
        parts[..3].join(".")
    } else {
        v.to_string()
    }
}

/// 版本资源目录里的 `Weixin.dll` 是否和主程序同版本。
///
/// 微信升级后会新建版本号子目录，旧的 `dll_dir` 可能仍然存在；
/// 这里用于识别这种“目录有效但版本已经过期”的情况。读不到版本号时返回 `None`。
pub fn dll_matches_exe(inst_path: &str, dll_dir: &str) -> Option<bool> {
    if inst_path.trim().is_empty() || dll_dir.trim().is_empty() {
        return None;
    }
    let exe = version_of(inst_path)?;
    let dll_path = Path::new(dll_dir).join("Weixin.dll");
    let dll = version_of(&dll_path.to_string_lossy())?;
    Some(exe == dll)
}

/// 在安装目录下挑一个含 `Weixin.dll` 的版本子目录（取版本号最高者）。
pub fn guess_dll_dir(inst_dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(Vec<u32>, PathBuf)> = None;
    let entries = std::fs::read_dir(inst_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() || !p.join("Weixin.dll").is_file() {
            continue;
        }
        let name = p.file_name()?.to_string_lossy().to_string();
        let nums = parse_version_nums(&name);
        if nums.is_empty() {
            continue;
        }
        match &best {
            Some((cur, _)) if cmp_nums(cur, &nums) != std::cmp::Ordering::Less => {}
            _ => best = Some((nums, p)),
        }
    }
    best.map(|(_, p)| p)
}

fn parse_version_nums(s: &str) -> Vec<u32> {
    s.split('.')
        .map(|x| x.trim().parse::<u32>().unwrap_or(0))
        .collect()
}

fn cmp_nums(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

// ==================== 路径探测 ====================

#[derive(Debug, Clone, serde::Serialize, Default)]
pub struct DetectResult {
    pub inst_path: String,
    pub data_dir: String,
    pub dll_dir: String,
    pub version: String,
    pub short_version: String,
    /// 每个路径的来源说明（"注册表" / "进程" / "推测" / "已保存"），用于界面提示
    pub sources: std::collections::BTreeMap<String, String>,
    pub checks: Vec<PathCheck>,
}

/// 已保存 → 注册表 → 运行中进程 → 常见位置推测。
pub fn detect(saved: &crate::config::SwConfig) -> DetectResult {
    let mut out = DetectResult::default();

    // ---- 安装路径 ----
    if !saved.inst_path.trim().is_empty() && Path::new(&saved.inst_path).is_file() {
        out.inst_path = saved.inst_path.clone();
        out.sources.insert("inst_path".into(), "已保存".into());
    }
    if out.inst_path.is_empty() {
        if let Some(p) = crate::win::reg::weixin_install_path() {
            out.inst_path = p;
            out.sources.insert("inst_path".into(), "注册表".into());
        }
    }
    if out.inst_path.is_empty() {
        if let Some(p) = running_weixin_exe() {
            out.inst_path = p;
            out.sources.insert("inst_path".into(), "运行中进程".into());
        }
    }
    if out.inst_path.is_empty() {
        for p in guess_install_paths() {
            if p.is_file() {
                out.inst_path = p.to_string_lossy().to_string();
                out.sources.insert("inst_path".into(), "常见位置".into());
                break;
            }
        }
    }

    // ---- 版本 ----
    if let Some(v) = version_of(&out.inst_path) {
        out.short_version = short_version(&v);
        out.version = v;
    }

    // ---- 数据目录 ----
    if !saved.data_dir.trim().is_empty() && Path::new(&saved.data_dir).is_dir() {
        out.data_dir = saved.data_dir.clone();
        out.sources.insert("data_dir".into(), "已保存".into());
    }
    if out.data_dir.is_empty() {
        // 微信 4.x 默认把数据放在安装目录的同级：<安装目录>/../xwechat_files
        if let Some(dir) = install_dir(&out.inst_path) {
            let candidates = [
                dir.join("xwechat_files"),
                dir.parent().map(|p| p.join("xwechat_files")).unwrap_or_default(),
                dir.parent()
                    .map(|p| p.join("Tencent").join("xwechat_files"))
                    .unwrap_or_default(),
            ];
            for p in candidates {
                if p.join("all_users").is_dir() {
                    out.data_dir = p.to_string_lossy().to_string();
                    out.sources.insert("data_dir".into(), "安装目录同级".into());
                    break;
                }
            }
        }
    }
    if out.data_dir.is_empty() {
        for p in guess_data_dirs() {
            if p.join("all_users").is_dir() {
                out.data_dir = p.to_string_lossy().to_string();
                out.sources.insert("data_dir".into(), "常见位置".into());
                break;
            }
        }
    }

    // ---- 版本资源目录（DLL 所在） ----
    // 已保存的目录必须仍然有 Weixin.dll，且版本与主程序一致；
    // 微信升级后旧版本目录可能还在，不能直接沿用。
    if !saved.dll_dir.trim().is_empty()
        && Path::new(&saved.dll_dir).join("Weixin.dll").is_file()
        && dll_matches_exe(&out.inst_path, &saved.dll_dir) != Some(false)
    {
        out.dll_dir = saved.dll_dir.clone();
        out.sources.insert("dll_dir".into(), "已保存".into());
    }
    if out.dll_dir.is_empty() {
        if let Some(dir) = install_dir(&out.inst_path) {
            if let Some(p) = guess_dll_dir(&dir) {
                out.dll_dir = p.to_string_lossy().to_string();
                out.sources.insert("dll_dir".into(), "版本子目录".into());
            } else if dir.join("Weixin.dll").is_file() {
                // 少数安装方式把 Weixin.dll 直接放在安装根目录
                out.dll_dir = dir.to_string_lossy().to_string();
                out.sources.insert("dll_dir".into(), "安装目录".into());
            }
        }
    }

    out.checks = vec![
        check_path("inst_path", &out.inst_path),
        check_path("data_dir", &out.data_dir),
        check_path("dll_dir", &out.dll_dir),
    ];
    out
}

fn running_weixin_exe() -> Option<String> {
    let pids = crate::win::proc::pids_by_wildcards(&["Weixin.exe".to_string()]);
    for pid in pids {
        if let Some(p) = crate::win::proc::image_path(pid) {
            if p.to_lowercase().ends_with("weixin.exe") {
                return Some(p);
            }
        }
    }
    None
}

fn guess_install_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for env in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Ok(base) = std::env::var(env) {
            out.push(Path::new(&base).join("Tencent").join("Weixin").join("Weixin.exe"));
            out.push(Path::new(&base).join("Weixin").join("Weixin.exe"));
        }
    }
    for drive in ["C:", "D:", "E:"] {
        out.push(PathBuf::from(format!(r"{drive}\Program Files\Tencent\Weixin\Weixin.exe")));
        out.push(PathBuf::from(format!(r"{drive}\Tencent\Weixin\Weixin.exe")));
    }
    out
}

fn guess_data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(doc) = dirs::document_dir() {
        out.push(doc.join("Tencent").join("xwechat_files"));
        out.push(doc.join("xwechat_files"));
    }
    if let Some(home) = dirs::home_dir() {
        out.push(home.join("Documents").join("Tencent").join("xwechat_files"));
        out.push(home.join("Documents").join("xwechat_files"));
        out.push(home.join("xwechat_files"));
    }
    for drive in ["C:", "D:", "E:"] {
        out.push(PathBuf::from(format!(r"{drive}\xwechat_files")));
    }
    out
}

// ==================== 窗口规则 ====================

/// 取某个窗口类型（login/main）在当前版本下适用的匹配规则列表。
pub fn wnd_rules(wnd_type: &str, version: &str) -> Vec<Value> {
    let Some(matching) = at(&["wnd_class", wnd_type, "matching"]).and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut keys: Vec<&String> = matching.keys().collect();
    keys.sort_by(|a, b| cmp_version_str(b, a));
    let mut chosen: Option<&Value> = None;
    for k in &keys {
        if cmp_version_str(version, k) != std::cmp::Ordering::Less {
            chosen = matching.get(*k);
            break;
        }
    }
    let chosen = chosen.or_else(|| matching.get(*keys.last()?));
    chosen
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

pub fn cmp_version_str(a: &str, b: &str) -> std::cmp::Ordering {
    let pa = parse_version_nums(a);
    let pb = parse_version_nums(b);
    cmp_nums(&pa, &pb)
}

/// 登录按钮点击比例（客户区百分比）
pub fn login_click_ratio() -> (f64, f64) {
    let loc = at(&["auto_click", "login_btn", "location"]).and_then(|v| v.as_array());
    match loc {
        Some(arr) if arr.len() >= 2 => (
            arr[0].as_f64().unwrap_or(0.5),
            arr[1].as_f64().unwrap_or(0.75),
        ),
        _ => (0.5, 0.75),
    }
}

/// 共存渠道（本档案只有一个 `default`）
pub fn coexist_channel() -> String {
    at(&["coexist", "channels"])
        .and_then(|v| v.as_object())
        .and_then(|o| o.keys().next().cloned())
        .unwrap_or_else(|| "default".into())
}

pub fn ordinals() -> String {
    let ch = coexist_channel();
    text(&["coexist", "channels", &ch, "ordinals"])
}

pub fn coexist_exe_wildcard() -> String {
    let ch = coexist_channel();
    text(&["coexist", "channels", &ch, "exe_wildcard"])
}
