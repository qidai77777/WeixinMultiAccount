//! 补丁适配缓存：扫描 DLL/EXE 的特征码 → 生成 `SwCache.json`。
//!
//! 结构（平台层是必需的，否则会跨平台串数据）：
//! ```text
//! { "Weixin": { "<mode>": { "channels": { "<ch>": {
//!       "precise_ver_adaptations": { "<ver>": [ { addr, wildcard, patches: [...] } ] },
//!       "relations": { "parents": [], "children": [], "friends": [] }
//! } } } } }
//! ```

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::patch::rules;
use crate::weixin;

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ScanReport {
    pub scanned: usize,
    pub cached: usize,
    pub deprecated: usize,
    pub failed: usize,
    pub channels: usize,
    pub elapsed_ms: u64,
}

pub struct ScanCtx {
    pub inst_path: String,
    pub data_dir: String,
    pub dll_dir: String,
    pub version: String,
    files: HashMap<PathBuf, std::sync::Arc<Vec<u8>>>,
}

impl ScanCtx {
    pub fn new(inst_path: &str, data_dir: &str, dll_dir: &str, version: &str) -> Self {
        Self {
            inst_path: inst_path.to_string(),
            data_dir: data_dir.to_string(),
            dll_dir: dll_dir.to_string(),
            version: version.to_string(),
            files: HashMap::new(),
        }
    }

    fn bytes(&mut self, path: &Path) -> Option<std::sync::Arc<Vec<u8>>> {
        if let Some(b) = self.files.get(path) {
            return Some(b.clone());
        }
        let data = fs::read(path).ok()?;
        let arc = std::sync::Arc::new(data);
        self.files.insert(path.to_path_buf(), arc.clone());
        Some(arc)
    }

    fn resolve(&self, addr: &str) -> String {
        weixin::resolve_addr(addr, &self.inst_path, &self.data_dir, &self.dll_dir)
    }
}

/// 扫描一个模式的全部渠道，写进 `root["Weixin"][mode]`。
pub fn build_mode(root: &mut Value, mode: &str, ctx: &mut ScanCtx) -> ScanReport {
    let started = std::time::Instant::now();
    let mut report = ScanReport::default();

    let Some(channels) = weixin::at(&[mode, "channels"]).and_then(|v| v.as_object()) else {
        return report;
    };

    // 确保平台节点存在（缺这层会跨平台串数据）
    if !root.is_object() {
        *root = json!({});
    }
    let plat = root
        .as_object_mut()
        .unwrap()
        .entry(weixin::SW_ID)
        .or_insert_with(|| json!({}));
    if !plat.is_object() {
        *plat = json!({});
    }
    let mode_node = plat
        .as_object_mut()
        .unwrap()
        .entry(mode.to_string())
        .or_insert_with(|| json!({ "channels": {} }));
    if !mode_node.is_object() {
        *mode_node = json!({ "channels": {} });
    }
    let mode_obj = mode_node.as_object_mut().unwrap();
    if !mode_obj.contains_key("channels") {
        mode_obj.insert("channels".into(), json!({}));
    }

    for (channel, ch_node) in channels {
        report.channels += 1;
        let features = ch_node
            .get("features")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut addr_entries: Vec<Value> = Vec::new();
        let mut channel_failed = false;
        let mut relations: Map<String, Value> = Map::new();
        for k in ["parents", "children", "friends"] {
            relations.insert(k.into(), json!([]));
        }

        for feature in &features {
            let addr_tpl = feature.get("addr").and_then(|v| v.as_str()).unwrap_or("");
            if addr_tpl.is_empty() {
                continue;
            }
            let wildcard = feature
                .get("wildcard")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let real = ctx.resolve(addr_tpl);
            let path = Path::new(&real);
            let Some(bytes) = ctx.bytes(path) else {
                report.failed += 1;
                continue;
            };

            let mut patches: Vec<Value> = Vec::new();
            let mut failed = false;
            let rules_arr = feature
                .get("patch_rules")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();

            for rule in &rules_arr {
                let rtype = rule.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if rtype == "relation" {
                    if let Some(rel) = rules::relation_of(rule, &ctx.version) {
                        merge_relation(&mut relations, &rel);
                    }
                    continue;
                }
                match rules::resolve_rule(rule, &ctx.version, bytes.as_slice()) {
                    rules::RuleOutcome::Ok(items) => {
                        for item in items {
                            report.scanned += 1;
                            patches.push(item.to_json());
                        }
                    }
                    rules::RuleOutcome::Deprecated => report.deprecated += 1,
                    rules::RuleOutcome::Failed(reason) => {
                        // 任一规则失败 → 整个渠道不写缓存（避免"半套补丁"）
                        log::warn!(
                            "[缓存] {mode}/{channel} 规则失败（{}）：{reason}",
                            rule.get("type").and_then(|v| v.as_str()).unwrap_or("?")
                        );
                        failed = true;
                        report.failed += 1;
                        break;
                    }
                }
            }

            if failed {
                patches.clear();
                channel_failed = true;
                break;
            }

            if !patches.is_empty() {
                let mut entry = Map::new();
                entry.insert("addr".into(), Value::from(addr_tpl));
                if !wildcard.is_empty() {
                    entry.insert("wildcard".into(), Value::from(wildcard));
                }
                entry.insert("patches".into(), Value::Array(patches));
                addr_entries.push(Value::Object(entry));
            }
        }

        if channel_failed {
            addr_entries.clear();
        }

        // 写回渠道节点
        let channels_obj = mode_obj
            .get_mut("channels")
            .and_then(|v| v.as_object_mut())
            .expect("channels object");
        let ch = channels_obj
            .entry(channel.clone())
            .or_insert_with(|| json!({}));
        if !ch.is_object() {
            *ch = json!({});
        }
        let ch_obj = ch.as_object_mut().unwrap();

        // 关系单独写（与有没有适配无关）
        ch_obj.insert("relations".into(), Value::Object(relations));

        if !addr_entries.is_empty() {
            let prec = ch_obj
                .entry("precise_ver_adaptations")
                .or_insert_with(|| json!({}));
            if !prec.is_object() {
                *prec = json!({});
            }
            prec.as_object_mut()
                .unwrap()
                .insert(ctx.version.clone(), Value::Array(addr_entries));
        } else {
            // 这次扫描没有可用结果：清掉该版本可能残留的旧条目，
            // 否则界面会拿上一轮的偏移继续显示“已适配”。
            if let Some(prec) = ch_obj
                .get_mut("precise_ver_adaptations")
                .and_then(|v| v.as_object_mut())
            {
                prec.remove(&ctx.version);
            }
            report.cached += 1;
        }
    }

    report.elapsed_ms = started.elapsed().as_millis() as u64;
    report
}

fn merge_relation(acc: &mut Map<String, Value>, extra: &Map<String, Value>) {
    for key in ["parents", "children", "friends"] {
        let Some(list) = extra.get(key).and_then(|v| v.as_array()) else {
            continue;
        };
        let arr = acc
            .entry(key.to_string())
            .or_insert_with(|| json!([]))
            .as_array_mut();
        if let Some(arr) = arr {
            for v in list {
                if !arr.contains(v) {
                    arr.push(v.clone());
                }
            }
        }
    }
}

/// 只保留当前微信版本的适配条目。
///
/// 微信升级后旧版本的偏移已经没有意义，直接丢弃，避免界面误显示“已适配”。
pub fn prune_versions(root: &mut Value, keep: &str) {
    let Some(plat) = root.get_mut(weixin::SW_ID).and_then(|v| v.as_object_mut()) else {
        return;
    };
    for mode in ["anti-revoke", "coexist"] {
        let Some(node) = plat.get_mut(mode) else {
            continue;
        };
        let Some(channels) = node.get_mut("channels").and_then(|v| v.as_object_mut()) else {
            continue;
        };
        for (_channel, ch) in channels.iter_mut() {
            if let Some(prec) = ch
                .get_mut("precise_ver_adaptations")
                .and_then(|v| v.as_object_mut())
            {
                prec.retain(|version, _| version == keep);
            }
        }
    }
}

/// 读缓存里某渠道某版本的适配条目。
pub fn precise_entries(
    cache: &Value,
    mode: &str,
    channel: &str,
    version: &str,
) -> Vec<Value> {
    cache
        .get(weixin::SW_ID)
        .and_then(|v| v.get(mode))
        .and_then(|v| v.get("channels"))
        .and_then(|v| v.get(channel))
        .and_then(|v| v.get("precise_ver_adaptations"))
        .and_then(|v| v.get(version))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

pub fn relations(cache: &Value, mode: &str, channel: &str) -> Map<String, Value> {
    cache
        .get(weixin::SW_ID)
        .and_then(|v| v.get(mode))
        .and_then(|v| v.get("channels"))
        .and_then(|v| v.get(channel))
        .and_then(|v| v.get("relations"))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prune_keeps_only_current_version() {
        let mut cache = json!({
            "Weixin": {
                "anti-revoke": {
                    "channels": {
                        "silence": {
                            "precise_ver_adaptations": {
                                "4.0.6.40": [{"addr": "a"}],
                                "4.0.6.0": [{"addr": "b"}]
                            }
                        }
                    }
                },
                "coexist": {
                    "channels": {
                        "default": {
                            "precise_ver_adaptations": {
                                "4.0.6.40": [{"addr": "c"}],
                                "4.1.0": [{"addr": "d"}]
                            }
                        }
                    }
                }
            }
        });
        prune_versions(&mut cache, "4.0.6.40");
        assert_eq!(
            cache["Weixin"]["anti-revoke"]["channels"]["silence"]["precise_ver_adaptations"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        assert!(cache["Weixin"]["anti-revoke"]["channels"]["silence"]
            ["precise_ver_adaptations"]
            .get("4.0.6.40")
            .is_some());
        assert!(cache["Weixin"]["coexist"]["channels"]["default"]
            ["precise_ver_adaptations"]
            .get("4.1.0")
            .is_none());
    }
}
