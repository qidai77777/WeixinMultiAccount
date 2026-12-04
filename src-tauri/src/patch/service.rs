//! 补丁服务：状态识别、开关、共存程序打补丁。
//!
//! 关键约定：
//! - 识别 = 逐条比较"文件当前字节"与缓存里的 `modified`（开）/ `original`（关）；
//! - 写入 = 先备份 `.bak`，再按偏移覆写；`!!` 在共存场景替换为序号字节；
//! - 共存 = 克隆 `Weixin.exe` / `Weixin.dll` 为 `Weixi?.exe` / `Weixi?.dll` 并打上序号补丁。

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::config::SwConfig;
use crate::error::{AppError, AppResult};
use crate::patch::cache;
use crate::util::hex_bytes;
use crate::weixin;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ChannelInfo {
    pub id: String,
    pub alias: String,
    pub introduce: String,
    pub authors: Vec<String>,
    pub enabled: bool,
    pub status: Option<bool>,
    pub relations: Value,
    /// 该模式是否已经扫描过（缓存里有渠道节点）→ 用来区分「未扫描」和「确实未适配」
    pub scanned: bool,
    pub adapted: bool,
}

pub struct PatchCtx<'a> {
    pub cfg: &'a SwConfig,
    pub version: String,
}

impl<'a> PatchCtx<'a> {
    pub fn new(cfg: &'a SwConfig) -> Self {
        // 规则按完整版本（4 段）适配，避免 4.0.6.40 / 4.1.6.40 这类版本
        // 被截成 3 段后错误回退到别的构建。
        let version = weixin::version_of(&cfg.inst_path).unwrap_or_default();
        Self { cfg, version }
    }

    fn resolve(&self, addr: &str) -> String {
        weixin::resolve_addr(addr, &self.cfg.inst_path, &self.cfg.data_dir, &self.cfg.dll_dir)
    }
}

pub fn channel_ids(mode: &str) -> Vec<String> {
    weixin::at(&[mode, "channels"])
        .and_then(|v| v.as_object())
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

pub fn channel_meta(mode: &str, channel: &str) -> (String, String, Vec<String>) {
    let base = [mode, "channels", channel];
    let alias = weixin::text(&[base[0], base[1], base[2], "alias"]);
    let introduce = weixin::text(&[base[0], base[1], base[2], "introduce"]);
    let authors = weixin::list(&[base[0], base[1], base[2], "authors"]);
    (alias, introduce, authors)
}

/// 渠道关系（parents / children / friends）
pub fn relations_of(mode: &str, channel: &str, version: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for k in ["parents", "children", "friends"] {
        out.insert(k.into(), json!([]));
    }
    let Some(ch) = weixin::at(&[mode, "channels", channel]) else {
        return out;
    };
    // 渠道级 relation 优先
    if let Some(rel) = ch.get("relation") {
        if let Some(v) = crate::patch::rules::relation_of(rel, version) {
            for (k, val) in v {
                if ["parents", "children", "friends"].contains(&k.as_str()) {
                    out.insert(k, val);
                }
            }
            return out;
        }
    }
    // 规则里内嵌的 relation
    if let Some(rules) = ch.get("features").and_then(|v| v.as_array()) {
        for f in rules {
            if let Some(list) = f.get("patch_rules").and_then(|v| v.as_array()) {
                for r in list {
                    if let Some(v) = crate::patch::rules::relation_of(r, version) {
                        for key in ["parents", "children", "friends"] {
                            if let Some(arr) = v.get(key).and_then(|x| x.as_array()) {
                                let target = out
                                    .entry(key.to_string())
                                    .or_insert_with(|| json!([]))
                                    .as_array_mut();
                                if let Some(t) = target {
                                    for item in arr {
                                        if !t.contains(item) {
                                            t.push(item.clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn rel_list(rel: &Map<String, Value>, key: &str) -> Vec<String> {
    rel.get(key)
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// 共存账号的地址映射：`%dll_dir%/Weixin.dll` → `%dll_dir%/Weixi3.dll`
pub fn map_addr_for_coexist(addr: &str, ordinal: &str) -> String {
    let ch = weixin::coexist_channel();
    let Some(map) = weixin::at(&["coexist", "channels", &ch, "patch_wildcard"])
        .and_then(|v| v.as_object())
    else {
        return addr.to_string();
    };
    match map.get(addr).and_then(|v| v.as_str()) {
        Some(tpl) => tpl.replace('?', ordinal),
        None => addr.to_string(),
    }
}

fn ordinal_byte(ordinal: &str) -> u8 {
    ordinal.chars().next().map(|c| c as u8).unwrap_or(b'1')
}

fn with_ordinal(hex: &str, ordinal: Option<&str>) -> String {
    match ordinal {
        Some(o) => hex.replace("!!", &format!("{:02X}", ordinal_byte(o))),
        None => hex.to_string(),
    }
}

/// 识别某渠道当前是否已打补丁：`Some(true)` 开 / `Some(false)` 关 / `None` 未知。
pub fn status(
    cache: &Value,
    mode: &str,
    channel: &str,
    ctx: &PatchCtx,
    ordinal: Option<&str>,
) -> Option<bool> {
    if ctx.version.is_empty() {
        return None;
    }
    let entries = cache::precise_entries(cache, mode, channel, &ctx.version);
    if entries.is_empty() {
        return None;
    }
    let mut saw_on = false;
    let mut saw_off = false;

    for entry in entries {
        let addr = entry.get("addr").and_then(|v| v.as_str()).unwrap_or("");
        let real_addr = match ordinal {
            Some(o) => map_addr_for_coexist(addr, o),
            None => addr.to_string(),
        };
        let real = ctx.resolve(&real_addr);
        let Ok(mut f) = fs::File::open(&real) else {
            return None;
        };
        let Some(patches) = entry.get("patches").and_then(|v| v.as_array()) else {
            continue;
        };
        for p in patches {
            let offset = p.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as u64;
            let on_hex = with_ordinal(
                p.get("modified").and_then(|v| v.as_str()).unwrap_or(""),
                ordinal,
            );
            let off_hex = with_ordinal(
                p.get("original").and_then(|v| v.as_str()).unwrap_or(""),
                ordinal,
            );
            let on = hex_bytes(&on_hex);
            let off = hex_bytes(&off_hex);
            if on.is_empty() || off.is_empty() {
                continue;
            }
            let mut buf = vec![0u8; on.len()];
            if f.seek(SeekFrom::Start(offset)).is_err() || f.read_exact(&mut buf).is_err() {
                return None;
            }
            if buf == on {
                saw_on = true;
            } else if buf == off {
                saw_off = true;
            } else {
                return None; // 既不是开也不是关 → 版本/字节不匹配
            }
        }
    }
    match (saw_on, saw_off) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// 开关补丁；`target = None` 表示按当前状态取反。
pub fn switch(
    cache: &Value,
    mode: &str,
    channel: &str,
    target: Option<bool>,
    ctx: &PatchCtx,
    ordinal: Option<&str>,
) -> AppResult<String> {
    if ctx.version.is_empty() {
        return Err(AppError::msg("无法获取微信版本，请先检查安装路径"));
    }
    let want = match target {
        Some(t) => t,
        None => match status(cache, mode, channel, ctx, ordinal) {
            Some(cur) => !cur,
            None => return Err(AppError::msg("无法识别当前补丁状态，补丁未应用")),
        },
    };
    let entries = cache::precise_entries(cache, mode, channel, &ctx.version);
    if entries.is_empty() {
        return Err(AppError::msg(format!(
            "当前版本 {} 没有可用的适配（请先扫描补丁）",
            ctx.version
        )));
    }

    for entry in entries {
        let addr = entry.get("addr").and_then(|v| v.as_str()).unwrap_or("");
        let real_addr = if ordinal.is_some() {
            map_addr_for_coexist(addr, ordinal.unwrap())
        } else {
            addr.to_string()
        };
        let real = ctx.resolve(&real_addr);
        let path = Path::new(&real);
        if !path.is_file() {
            continue;
        }
        let Some(patches) = entry.get("patches").and_then(|v| v.as_array()) else {
            continue;
        };
        write_patches(path, patches, want, ordinal)?;
    }

    let label = if mode == "anti-revoke" {
        "防撤回"
    } else {
        "共存"
    };
    Ok(format!("成功{}：{}", if want { "开启" } else { "关闭" }, label))
}

/// 保证 `.bak` 是当前文件版本的干净备份。
///
/// 微信升级后 `Weixin.dll` 会被替换成新版本，但旧的 `.bak` 还留在原地；
/// 这里通过文件版本判断，版本变化就重新备份，避免拿旧版本文件去“恢复”。
fn ensure_backup(path: &Path, bak: &Path) -> AppResult<()> {
    use crate::win::version::file_version;

    let refresh = match (file_version(path), file_version(bak)) {
        (Some(current), Some(backup)) => current != backup,
        (Some(_), None) => true,
        (None, _) => !bak.exists(),
    };
    if refresh {
        fs::copy(path, bak)?;
    }
    Ok(())
}

fn write_patches(
    path: &Path,
    patches: &[Value],
    on: bool,
    ordinal: Option<&str>,
) -> AppResult<()> {
    // 首次修改前备份；微信升级导致文件版本变化时刷新备份，避免留下旧版本 DLL。
    let bak = PathBuf::from(format!("{}.bak", path.display()));
    ensure_backup(path, &bak)?;
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    for p in patches {
        let offset = p.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
        let hex = if on {
            p.get("modified").and_then(|v| v.as_str()).unwrap_or("")
        } else {
            p.get("original").and_then(|v| v.as_str()).unwrap_or("")
        };
        let hex = with_ordinal(hex, ordinal);
        let bytes = hex_bytes(&hex);
        if bytes.is_empty() {
            continue;
        }
        f.seek(SeekFrom::Start(offset))?;
        f.write_all(&bytes)?;
    }
    f.flush()?;
    Ok(())
}

/// 从账号名反推共存序号（`Weixi3.exe` + `Weixi?.exe` → `3`）
pub fn derive_ordinal(acc: &str) -> Option<String> {
    let wildcard = weixin::coexist_exe_wildcard();
    if wildcard.is_empty() {
        return None;
    }
    let w: Vec<char> = wildcard.chars().collect();
    let a: Vec<char> = acc.chars().collect();
    if w.len() != a.len() {
        return None;
    }
    let mut found = None;
    for i in 0..w.len() {
        if w[i] == '?' {
            if found.is_some() {
                return None;
            }
            found = Some(a[i].to_string());
        } else if w[i].to_ascii_lowercase() != a[i].to_ascii_lowercase() {
            return None;
        }
    }
    found
}

/// 找一个还没被占用的序号
pub fn next_free_ordinal(inst_dir: &Path, existing: &[String]) -> Option<String> {
    let wildcard = weixin::coexist_exe_wildcard();
    let ordinals = weixin::ordinals();
    for ch in ordinals.chars() {
        let exe = inst_dir.join(wildcard.replace('?', &ch.to_string()));
        let taken = existing.iter().any(|a| a.eq_ignore_ascii_case(
            exe.file_name().unwrap_or_default().to_str().unwrap_or(""),
        ));
        if !exe.exists() && !taken {
            return Some(ch.to_string());
        }
    }
    None
}

/// 从已有的同版本副本推导序号补丁偏移。
///
/// 微信 4.x 的共存副本本质上只把若干处特征串里的序号字符替换掉；
/// 当补丁缓存没有当前版本的适配条目时，只要机器上已经有一个可用的
/// `Weixi?.exe / Weixi?.dll`，就可以用它反推出这些位置，直接派生新副本。
fn ordinal_offsets(original: &[u8], template: &[u8], template_ord: u8) -> AppResult<Vec<usize>> {
    if original.len() != template.len() {
        return Err(AppError::msg("原始程序与现有账号程序大小不一致，无法派生"));
    }
    let mut offsets = Vec::new();
    for (i, (&a, &b)) in original.iter().zip(template.iter()).enumerate() {
        if a != b {
            if b != template_ord {
                return Err(AppError::msg("现有账号程序的补丁形态无法识别"));
            }
            offsets.push(i);
        }
    }
    if offsets.is_empty() {
        return Err(AppError::msg("现有账号程序没有可复用的序号补丁"));
    }
    Ok(offsets)
}

fn clone_with_ordinal(
    original_path: &Path,
    template_path: &Path,
    target_path: &Path,
    template_ord: u8,
    target_ord: u8,
) -> AppResult<()> {
    if target_path.exists() {
        return Err(AppError::msg(format!(
            "目标文件已存在：{}",
            target_path.display()
        )));
    }
    let original = fs::read(original_path)?;
    let template = fs::read(template_path)?;
    let offsets = ordinal_offsets(&original, &template, template_ord)?;

    let mut bytes = original;
    for i in offsets {
        bytes[i] = target_ord;
    }
    let tmp = target_path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, bytes)?;
    if let Err(e) = fs::rename(&tmp, target_path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// 从现有副本派生一套新的账号程序（exe + dll）。
fn create_coexist_from_template(
    cfg: &SwConfig,
    ordinal: &str,
    exe_wildcard: &str,
) -> AppResult<String> {
    let target_ord = ordinal
        .chars()
        .next()
        .filter(|c| c.is_ascii())
        .map(|c| c as u8)
        .ok_or_else(|| AppError::msg("无效的账号序号"))?;

    let dir = weixin::install_dir(&cfg.inst_path)
        .ok_or_else(|| AppError::msg("未设置安装路径"))?;
    let dll_dir = if cfg.dll_dir.trim().is_empty() {
        dir.clone()
    } else {
        PathBuf::from(&cfg.dll_dir)
    };
    // 新 exe 配旧 dll 会得到一个启动异常的共存程序，先拦下来。
    if weixin::dll_matches_exe(&cfg.inst_path, &dll_dir.to_string_lossy()) == Some(false) {
        return Err(AppError::msg(
            "主程序与版本资源目录版本不一致，请先在设置里重新探测路径",
        ));
    }
    let origin_exe = dir.join(weixin::exe_name());
    let origin_dll = dll_dir.join("Weixin.dll");
    if !origin_exe.is_file() || !origin_dll.is_file() {
        return Err(AppError::msg("找不到 Weixin.exe / Weixin.dll"));
    }

    // 优先使用序号 1 的现成副本作为模板；没有就找任意一个完整的副本。
    let mut templates: Vec<(PathBuf, String)> = Vec::new();
    for e in fs::read_dir(&dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.eq_ignore_ascii_case(&weixin::exe_name()) {
            continue;
        }
        if !crate::util::glob_match(&name, exe_wildcard) {
            continue;
        }
        if let Some(ord) = derive_ordinal(&name) {
            templates.push((e.path(), ord));
        }
    }
    templates.sort_by_key(|(_, ord)| if ord == "1" { 0 } else { 1 });

    let (template_exe, template_ord) = templates
        .into_iter()
        .next()
        .ok_or_else(|| AppError::msg("还没有可用的现有账号程序，无法派生"))?;
    let template_ord = template_ord
        .chars()
        .next()
        .map(|c| c as u8)
        .ok_or_else(|| AppError::msg("现有账号程序序号无效"))?;
    let template_stem = template_exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| AppError::msg("现有账号程序文件名无效"))?;
    let template_dll = dll_dir.join(format!("{template_stem}.dll"));
    if !template_dll.is_file() {
        return Err(AppError::msg(format!(
            "现有账号程序缺少配套 DLL：{}",
            template_dll.display()
        )));
    }

    let target_exe_name = exe_wildcard.replace('?', ordinal);
    let target_exe = dir.join(&target_exe_name);
    let target_stem = template_stem.replacen(
        char::from(template_ord),
        &char::from(target_ord).to_string(),
        1,
    );
    let target_dll = dll_dir.join(format!("{target_stem}.dll"));

    clone_with_ordinal(&origin_exe, &template_exe, &target_exe, template_ord, target_ord)?;
    if let Err(e) = clone_with_ordinal(&origin_dll, &template_dll, &target_dll, template_ord, target_ord) {
        let _ = fs::remove_file(&target_exe);
        return Err(e);
    }
    Ok(target_exe_name)
}

/// 创建一套共存程序（exe + dll），返回新 exe 名。
pub fn create_coexist_files(
    cfg: &SwConfig,
    cache: &Value,
    ordinal: &str,
    version: &str,
) -> AppResult<String> {
    if !cfg.dll_dir.trim().is_empty()
        && weixin::dll_matches_exe(&cfg.inst_path, &cfg.dll_dir) == Some(false)
    {
        return Err(AppError::msg(
            "主程序与版本资源目录版本不一致，请先在设置里重新探测路径",
        ));
    }
    let ch = weixin::coexist_channel();
    let exe_wildcard = weixin::coexist_exe_wildcard();
    let entries = cache::precise_entries(cache, "coexist", &ch, version);
    if entries.is_empty() {
        return create_coexist_from_template(cfg, ordinal, &exe_wildcard).map_err(|e| {
            AppError::msg(format!(
                "当前版本 {version} 尚未适配，且无法从现有账号程序派生：{e}"
            ))
        });
    }
    let ctx = PatchCtx {
        cfg,
        version: version.to_string(),
    };

    let mut created: Vec<PathBuf> = Vec::new();
    for entry in &entries {
        let addr = entry.get("addr").and_then(|v| v.as_str()).unwrap_or("");
        let origin = ctx.resolve(addr);
        let origin_path = Path::new(&origin);
        if !origin_path.is_file() {
            continue;
        }
        let wildcard = entry
            .get("wildcard")
            .and_then(|v| v.as_str())
            .unwrap_or(&exe_wildcard);
        let new_name = wildcard.replace('?', ordinal);
        let new_path = origin_path
            .parent()
            .map(|p| p.join(&new_name))
            .ok_or_else(|| AppError::msg("无法确定共存文件目录"))?;

        fs::copy(origin_path, &new_path)?;
        created.push(new_path.clone());

        if let Some(patches) = entry.get("patches").and_then(|v| v.as_array()) {
            if let Err(e) = write_patches(&new_path, patches, true, Some(ordinal)) {
                for p in &created {
                    let _ = fs::remove_file(p);
                }
                return Err(e);
            }
        }
    }

    Ok(exe_wildcard.replace('?', ordinal))
}

/// 删除共存文件（exe + dll）；找不到适配时至少删掉入口 exe。
pub fn delete_coexist_files(cfg: &SwConfig, cache: &Value, acc: &str) -> AppResult<()> {
    let version = weixin::version_of(&cfg.inst_path).unwrap_or_default();
    let ordinal = derive_ordinal(acc);
    let ch = weixin::coexist_channel();
    let entries = cache::precise_entries(cache, "coexist", &ch, &version);

    if let Some(ord) = ordinal.as_deref() {
        if !entries.is_empty() {
            let ctx = PatchCtx {
                cfg,
                version: version.clone(),
            };
            for entry in &entries {
                let addr = entry.get("addr").and_then(|v| v.as_str()).unwrap_or("");
                let wildcard = entry.get("wildcard").and_then(|v| v.as_str()).unwrap_or("");
                if wildcard.is_empty() {
                    continue;
                }
                let real = ctx.resolve(addr);
                if let Some(parent) = Path::new(&real).parent() {
                    let _ = fs::remove_file(parent.join(wildcard.replace('?', ord)));
                }
            }
        }
    }

    // 退化/兜底：直接删安装目录下的同名 exe，以及同名的 dll。
    // 派生出来的账号没有缓存条目，也必须能完整删除/重建。
    if let Some(dir) = weixin::install_dir(&cfg.inst_path) {
        let _ = fs::remove_file(dir.join(acc));
    }
    if let Some(stem) = Path::new(acc).file_stem().and_then(|s| s.to_str()) {
        let dll_dir = if cfg.dll_dir.trim().is_empty() {
            weixin::install_dir(&cfg.inst_path).unwrap_or_default()
        } else {
            PathBuf::from(&cfg.dll_dir)
        };
        if !dll_dir.as_os_str().is_empty() {
            let _ = fs::remove_file(dll_dir.join(format!("{stem}.dll")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_new_ordinal_from_existing_clone() {
        let dir = std::env::temp_dir().join(format!(
            "weixin-multi-account-coexist-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let exe_original = b"Weixin.dll".to_vec();
        let mut exe_template = exe_original.clone();
        exe_template[5] = b'1';
        let dll_original = b"XWeChat_App_Instance".to_vec();
        let mut dll_template = dll_original.clone();
        dll_template[6] = b'1';

        fs::write(dir.join("Weixin.exe"), &exe_original).unwrap();
        fs::write(dir.join("Weixi1.exe"), &exe_template).unwrap();
        fs::write(dir.join("Weixin.dll"), &dll_original).unwrap();
        fs::write(dir.join("Weixi1.dll"), &dll_template).unwrap();

        let cfg = SwConfig {
            inst_path: dir.join("Weixin.exe").to_string_lossy().into_owned(),
            dll_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let name = create_coexist_from_template(&cfg, "2", "Weixi?.exe").unwrap();
        assert_eq!(name, "Weixi2.exe");
        let new_exe = fs::read(dir.join("Weixi2.exe")).unwrap();
        let new_dll = fs::read(dir.join("Weixi2.dll")).unwrap();
        assert_eq!(new_exe[5], b'2');
        assert_eq!(new_dll[6], b'2');

        let _ = fs::remove_dir_all(&dir);
    }
}
