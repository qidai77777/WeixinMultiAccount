//! 登录配置快照：每个账号备份一份微信的登录配置文件（思路同极峰多聊）。
//!
//! 微信 4.x 把"上次登录的账号 / 自动登录"状态写在各自的配置文件里：
//! - 原生实例：`all_users/config/global_config`（+ `.crc`）
//! - 共存实例：`all_users/config/global_confi1`、`global_confi2`…（+ `.crc`，只改了最后一个字符）
//!
//! 这个文件一旦丢失 / 被清空，下次启动就退回到扫码或手机确认。这里：
//! - 登录窗口关闭后、账号正常退出后 → 把实例当前的配置备份为
//!   `UserFiles/ConfigBak/<wxid>_global_config`（+ `.crc`）；
//! - 下次启动前 → 如果实例自己的配置文件缺失或为空，而该账号有快照，就用快照还原。
//!
//! 只在"实例配置缺失/为空"时还原：文件还在就说明是微信自己写的，优先信它。

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{Config, SwConfig};
use crate::patch::service as patch_service;
use crate::weixin;

/// 实例自己的配置文件：`(配置, crc)`
///
/// `exe = Some("Weixi1.exe")` → `global_confi1` / `global_confi1.crc`；
/// `exe = None`（原生）→ `global_config` / `global_config.crc`。
pub fn instance_files(cfg: &SwConfig, exe: Option<&str>) -> Option<(PathBuf, PathBuf)> {
    let addr = weixin::list(&["config_addresses"]).into_iter().next()?;
    let base = PathBuf::from(weixin::resolve_addr(
        &addr,
        &cfg.inst_path,
        &cfg.data_dir,
        &cfg.dll_dir,
    ));
    let dir = base.parent()?.to_path_buf();
    let name = base.file_name()?.to_string_lossy().to_string();
    if name.is_empty() {
        return None;
    }
    let conf = match exe.and_then(patch_service::derive_ordinal) {
        Some(ordinal) => {
            // `global_config` → `global_confi` + 序号
            let stem: String = name.chars().take(name.chars().count().saturating_sub(1)).collect();
            format!("{stem}{ordinal}")
        }
        None => name,
    };
    let crc = format!("{conf}.crc");
    Some((dir.join(conf), dir.join(crc)))
}

fn snap_dir(config: &Config) -> PathBuf {
    config.paths.data.join("ConfigBak")
}

/// 快照文件：`<data>/ConfigBak/<wxid>_<原始配置文件名>`（+ `.crc`）
fn snap_files(config: &Config, wxid: &str) -> (PathBuf, PathBuf) {
    let base = weixin::list(&["config_addresses"])
        .into_iter()
        .next()
        .and_then(|a| {
            Path::new(&a)
                .file_name()
                .map(|x| x.to_string_lossy().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "global_config".to_string());
    let dir = snap_dir(config);
    (
        dir.join(format!("{wxid}_{base}")),
        dir.join(format!("{wxid}_{base}.crc")),
    )
}

/// 备份：把实例当前的配置文件存成该 wxid 的快照。
///
/// 源文件读不到 / 为空（比如实例从没起过）时直接跳过，返回 `false`。
pub fn backup(config: &Config, cfg: &SwConfig, wxid: &str, exe: Option<&str>) -> bool {
    let wxid = wxid.trim();
    if wxid.is_empty() {
        return false;
    }
    let Some((conf, crc)) = instance_files(cfg, exe) else {
        return false;
    };
    let Ok(data) = fs::read(&conf) else {
        return false;
    };
    if data.is_empty() {
        return false;
    }
    if let Err(e) = fs::create_dir_all(snap_dir(config)) {
        log::warn!("[登录配置] 创建快照目录失败: {e}");
        return false;
    }
    let (snap, snap_crc) = snap_files(config, wxid);
    if let Err(e) = fs::write(&snap, &data) {
        log::warn!("[登录配置] 写快照失败 {}: {e}", snap.display());
        return false;
    }
    // crc 要跟配置成对：源 crc 不在就把快照里旧的 crc 删掉，免得配上不配套的
    match fs::read(&crc) {
        Ok(c) if !c.is_empty() => {
            let _ = fs::write(&snap_crc, c);
        }
        _ => {
            let _ = fs::remove_file(&snap_crc);
        }
    }
    log::info!(
        "[登录配置] 已备份 {wxid} ← {}（{} 字节）",
        conf.display(),
        data.len()
    );
    true
}

/// 启动前检查：实例配置缺失 / 为空、而账号有快照 → 用快照还原。返回是否还原了。
pub fn restore_if_missing(config: &Config, cfg: &SwConfig, wxid: &str, exe: Option<&str>) -> bool {
    let wxid = wxid.trim();
    if wxid.is_empty() {
        return false;
    }
    let Some((conf, crc)) = instance_files(cfg, exe) else {
        return false;
    };
    let (snap, snap_crc) = snap_files(config, wxid);
    let Ok(data) = fs::read(&snap) else {
        return false;
    };
    if data.is_empty() {
        return false;
    }
    let present = fs::metadata(&conf).map(|m| m.len() > 0).unwrap_or(false);
    if present {
        return false; // 实例配置还在 → 信微信自己写的
    }
    if let Some(dir) = conf.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(e) = fs::write(&conf, &data) {
        log::warn!("[登录配置] 还原失败 {}: {e}", conf.display());
        return false;
    }
    match fs::read(&snap_crc) {
        Ok(c) if !c.is_empty() => {
            let _ = fs::write(&crc, c);
        }
        _ => {
            let _ = fs::remove_file(&crc);
        }
    }
    log::info!(
        "[登录配置] {wxid} 的实例配置缺失，已用快照还原 → {}（{} 字节）",
        conf.display(),
        data.len()
    );
    config.log(
        "INFO",
        format!("[登录配置] {wxid} 实例配置缺失，已从快照还原 → {}", conf.display()),
    );
    true
}

fn bound_wxid(config: &Config, exe: &str) -> String {
    config
        .acc_map()
        .get(exe)
        .and_then(|v| v.get("wxid"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// 共存实例（`WeixiN.exe`）：按 SwAccData 里绑定的 wxid 备份
pub fn backup_for_instance(config: &Config, cfg: &SwConfig, exe: &str) -> bool {
    let wxid = bound_wxid(config, exe);
    if wxid.is_empty() {
        return false;
    }
    backup(config, cfg, &wxid, Some(exe))
}

/// 共存实例（`WeixiN.exe`）：启动前按绑定的 wxid 检查 / 还原
pub fn restore_for_instance(config: &Config, cfg: &SwConfig, exe: &str) -> bool {
    let wxid = bound_wxid(config, exe);
    if wxid.is_empty() {
        return false;
    }
    restore_if_missing(config, cfg, &wxid, Some(exe))
}

/// 账号退出后的备份：`acc` 是运行态的键 —— 共存实例是 exe 名，本地账号是 wxid。
pub fn backup_after_exit(config: &Config, cfg: &SwConfig, acc: &str) {
    if patch_service::derive_ordinal(acc).is_some() {
        backup_for_instance(config, cfg, acc);
    } else if acc.to_ascii_lowercase().starts_with("wxid") {
        backup(config, cfg, acc, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> SwConfig {
        SwConfig {
            inst_path: r"C:\Weixin\Weixin.exe".into(),
            data_dir: r"D:\xwechat_files".into(),
            dll_dir: r"C:\Weixin\4.0.0".into(),
            ..Default::default()
        }
    }

    #[test]
    fn instance_config_names_follow_exe() {
        let c = cfg();
        let (conf, crc) = instance_files(&c, None).unwrap();
        assert_eq!(conf.file_name().unwrap(), "global_config");
        assert_eq!(crc.file_name().unwrap(), "global_config.crc");

        let (conf, crc) = instance_files(&c, Some("Weixi1.exe")).unwrap();
        assert_eq!(conf.file_name().unwrap(), "global_confi1");
        assert_eq!(crc.file_name().unwrap(), "global_confi1.crc");
        assert_eq!(
            conf.parent().unwrap().to_string_lossy().replace('\\', "/"),
            "D:/xwechat_files/all_users/config"
        );
    }
}