//! 账号层：扫描、登录配置替换、登录流程、共存程序创建/删除。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::config::{Config, SwConfig};
use crate::error::{AppError, AppResult};
use crate::patch::service as patch_service;
use crate::weixin;
use crate::win::{handle, proc, window};

#[derive(Debug, Clone, Serialize, Default)]
pub struct Runtime {
    pub pid: u32,
    pub hwnd: i64,
}

pub type RuntimeMap = std::sync::Arc<std::sync::Mutex<HashMap<String, Runtime>>>;

#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    pub id: String,
    pub display_name: String,
    /// 账号身份；未绑定时为空
    pub wxid: String,
    /// 绑定的独立运行程序（内部字段，界面不展示）
    pub instance: String,
    /// 当前真正承载窗口的运行键；为空表示未运行
    pub runtime_id: String,
    pub remark: String,
    pub nickname: String,
    pub alias: String,
    pub hidden: bool,
    pub disabled: bool,
    pub channel: String,
    pub hotkey: String,
    pub pid: u32,
    pub hwnd: i64,
    /// 进程还活着（真正在跑，不只是"曾经开过"）
    pub running: bool,
    /// 该账号窗口就是当前前台窗口 → 界面上的「当前登录」绿色角标
    pub focused: bool,
    pub invalid: bool,
    /// 头像缓存版本号：0 表示没有可用头像，>0 时前端按账号拉取 data URL
    pub avatar_ver: u64,
}

fn json_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn json_bool(v: &Value, key: &str) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(false)
}

/// 账号 id 列表：原生 = 数据目录子目录；共存 = 安装目录下 `Weixi?.exe`。
pub fn scan_ids(cfg: &SwConfig) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let excluded: HashSet<String> = weixin::list(&["excluded_dirs"])
        .into_iter()
        .map(|s| s.to_lowercase())
        .collect();

    if !cfg.data_dir.is_empty() {
        if let Ok(entries) = fs::read_dir(&cfg.data_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if !p.is_dir() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().to_string();
                if excluded.contains(&name.to_lowercase()) {
                    continue;
                }
                out.push((name, "origin".into()));
            }
        }
    }

    if let Some(dir) = weixin::install_dir(&cfg.inst_path) {
        let wildcards = weixin::list(&["executable_wildcards"]);
        let origin_exe = weixin::exe_name();
        if let Ok(entries) = fs::read_dir(&dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.eq_ignore_ascii_case(&origin_exe) {
                    continue;
                }
                if wildcards.iter().any(|w| crate::util::glob_match(&name, w)) {
                    out.push((name, "coexist".into()));
                }
            }
        }
    }
    out
}

fn live_runtime<'a>(rt: &'a HashMap<String, Runtime>, key: &str) -> Option<&'a Runtime> {
    rt.get(key).filter(|r| {
        r.pid != 0
            && proc::is_alive(r.pid)
            && r.hwnd != 0
            && window::is_window(r.hwnd)
    })
}

pub fn account_views(cfg: &SwConfig, acc_map: &Map<String, Value>, runtime: &RuntimeMap) -> Vec<AccountView> {
    // 先清掉"进程已经没了"的过期运行态：pid/hwnd 只存内存，不落配置
    if let Ok(mut g) = runtime.lock() {
        g.retain(|_, r| {
            r.pid != 0 && proc::is_alive(r.pid) && r.hwnd != 0 && window::is_window(r.hwnd)
        });
    }
    let rt = runtime.lock().map(|g| g.clone()).unwrap_or_default();
    let fg = window::foreground();
    let mut out: Vec<AccountView> = Vec::new();

    let ids = scan_ids(cfg);
    let origins: Vec<String> = ids
        .iter()
        .filter(|(_, kind)| kind == "origin")
        .map(|(id, _)| id.clone())
        .collect();
    let coexist_ids: Vec<String> = ids
        .iter()
        .filter(|(_, kind)| kind == "coexist")
        .map(|(id, _)| id.clone())
        .collect();
    let origin_set: HashSet<String> = origins.iter().cloned().collect();
    let on_disk: HashSet<String> = coexist_ids.iter().map(|id| id.to_lowercase()).collect();

    // 一个微信号可能同时有原生数据目录和绑定过的运行实例；以 wxid 为单位合并。
    // 如果绑定了多个实例，优先选正在运行的那个。
    let mut bindings: HashMap<String, (String, bool)> = HashMap::new();
    for exe in &coexist_ids {
        let data = acc_map.get(exe).cloned().unwrap_or_else(|| json!({}));
        let wxid = json_str(&data, "wxid");
        if wxid.is_empty() {
            continue;
        }
        let live = live_runtime(&rt, exe).is_some();
        match bindings.get(&wxid) {
            Some((_, old_live)) if *old_live || !live => {}
            _ => {
                bindings.insert(wxid, (exe.clone(), live));
            }
        }
    }

    // 1) 所有本地账号（原生数据目录）都进入列表；有绑定实例时把运行态并过来。
    for id in &origins {
        let data = acc_map.get(id).cloned().unwrap_or_else(|| json!({}));
        let instance = bindings
            .get(id)
            .map(|(exe, _)| exe.clone())
            .unwrap_or_default();
        let inst_data = if instance.is_empty() {
            json!({})
        } else {
            acc_map
                .get(&instance)
                .cloned()
                .unwrap_or_else(|| json!({}))
        };
        let origin_live = live_runtime(&rt, id).is_some();
        let instance_live = !instance.is_empty() && live_runtime(&rt, &instance).is_some();
        if json_bool(&data, "deleted") && !origin_live && !instance_live {
            continue;
        }
        let runtime_id = if instance_live {
            instance.clone()
        } else if origin_live {
            id.clone()
        } else {
            String::new()
        };
        let r = if runtime_id.is_empty() {
            Runtime::default()
        } else {
            rt.get(&runtime_id).cloned().unwrap_or_default()
        };
        out.push(build_view(
            id,
            &data,
            &inst_data,
            &instance,
            &runtime_id,
            &r,
            false,
            cfg,
            fg,
        ));
    }

    // 2) 没有对应本地数据目录的实例，按实例本身展示；已绑定且已有账号卡的不再重复。
    let mut seen_wxid: HashSet<String> = origin_set.iter().cloned().collect();
    for id in &coexist_ids {
        let data = acc_map.get(id).cloned().unwrap_or_else(|| json!({}));
        let wxid = json_str(&data, "wxid");
        if !wxid.is_empty() && seen_wxid.contains(&wxid) {
            continue;
        }
        let live = live_runtime(&rt, id).is_some();
        let runtime_id = if live { id.clone() } else { String::new() };
        let r = if runtime_id.is_empty() {
            Runtime::default()
        } else {
            rt.get(&runtime_id).cloned().unwrap_or_default()
        };
        out.push(build_view(
            id,
            &data,
            &json!({}),
            id,
            &runtime_id,
            &r,
            false,
            cfg,
            fg,
        ));
        if !wxid.is_empty() {
            seen_wxid.insert(wxid);
        }
    }

    // 3) 有记录但程序已不存在 → 失效账号（置底、整行灰）
    for (id, data) in acc_map {
        if id == "origin_exe" || on_disk.contains(&id.to_lowercase()) {
            continue;
        }
        let is_account = data.get("channel").and_then(|v| v.as_str()).is_some()
            || patch_service::derive_ordinal(id).is_some();
        if !is_account {
            continue;
        }
        let wxid = json_str(data, "wxid");
        if !wxid.is_empty() && origin_set.contains(&wxid) {
            continue;
        }
        out.push(build_view(
            id,
            data,
            &json!({}),
            id,
            "",
            &Runtime::default(),
            true,
            cfg,
            fg,
        ));
    }

    out.sort_by(|a, b| {
        a.invalid
            .cmp(&b.invalid)
            .then_with(|| b.running.cmp(&a.running))
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    out
}

fn pick_str(data: &Value, fallback: &Value, key: &str) -> String {
    let v = json_str(data, key);
    if !v.is_empty() {
        v
    } else {
        json_str(fallback, key)
    }
}

fn build_view(
    id: &str,
    data: &Value,
    fallback: &Value,
    instance: &str,
    runtime_id: &str,
    r: &Runtime,
    invalid: bool,
    cfg: &SwConfig,
    fg: window::Hwnd,
) -> AccountView {
    let remark = pick_str(data, fallback, "remark");
    let nickname = pick_str(data, fallback, "nickname");
    let alias = pick_str(data, fallback, "alias");
    let display = if !remark.is_empty() {
        remark.clone()
    } else if !nickname.is_empty() {
        nickname.clone()
    } else if !alias.is_empty() {
        alias.clone()
    } else if id.to_ascii_lowercase().starts_with("wxid") {
        id.to_string()
    } else {
        let ordinal = id
            .strip_prefix("Weixi")
            .and_then(|s| s.strip_suffix(".exe"))
            .unwrap_or("");
        if ordinal.is_empty() {
            id.to_string()
        } else {
            format!("账号 {ordinal}")
        }
    };
    let mut wxid = json_str(data, "wxid");
    if wxid.is_empty() && id.to_ascii_lowercase().starts_with("wxid") {
        wxid = id.to_string();
    }
    let avatar_ver = {
        let v = crate::profile::avatar_ver(cfg, data);
        if v > 0 {
            v
        } else {
            crate::profile::avatar_ver(cfg, fallback)
        }
    };
    let running = !runtime_id.is_empty()
        && r.pid != 0
        && proc::is_alive(r.pid)
        && r.hwnd != 0
        && window::is_window(r.hwnd);
    AccountView {
        id: id.to_string(),
        display_name: display,
        wxid,
        instance: instance.to_string(),
        runtime_id: if running { runtime_id.to_string() } else { String::new() },
        remark,
        nickname,
        alias,
        hidden: json_bool(data, "hidden"),
        disabled: json_bool(data, "disabled"),
        channel: pick_str(data, fallback, "channel"),
        hotkey: pick_str(data, fallback, "hotkey"),
        running,
        focused: running && r.hwnd != 0 && fg != 0 && r.hwnd == fg,
        pid: if running { r.pid } else { 0 },
        hwnd: if running { r.hwnd } else { 0 },
        invalid,
        avatar_ver,
    }
}

// ==================== 进程与互斥体 ====================

/// 微信自己的全部进程（按 exe 通配符 → 去子进程 → 只留安装目录内的）
pub fn weixin_pids(cfg: &SwConfig) -> Vec<u32> {
    let wildcards = weixin::list(&["executable_wildcards"]);
    let pids = proc::pids_by_wildcards(&wildcards);
    let pids = proc::remove_child_pids(pids);
    match weixin::install_dir(&cfg.inst_path) {
        Some(dir) => proc::remove_pids_not_in_path(pids, &dir.to_string_lossy()),
        None => pids,
    }
}

/// 手动查杀：把当前所有微信实例的互斥体 + 配置句柄全部关掉（"打不开新窗口"时的兜底）。
///
/// 注意：这会把正在运行实例的配置文件句柄也一起关掉，只在用户手动触发时使用；
/// 正常启动走 [`kill_for_launch`]，不会碰别的实例。
pub fn kill_mutexes(cfg: &SwConfig) -> usize {
    let mut wildcards = weixin::list(&["mutex_handle_wildcards"]);
    wildcards.extend(weixin::list(&["config_handle_wildcards"]));
    if wildcards.is_empty() {
        return 0;
    }
    let pids = weixin_pids(cfg);
    handle::kill_by_name(&pids, &wildcards, 5000)
}

fn exe_file_name(path: &str) -> String {
    Path::new(path.trim())
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 本次要启动的可执行文件名（`Weixin.exe` / `Weixi1.exe`…）
fn target_exe_name(cfg: &SwConfig, exe: Option<&str>) -> String {
    match exe {
        Some(e) if !e.trim().is_empty() => exe_file_name(e),
        _ => {
            let n = exe_file_name(&cfg.inst_path);
            if n.is_empty() {
                weixin::exe_name()
            } else {
                n
            }
        }
    }
}

/// 运行中的进程里，镜像名和 `target_exe` 相同的那些（大小写不敏感）。
fn same_exe_pids(pids: &[u32], target_exe: &str) -> Vec<u32> {
    let target = target_exe.trim().to_ascii_lowercase();
    if target.is_empty() {
        return Vec::new();
    }
    pids.iter()
        .copied()
        .filter(|&pid| {
            proc::image_path(pid)
                .map(|p| exe_file_name(&p).to_ascii_lowercase() == target)
                .unwrap_or(false)
        })
        .collect()
}

/// 启动前的句柄清理 —— 按实例隔离，不误伤其它正在运行的实例。
///
/// - 全局共享锁 `lock.ini`：所有实例都会争同一把，仍对所有实例查杀（走免扫缓存）；
/// - 实例私有句柄（实例互斥体 + 该实例自己的配置文件 `global_config` / `global_confiN`）：
///   只对**同名 exe** 的旧进程查杀。不同实例的配置文件名、互斥体名各自带序号，本来就不冲突；
///   把别的实例（比如刚登录好的原生 `Weixin.exe`）的 `global_config` 句柄强关掉毫无必要，
///   还可能让它在写盘时丢登录态。
pub fn kill_for_launch(cfg: &SwConfig, target_exe: &str) -> usize {
    let all = weixin_pids(cfg);
    if all.is_empty() {
        return 0;
    }
    let mut shared: Vec<String> = Vec::new();
    let mut scoped: Vec<String> = Vec::new();
    for wc in weixin::list(&["mutex_handle_wildcards"])
        .into_iter()
        .chain(weixin::list(&["config_handle_wildcards"]))
    {
        if wc.eq_ignore_ascii_case("lock.ini") {
            shared.push(wc);
        } else {
            scoped.push(wc);
        }
    }
    let mut closed = 0;
    if !shared.is_empty() {
        closed += handle::kill_by_name(&all, &shared, 5000);
    }
    if !scoped.is_empty() {
        let same = same_exe_pids(&all, target_exe);
        if !same.is_empty() {
            // 同名实例之前可能被登记进免扫缓存，这里必须绕开缓存现扫现关
            closed += handle::kill_by_name_ex(&same, &scoped, 5000, false);
        }
    }
    closed
}

// ==================== 启动 ====================

/// 启动一个共存实例（内化"查杀互斥体 → 降权启动"）。
pub fn launch_one(cfg: &SwConfig, exe: Option<&str>) -> AppResult<u32> {
    let pre = weixin_pids(cfg);
    let target = target_exe_name(cfg, exe);
    let n = kill_for_launch(cfg, &target);
    log::info!("[启动] {target}：查杀句柄 {n} 个（仅同名实例私有句柄 + 共享 lock.ini）");
    let path = match exe {
        Some(e) if !e.trim().is_empty() => {
            let dir = weixin::install_dir(&cfg.inst_path)
                .ok_or_else(|| AppError::msg("未设置安装路径"))?;
            dir.join(e).to_string_lossy().to_string()
        }
        _ => cfg.inst_path.clone(),
    };
    let pid = proc::create_process_as_user(&path)?;
    if pid != proc::PID_VIA_EXPLORER && pid != 0 {
        handle::mark_clean(&pre);
    }
    Ok(pid)
}

/// 打开登录窗并等它出现，返回 (pid, hwnd)。
fn open_login_window(cfg: &SwConfig, exe: Option<&str>, version: &str) -> AppResult<(u32, i64)> {
    let rules = weixin::wnd_rules("login", version);
    let excluded = all_login_windows(cfg, version);

    let pid = launch_one(cfg, exe)?;
    if pid == 0 {
        return Err(AppError::msg("启动微信失败"));
    }
    if pid == proc::PID_VIA_EXPLORER {
        // explorer 代启拿不到 pid → 全局等一个"新出现"的登录窗
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            for h in all_login_windows(cfg, version) {
                if !excluded.contains(&h) && window::is_visible(h) {
                    return Ok((0, h));
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        return Err(AppError::msg("等待登录窗口超时"));
    }

    let mut hwnd = window::wait_for_new_window(pid, &rules, &excluded, 20);
    if hwnd == 0 {
        // 类名规则没命中 → 兜底取该进程**最小的可用窗口**（登录窗远小于主窗；
        // 已登录时只剩主窗 → 面积超上限 → 返回 0，宁可不点也不乱点）
        hwnd = window::smallest_usable_window(pid, &excluded);
    }
    if hwnd == 0 {
        return Err(AppError::msg("打开登录窗口失败或超时未检测到窗口"));
    }
    Ok((pid, hwnd))
}

fn all_login_windows(cfg: &SwConfig, version: &str) -> Vec<window::Hwnd> {
    let rules = weixin::wnd_rules("login", version);
    let mut out = Vec::new();
    for pid in weixin_pids(cfg) {
        out.extend(window::find_by_rules(pid, &rules));
    }
    out
}

fn parse_login_size(cfg: &SwConfig) -> Option<(i32, i32)> {
    if !cfg.login_size.contains('*') {
        return None;
    }
    let mut it = cfg.login_size.split('*');
    let w = it.next()?.trim().parse::<i32>().ok()?;
    let h = it.next()?.trim().parse::<i32>().ok()?;
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

/// 账号登录：开窗 → 预摆位 → 统一点击"登录" → 等窗口关闭。
///
/// 任何单个账号失败都不中断整批；已开的窗口保留，不回滚。
pub fn login(
    cfg: &SwConfig,
    accs: &[String],
    version: &str,
    _runtime: &RuntimeMap,
) -> AppResult<usize> {
    if accs.is_empty() {
        return Err(AppError::msg("没有选择账号"));
    }
    let (fx, fy) = weixin::login_click_ratio();

    let (sw, sh) = window::screen_size();
    let (mut w, mut h) = parse_login_size(cfg).unwrap_or((0, 0));
    if w <= 0 || h <= 0 {
        w = (sw / 6).max(1);
        h = (sh / 3).max(1);
    }
    let positions = window::layout_positions(accs.len(), w, h, sw, sh);

    let mut ok: Vec<(String, i64)> = Vec::new();

    for (i, acc) in accs.iter().enumerate() {
        let exe = Some(acc.as_str());
        match open_login_window(cfg, exe, version) {
            Ok((_pid, hwnd)) => {
                if let Some(pos) = positions.get(i) {
                    window::move_window(hwnd, pos.0, pos.1);
                }
                // 登录窗只用于扫码，不是账号主窗口；不写入运行态，避免卡片提前显示“运行中”。
                ok.push((acc.clone(), hwnd));
            }
            Err(e) => log::warn!("[{acc}] 开窗失败: {e}"),
        }
    }

    for (acc, hwnd) in ok.iter() {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (_, _, w, h) = window::rect(*hwnd);
        if w <= 0 || h <= 0 {
            log::warn!("[{acc}] 窗口尺寸为 0，跳过点击");
            continue;
        }
        window::click_in_window(*hwnd, (w as f64 * fx) as i32, (h as f64 * fy) as i32);
    }

    if !ok.is_empty() {
        let hwnds: Vec<i64> = ok.iter().map(|(_, h)| *h).collect();
        let all = window::wait_close(&hwnds, 20);
        log::info!("{} 个账号：登录窗口{}", ok.len(), if all { "已全部关闭" } else { "超时仍未全关" });
    }
    Ok(ok.len())
}

// ==================== 共存 ====================

pub fn create_coexist(cfg: &SwConfig, cache: &Value, config: &Config) -> AppResult<String> {
    let version = weixin::version_of(&cfg.inst_path)
        .ok_or_else(|| AppError::msg("无法获取微信版本，请先检查安装路径"))?;
    let dir = weixin::install_dir(&cfg.inst_path)
        .ok_or_else(|| AppError::msg("未设置安装路径"))?;
    let existing: Vec<String> = scan_ids(cfg).into_iter().map(|(id, _)| id).collect();
    let ordinal = patch_service::next_free_ordinal(&dir, &existing)
        .ok_or_else(|| AppError::msg("没有可用的账号序号（序号已用尽）"))?;

    let name = patch_service::create_coexist_files(cfg, cache, &ordinal, &version)?;
    let mut patch = Map::new();
    patch.insert("channel".into(), Value::from(weixin::coexist_channel()));
    config.update_acc(&name, patch)?;
    Ok(name)
}

pub fn delete_coexist(cfg: &SwConfig, cache: &Value, config: &Config, acc: &str) -> AppResult<()> {
    patch_service::delete_coexist_files(cfg, cache, acc)?;
    config.remove_acc(acc)?;
    Ok(())
}

/// 重建某个共存账号：按原序号删掉旧文件，再用同一序号重建。
pub fn rebuild_coexist(cfg: &SwConfig, cache: &Value, acc: &str) -> AppResult<String> {
    let ordinal = patch_service::derive_ordinal(acc)
        .ok_or_else(|| AppError::msg("无法从账号名反推序号"))?;
    let version = weixin::version_of(&cfg.inst_path)
        .ok_or_else(|| AppError::msg("无法获取微信版本"))?;
    patch_service::delete_coexist_files(cfg, cache, acc)?;
    let name = patch_service::create_coexist_files(cfg, cache, &ordinal, &version)?;
    Ok(name)
}

// ==================== 其它 ====================

pub fn fetch_login_size(cfg: &SwConfig) -> AppResult<String> {
    let version = weixin::version_of(&cfg.inst_path)
        .map(|v| weixin::short_version(&v))
        .unwrap_or_default();
    let existing = all_login_windows(cfg, &version);
    let (hwnd, opened) = if let Some(&h) = existing.first() {
        (h, false)
    } else {
        let (_, h) = open_login_window(cfg, None, &version)?;
        (h, true)
    };
    let (_, _, w, h) = window::rect(hwnd);
    if opened {
        let _ = window::close_windows(&[hwnd]);
    }
    if w <= 0 || h <= 0 {
        return Err(AppError::msg("登录窗口尺寸读取失败"));
    }
    Ok(format!("{w}*{h}"))
}

pub fn open_dir(path: &str) {
    if path.trim().is_empty() {
        return;
    }
    let p = Path::new(path);
    let target = if p.is_dir() {
        p.to_path_buf()
    } else {
        p.parent().map(|x| x.to_path_buf()).unwrap_or_default()
    };
    if target.as_os_str().is_empty() || !target.exists() {
        return;
    }
    let _ = std::process::Command::new("explorer.exe").arg(target).spawn();
}

pub fn config_dir(cfg: &SwConfig) -> Option<String> {
    let addr = weixin::list(&["config_addresses"]).into_iter().next()?;
    let p = weixin::resolve_addr(&addr, &cfg.inst_path, &cfg.data_dir, &cfg.dll_dir);
    Path::new(&p)
        .parent()
        .map(|x| x.to_string_lossy().to_string())
}

pub fn switch_window(runtime: &RuntimeMap, acc: &str) -> bool {
    let rt = runtime.lock().ok().and_then(|g| g.get(acc).cloned());
    let Some(rt) = rt else { return false };
    if rt.hwnd == 0 || !window::is_window(rt.hwnd) {
        return false;
    }
    if !window::is_visible(rt.hwnd) {
        window::restore(rt.hwnd);
    }
    if window::bring_to_front(rt.hwnd) && window::foreground() == rt.hwnd {
        return true;
    }
    // 微信 4.x 是自绘标题栏：后台置前常被系统拒绝，改用「标题栏双击 ×2」把它顶出来
    let woke = window::wake_by_titlebar_double_click(rt.hwnd);
    woke || window::is_visible(rt.hwnd)
}

/// 关闭一个正在运行的账号。
///
/// 先走"温和退出"：给微信的顶层窗口投递系统关机/注销时才会收到的消息，让微信自己走退出
/// 流程把登录态落盘（直接 `TerminateProcess` 会跳过这一步，下次登录容易要重新扫码/手机确认）；
/// 几秒内没退才回退到强制结束。
pub fn close_account(config: &Config, runtime: &RuntimeMap, acc: &str) -> bool {
    let rt = runtime.lock().ok().and_then(|g| g.get(acc).cloned());
    let Some(rt) = rt else { return false };
    let pid = rt.pid;
    let mut closed = false;
    if pid != 0 {
        let mut graceful = false;
        if rt.hwnd != 0 && window::request_exit(rt.hwnd) {
            graceful = proc::wait_exit(pid, 4);
        }
        if graceful {
            closed = true;
            config.log("INFO", format!("[退出] {acc} 已正常退出 pid={pid}"));
        } else if proc::is_alive(pid) {
            config.log(
                "WARN",
                format!("[退出] {acc} 未响应温和退出，改为强制结束 pid={pid}"),
            );
            closed = proc::terminate(pid);
        } else {
            closed = true;
        }
    }
    if let Ok(mut g) = runtime.lock() {
        g.remove(acc);
    }
    closed
}
