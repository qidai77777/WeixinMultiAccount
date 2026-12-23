//! Tauri 命令层：前端唯一的调用入口。

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tauri::State;

use crate::account::{self, AccountView};
use crate::config::{GlobalConfig, SwConfig};
use crate::error::{AppError, AppResult};
use crate::login_cfg;
use crate::patch::cache::{self as patch_cache, ScanCtx};
use crate::patch::service::{self as patch_service, ChannelInfo, PatchCtx};
use crate::profile;
use crate::state::AppState;
use crate::weixin;
use crate::win::proc;

async fn blocking<T, F>(f: F) -> AppResult<T>
where
    F: FnOnce() -> AppResult<T> + Send + 'static,
    T: Send + 'static,
{
    match tauri::async_runtime::spawn_blocking(f).await {
        Ok(r) => r,
        Err(e) => Err(AppError::msg(format!("后台执行失败：{e}"))),
    }
}

fn short_version(cfg: &SwConfig) -> String {
    weixin::version_of(&cfg.inst_path)
        .map(|v| weixin::short_version(&v))
        .unwrap_or_default()
}

/// 补丁规则按完整 4 段版本匹配（4.0.6.40 / 4.1.6.40 有各自独立的特征码）。
fn patch_version(cfg: &SwConfig) -> String {
    weixin::version_of(&cfg.inst_path).unwrap_or_default()
}

/// 首次启动 / 路径失效时自动探测并落盘。
fn ensure_paths(config: &crate::config::Config) -> SwConfig {
    let mut cfg = config.sw_config();
    let d = weixin::detect(&cfg);
    let mut changed = false;

    let inst_ok = weixin::check_path("inst_path", &cfg.inst_path).ok;
    if !inst_ok && !d.inst_path.is_empty() {
        cfg.inst_path = d.inst_path.clone();
        changed = true;
    }
    let data_ok = weixin::check_path("data_dir", &cfg.data_dir).ok;
    if !data_ok && !d.data_dir.is_empty() {
        cfg.data_dir = d.data_dir.clone();
        changed = true;
    }
    let dll_ok = weixin::check_path("dll_dir", &cfg.dll_dir).ok;
    // 目录存在不代表版本正确：微信升级后旧版本目录可能还留着。
    let dll_version_ok = weixin::dll_matches_exe(&cfg.inst_path, &cfg.dll_dir) != Some(false);
    if (!dll_ok || !dll_version_ok) && !d.dll_dir.is_empty() {
        cfg.dll_dir = d.dll_dir.clone();
        changed = true;
    }
    if changed {
        let _ = config.save_sw_config(&cfg);
        config.log(
            "INFO",
            format!(
                "[路径] 自动探测: inst={} data={} dll={}",
                cfg.inst_path, cfg.data_dir, cfg.dll_dir
            ),
        );
    }
    cfg
}

fn platform_view(state: &AppState, cfg: &SwConfig) -> Value {
    let full = weixin::version_of(&cfg.inst_path).unwrap_or_default();
    json!({
        "sw_id": weixin::SW_ID,
        "alias": weixin::alias(),
        "exe_name": weixin::exe_name(),
        "version": full,
        "short_version": weixin::short_version(&full),
        "inst_path": cfg.inst_path,
        "data_dir": cfg.data_dir,
        "dll_dir": cfg.dll_dir,
        "login_size": cfg.login_size,
        "coexist_channel": weixin::coexist_channel(),
        "config_dir": account::config_dir(cfg).unwrap_or_default(),
        "checks": [
            weixin::check_path("inst_path", &cfg.inst_path),
            weixin::check_path("data_dir", &cfg.data_dir),
            weixin::check_path("dll_dir", &cfg.dll_dir),
        ],
        "elevated": proc::is_elevated(),
        "paths": {
            "root": state.config.paths.root.to_string_lossy(),
            "data": state.config.paths.data.to_string_lossy(),
            "logs": state.config.paths.logs.to_string_lossy(),
        },
        "pids": account::weixin_pids(cfg).len(),
    })
}

// ==================== 启动 ====================

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Value {
    let cfg = ensure_paths(&state.config);
    let detected = weixin::detect(&cfg);
    profile::sync(&state.config, &cfg, &state.runtime, false);
    let global = state.config.global();
    json!({
        "app": {
            "name": weixin::APP_NAME,
            "version": weixin::APP_VERSION,
            "sw_id": weixin::SW_ID,
            "alias": weixin::alias(),
        },
        "platform": platform_view(&state, &cfg),
        "global": global,
        "accounts": account::account_views(&cfg, &state.config.acc_map(), &state.runtime),
        "detected": detected,
        "coexist_channel": weixin::coexist_channel(),
    })
}

// ==================== 工作台 ====================

/// 主页仪表盘：一次聚合「路径健康 / 账号规模 / 补丁概览」。
#[tauri::command]
pub fn dashboard(state: State<'_, AppState>) -> Value {
    let cfg = ensure_paths(&state.config);
    profile::sync(&state.config, &cfg, &state.runtime, false);
    let accs = account::account_views(&cfg, &state.config.acc_map(), &state.runtime);
    let count = |f: &dyn Fn(&AccountView) -> bool| accs.iter().filter(|a| f(a)).count();

    let version = patch_version(&cfg);
    let cache = state.config.cache();
    let mut patches = Map::new();
    for mode in ["anti-revoke", "coexist"] {
        let list = channels_view(&cfg, mode, &cache, &version);
        let adapted = list.iter().filter(|c| c.adapted).count();
        let on = list
            .iter()
            .filter(|c| c.enabled && c.status == Some(true))
            .count();
        patches.insert(
            mode.to_string(),
            json!({
                "total": list.len(),
                "adapted": adapted,
                "enabled": list.iter().filter(|c| c.enabled).count(),
                "on": on,
                "scanned": mode_scanned(&cache, mode),
            }),
        );
    }

    json!({
        "platform": platform_view(&state, &cfg),
        "counts": {
            "total": accs.len(),
            "running": count(&|a| a.running),
            "focused": count(&|a| a.focused),
            "invalid": count(&|a| a.invalid),
            "hidden": count(&|a| a.hidden),
        },
        "patches": patches,
        "processes": account::weixin_pids(&cfg).len(),
        "elevated": proc::is_elevated(),
    })
}

// ==================== 路径 ====================

#[tauri::command]
pub fn detect_paths(state: State<'_, AppState>, save: bool) -> AppResult<Value> {
    let mut cfg = state.config.sw_config();
    let detected = weixin::detect(&cfg);
    if save {
        if !detected.inst_path.is_empty() {
            cfg.inst_path = detected.inst_path.clone();
        }
        if !detected.data_dir.is_empty() {
            cfg.data_dir = detected.data_dir.clone();
        }
        if !detected.dll_dir.is_empty() {
            cfg.dll_dir = detected.dll_dir.clone();
        }
        state.config.save_sw_config(&cfg)?;
    }
    Ok(json!({
        "detected": detected,
        "platform": platform_view(&state, &cfg),
    }))
}

#[tauri::command]
pub fn save_path(state: State<'_, AppState>, kind: String, path: String) -> AppResult<Value> {
    let mut cfg = state.config.sw_config();
    let check = weixin::check_path(&kind, &path);
    match kind.as_str() {
        "inst_path" => cfg.inst_path = path.clone(),
        "data_dir" => cfg.data_dir = path.clone(),
        "dll_dir" => cfg.dll_dir = path.clone(),
        _ => return Err(AppError::msg("未知路径类型")),
    }
    state.config.save_sw_config(&cfg)?;
    Ok(json!({ "check": check, "platform": platform_view(&state, &cfg) }))
}

#[tauri::command]
pub fn check_path(kind: String, path: String) -> weixin::PathCheck {
    weixin::check_path(&kind, &path)
}

#[tauri::command]
pub fn save_setting(state: State<'_, AppState>, key: String, value: Value) -> AppResult<Value> {
    let mut cfg = state.config.sw_config();
    match key.as_str() {
        "login_size" => cfg.login_size = value.as_str().unwrap_or("").to_string(),
        "remark" => cfg.remark = value.as_str().unwrap_or("").to_string(),
        _ => return Err(AppError::msg(format!("未知设置项：{key}"))),
    }
    state.config.save_sw_config(&cfg)?;
    Ok(platform_view(&state, &cfg))
}

#[tauri::command]
pub fn save_global(state: State<'_, AppState>, patch: Value) -> AppResult<GlobalConfig> {
    let mut global = state.config.global();
    if let Some(obj) = patch.as_object() {
        if let Some(v) = obj.get("theme").and_then(|v| v.as_str()) {
            global.theme = v.to_string();
        }
        if let Some(v) = obj.get("last_sw_id").and_then(|v| v.as_str()) {
            global.last_sw_id = v.to_string();
        }
        if let Some(v) = obj.get("settings_height").and_then(|v| v.as_f64()) {
            global.settings_height = v;
        }
        if let Some(v) = obj.get("settings_expanded").and_then(|v| v.as_bool()) {
            global.settings_expanded = v;
        }
        if let Some(v) = obj.get("account_columns") {
            global.account_columns = v.clone();
        }
    }
    state.config.save_global(&global)?;
    Ok(global)
}

// ==================== 账号 ====================

#[tauri::command]
pub fn get_accounts(state: State<'_, AppState>, force: Option<bool>) -> Vec<AccountView> {
    let cfg = ensure_paths(&state.config);
    // 把「不是本程序启动」的微信进程也映射回账号，并顺手补昵称/头像目录
    profile::sync(&state.config, &cfg, &state.runtime, force.unwrap_or(false));
    account::account_views(&cfg, &state.config.acc_map(), &state.runtime)
}

/// 账号头像：返回 data URL（前端按 `avatar_ver` 缓存，不重复拉取）。
#[tauri::command]
pub fn account_avatar(state: State<'_, AppState>, acc: String) -> Option<profile::AvatarPayload> {
    let cfg = state.config.sw_config();
    profile::account_avatar(&state.config, &cfg, &acc)
}

#[tauri::command]
pub fn update_account(
    state: State<'_, AppState>,
    acc: String,
    patch: Map<String, Value>,
) -> AppResult<()> {
    state.config.update_acc(&acc, patch)?;
    Ok(())
}

#[tauri::command]
pub fn delete_account(state: State<'_, AppState>, acc: String) -> AppResult<()> {
    if acc.to_ascii_lowercase().starts_with("wxid") {
        // 本地账号的聊天数据不能删；用 deleted 标记从列表移除。
        let mut patch = Map::new();
        patch.insert("deleted".to_string(), Value::Bool(true));
        state.config.update_acc(&acc, patch)?;
    } else {
        state.config.remove_acc(&acc)?;
    }
    if let Ok(mut rt) = state.runtime.lock() {
        rt.remove(&acc);
    }
    Ok(())
}

#[tauri::command]
pub fn reset_account(state: State<'_, AppState>, acc: String) -> AppResult<()> {
    state.config.clear_acc(&acc)?;
    Ok(())
}

// ==================== 补丁 ====================

fn mode_scanned(cache: &Value, mode: &str) -> bool {
    cache
        .get(weixin::SW_ID)
        .and_then(|v| v.get(mode))
        .and_then(|v| v.get("channels"))
        .and_then(|v| v.as_object())
        .map(|o| !o.is_empty())
        .unwrap_or(false)
}

fn channels_view(
    cfg: &SwConfig,
    mode: &str,
    cache: &Value,
    version: &str,
) -> Vec<ChannelInfo> {
    let ctx = PatchCtx {
        cfg,
        version: version.to_string(),
    };
    let scanned = mode_scanned(cache, mode);
    let mut out = Vec::new();
    for id in patch_service::channel_ids(mode) {
        let (alias, introduce, authors) = patch_service::channel_meta(mode, &id);
        let relations = patch_service::relations_of(mode, &id, version);
        let status = patch_service::status(cache, mode, &id, &ctx, None);
        let adapted = !patch_cache::precise_entries(cache, mode, &id, version).is_empty();
        out.push(ChannelInfo {
            enabled: cfg.is_channel_enabled(mode, &id),
            id,
            alias,
            introduce,
            authors,
            status,
            relations: Value::Object(relations),
            scanned,
            adapted,
        });
    }
    out
}

fn scan_all(config: &Arc<crate::config::Config>, force: bool) -> AppResult<Value> {
    // 扫描前先校正路径：微信升级后安装目录/版本资源目录可能已经变了。
    let cfg = ensure_paths(config);
    let version = patch_version(&cfg);
    if version.is_empty() {
        return Err(AppError::msg("无法获取微信版本，请先在设置区检查安装路径"));
    }
    let mut cache = config.cache();
    let last_version = cache
        .get(weixin::SW_ID)
        .and_then(|v| v.get("last_version"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // 微信已经升级：旧版本的适配缓存没有意义，直接清掉，只保留当前版本。
    patch_cache::prune_versions(&mut cache, &version);

    // 版本变化后自动重新适配；同版本不重复扫描，避免每次启动都读一遍 DLL。
    let should = force || last_version != version;

    let mut report = Value::Null;
    if should {
        let mut ctx = ScanCtx::new(&cfg.inst_path, &cfg.data_dir, &cfg.dll_dir, &version);
        let mut reports = Vec::new();
        for mode in ["anti-revoke", "coexist"] {
            let r = patch_cache::build_mode(&mut cache, mode, &mut ctx);
            reports.push(json!({ "mode": mode, "report": r }));
        }
        let brief = serde_json::to_string(&reports).unwrap_or_default();
        config.log("INFO", format!("[缓存] 扫描完成 {brief}"));
        report = Value::Array(reports);
    }

    if let Some(plat) = cache.get_mut(weixin::SW_ID).and_then(|v| v.as_object_mut()) {
        plat.insert("last_version".into(), Value::from(version.clone()));
    }
    config.save_cache(&cache)?;

    Ok(json!({
        "version": version,
        "anti-revoke": channels_view(&cfg, "anti-revoke", &cache, &version),
        "coexist": channels_view(&cfg, "coexist", &cache, &version),
        "report": report,
    }))
}

#[tauri::command]
pub async fn scan_patches(state: State<'_, AppState>, force: bool) -> AppResult<Value> {
    let config = state.config.clone();
    blocking(move || scan_all(&config, force)).await
}

fn status_view(config: &crate::config::Config) -> AppResult<Value> {
    let cfg = config.sw_config();
    let version = patch_version(&cfg);
    let cache = config.cache();
    Ok(json!({
        "version": version,
        "anti-revoke": channels_view(&cfg, "anti-revoke", &cache, &version),
        "coexist": channels_view(&cfg, "coexist", &cache, &version),
    }))
}

#[tauri::command]
pub async fn get_patch_status(state: State<'_, AppState>) -> AppResult<Value> {
    let config = state.config.clone();
    // 只读缓存，不触发扫描：扫描是显式动作（「扫描适配」按钮）
    blocking(move || status_view(&config)).await
}

/// 开关补丁，并按渠道关系联动（开启 → 先开 parents、关掉同组其它；关闭 → 先关 children）。
#[tauri::command]
pub async fn toggle_patch(
    state: State<'_, AppState>,
    mode: String,
    channel: String,
    target: Option<bool>,
) -> AppResult<Value> {
    let config = state.config.clone();
    blocking(move || {
        let cfg = config.sw_config();
        let version = patch_version(&cfg);
        let cache = config.cache();
        let ctx = PatchCtx {
            cfg: &cfg,
            version: version.clone(),
        };
        let want = target
            .or_else(|| patch_service::status(&cache, &mode, &channel, &ctx, None).map(|s| !s))
            .ok_or_else(|| AppError::msg("无法识别当前补丁状态，补丁未应用"))?;

        let rel = patch_service::relations_of(&mode, &channel, &version);
        let list = |key: &str| -> Vec<String> {
            rel.get(key)
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };

        let mut order: Vec<(String, bool)> = Vec::new();
        if want {
            for p in list("parents") {
                order.push((p, true));
            }
            for other in patch_service::channel_ids(&mode) {
                if other == channel
                    || list("parents").contains(&other)
                    || list("friends").contains(&other)
                {
                    continue;
                }
                order.push((other, false));
            }
            order.push((channel.clone(), true));
        } else {
            for c in list("children") {
                order.push((c, false));
            }
            order.push((channel.clone(), false));
        }

        let mut msgs = Vec::new();
        for (ch, t) in order {
            match patch_service::switch(&cache, &mode, &ch, Some(t), &ctx, None) {
                Ok(m) => msgs.push(m),
                Err(e) => {
                    if ch == channel {
                        return Err(e);
                    }
                    log::warn!("联动开关 {ch} 失败: {e}");
                }
            }
        }
        config.log("INFO", format!("[补丁] {mode}/{channel} → {want}: {msgs:?}"));

        Ok(json!({
            "message": format!("已{}", if want { "开启" } else { "关闭" }),
            "anti-revoke": channels_view(&cfg, "anti-revoke", &cache, &version),
        }))
    })
    .await
}

#[tauri::command]
pub fn set_channel_enabled(
    state: State<'_, AppState>,
    mode: String,
    channel: String,
    enabled: bool,
) -> AppResult<()> {
    let mut cfg = state.config.sw_config();
    let entry = cfg.disabled_channels.entry(mode.clone()).or_default();
    entry.retain(|c| c != &channel);
    if !enabled {
        entry.push(channel.clone());
    }
    state.config.save_sw_config(&cfg)?;
    Ok(())
}

// ==================== 共存 ====================

#[tauri::command]
pub async fn create_coexist(state: State<'_, AppState>) -> AppResult<String> {
    let config = state.config.clone();
    blocking(move || {
        // 先确保有共存适配缓存
        scan_all(&config, false)?;
        let cfg = config.sw_config();
        let cache = config.cache();
        let name = account::create_coexist(&cfg, &cache, &config)?;
        config.log("INFO", format!("[共存] 已创建 {name}"));
        Ok(name)
    })
    .await
}

#[tauri::command]
pub async fn delete_coexist(state: State<'_, AppState>, accs: Vec<String>) -> AppResult<Value> {
    let config = state.config.clone();
    blocking(move || {
        let cfg = config.sw_config();
        let cache = config.cache();
        let mut ok = Vec::new();
        let mut failed: Map<String, Value> = Map::new();
        for acc in accs {
            match account::delete_coexist(&cfg, &cache, &config, &acc) {
                Ok(()) => ok.push(acc),
                Err(e) => {
                    failed.insert(acc, Value::from(e.to_string()));
                }
            }
        }
        Ok(json!({ "success": ok, "failed": failed }))
    })
    .await
}

#[tauri::command]
pub async fn rebuild_coexist(state: State<'_, AppState>, accs: Vec<String>) -> AppResult<Value> {
    let config = state.config.clone();
    blocking(move || {
        let cfg = config.sw_config();
        let cache = config.cache();
        let mut ok = Vec::new();
        let mut failed: Map<String, Value> = Map::new();
        for acc in accs {
            match account::rebuild_coexist(&cfg, &cache, &acc) {
                Ok(name) => ok.push(name),
                Err(e) => {
                    failed.insert(acc, Value::from(e.to_string()));
                }
            }
        }
        Ok(json!({ "success": ok, "failed": failed }))
    })
    .await
}

// ==================== 进程 / 登录 ====================

#[tauri::command]
pub async fn kill_mutex(state: State<'_, AppState>) -> AppResult<usize> {
    let config = state.config.clone();
    blocking(move || {
        let cfg = config.sw_config();
        let n = account::kill_mutexes(&cfg);
        config.log("INFO", format!("[互斥体] 手动查杀关闭 {n} 个"));
        Ok(n)
    })
    .await
}

#[tauri::command]
pub async fn login_accounts(
    state: State<'_, AppState>,
    accs: Vec<String>,
) -> AppResult<usize> {
    if accs.is_empty() {
        return Err(AppError::msg("没有选择账号"));
    }
    let cfg = state.config.sw_config();
    let version = short_version(&cfg);
    let runtime = state.runtime.clone();
    let config = state.config.clone();
    let cache = state.config.cache();
    let count = accs.len();
    blocking(move || {
        let ids = account::scan_ids(&cfg);
        let coexist: Vec<String> = ids
            .iter()
            .filter(|(_, kind)| kind == "coexist")
            .map(|(id, _)| id.clone())
            .collect();
        let coexist_set: HashSet<String> = coexist.iter().map(|id| id.to_lowercase()).collect();
        let acc_map = config.acc_map();
        let rt = runtime.lock().map(|g| g.clone()).unwrap_or_default();
        let is_live = |key: &str| {
            rt.get(key)
                .map(|r| r.pid != 0 && proc::is_alive(r.pid))
                .unwrap_or(false)
        };
        let wxid_of = |id: &str| {
            acc_map
                .get(id)
                .and_then(|v| v.get("wxid"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };

        let mut targets: Vec<String> = Vec::new();
        let mut used: HashSet<String> = HashSet::new();
        for acc in &accs {
            // 已经是一个独立运行实例，直接使用。
            if coexist_set.contains(&acc.to_lowercase()) {
                if used.insert(acc.to_lowercase()) {
                    targets.push(acc.clone());
                }
                continue;
            }

            // 本地账号已绑定过实例：直接启动那个实例。
            if let Some(exe) = coexist
                .iter()
                .find(|exe| wxid_of(exe) == *acc)
                .cloned()
            {
                if used.insert(exe.to_lowercase()) {
                    targets.push(exe);
                }
                continue;
            }

            // 未绑定：优先复用空闲实例；没有就新建一个独立实例。
            let idle = coexist
                .iter()
                .find(|exe| {
                    wxid_of(exe).is_empty()
                        && !is_live(exe)
                        && !used.contains(&exe.to_lowercase())
                })
                .cloned();
            let exe = match idle {
                Some(exe) => exe,
                None => account::create_coexist(&cfg, &cache, &config)?,
            };
            // 先把选中的本地账号和这个实例绑定，登录成功后 profile 反查到真实 wxid 时会再次校正。
            let mut patch = Map::new();
            patch.insert("wxid".to_string(), Value::String(acc.clone()));
            config.update_acc(&exe, patch)?;
            if used.insert(exe.to_lowercase()) {
                targets.push(exe);
            }
        }

        // 启动前：实例自己的登录配置丢了/被清空 → 用该账号的快照还原
        for exe in &targets {
            login_cfg::restore_for_instance(&config, &cfg, exe);
        }

        let done = account::login(&cfg, &targets, &version, &runtime)?;
        if done == 0 {
            return Err(AppError::msg("没有成功打开登录窗口"));
        }
        // 登录流程结束后把各实例当前的登录配置记成账号快照
        for exe in &targets {
            login_cfg::backup_for_instance(&config, &cfg, exe);
        }
        config.log("INFO", format!("[登录] 成功打开 {done}/{count} 个账号登录窗"));
        Ok(done)
    })
    .await
}

#[tauri::command]
pub fn quit_account(state: State<'_, AppState>, acc: String) -> bool {
    let ok = account::close_account(&state.config, &state.runtime, &acc);
    if ok {
        let cfg = state.config.sw_config();
        login_cfg::backup_after_exit(&state.config, &cfg, &acc);
    }
    ok
}

#[tauri::command]
pub fn switch_window(state: State<'_, AppState>, acc: String) -> bool {
    account::switch_window(&state.runtime, &acc)
}

#[tauri::command]
pub async fn fetch_login_size(state: State<'_, AppState>) -> AppResult<String> {
    let config = state.config.clone();
    blocking(move || {
        let mut cfg = config.sw_config();
        let size = account::fetch_login_size(&cfg)?;
        cfg.login_size = size.clone();
        config.save_sw_config(&cfg)?;
        Ok(size)
    })
    .await
}

// ==================== 目录 / 日志 / 窗口 ====================

#[tauri::command]
pub fn open_config_dir(state: State<'_, AppState>) {
    let cfg = state.config.sw_config();
    if let Some(dir) = account::config_dir(&cfg) {
        account::open_dir(&dir);
    }
}

#[tauri::command]
pub fn open_dll_dir(state: State<'_, AppState>) {
    let cfg = state.config.sw_config();
    account::open_dir(&cfg.dll_dir);
}

#[tauri::command]
pub fn open_install_dir(state: State<'_, AppState>) {
    let cfg = state.config.sw_config();
    account::open_dir(&cfg.inst_path);
}

#[tauri::command]
pub fn open_data_dir(state: State<'_, AppState>) {
    let cfg = state.config.sw_config();
    account::open_dir(&cfg.data_dir);
}

#[tauri::command]
pub fn open_log_dir(state: State<'_, AppState>) {
    account::open_dir(&state.config.paths.logs.to_string_lossy());
}

#[tauri::command]
pub fn open_user_dir(state: State<'_, AppState>) {
    account::open_dir(&state.config.paths.data.to_string_lossy());
}

#[tauri::command]
pub fn open_path(path: String) {
    account::open_dir(&path);
}

#[tauri::command]
pub fn read_log(state: State<'_, AppState>, lines: usize) -> String {
    let text = std::fs::read_to_string(state.config.log_path()).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines.max(1));
    all[start..].join("\n")
}

#[tauri::command]
pub fn log_path(state: State<'_, AppState>) -> String {
    state.config.log_path().to_string_lossy().to_string()
}

// 窗口按钮（自绘标题栏）
#[tauri::command]
pub fn win_minimize(window: tauri::Window) {
    let _ = window.minimize();
}

#[tauri::command]
pub fn win_toggle_maximize(window: tauri::Window) {
    let max = window.is_maximized().unwrap_or(false);
    if max {
        let _ = window.unmaximize();
    } else {
        let _ = window.maximize();
    }
}

#[tauri::command]
pub fn win_close(window: tauri::Window) {
    let _ = window.close();
}
