//! 补丁规则解析：`simple` / `custom` / `jmp_offset` / `relation`。

use serde_json::{Map, Value};

use crate::patch::hex::{self, FILL};
use crate::patch::pe::PeImage;

#[derive(Debug, Clone, Default)]
pub struct PatchItem {
    pub offset: usize,
    pub original: String,
    pub modified: String,
    pub customizable: bool,
    /// 规则里的额外字段（如 `descript` / `encoding` / `tip` / `note` / `parents`）
    pub extra: Map<String, Value>,
}

impl PatchItem {
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("offset".into(), Value::from(self.offset));
        obj.insert("original".into(), Value::from(self.original.clone()));
        obj.insert("modified".into(), Value::from(self.modified.clone()));
        if self.customizable {
            obj.insert("customizable".into(), Value::Bool(true));
        }
        for (k, v) in &self.extra {
            obj.insert(k.clone(), v.clone());
        }
        Value::Object(obj)
    }
}

/// 单条规则的解析结果。
///
/// 三道闸门：全部规则弃用 → 删该版本缓存；**任一规则失败 → 不写**（保留旧缓存）；
/// 全部成功 → 写入。所以"失败"和"弃用"必须分开。
#[derive(Debug, Clone)]
pub enum RuleOutcome {
    Ok(Vec<PatchItem>),
    /// 当前版本明确没有这条规则（`ver_adaptations` 里是 null，或没有兼容键）
    Deprecated,
    /// 有适配但没匹配上（版本不符 / 特征码格式错误 / jmp_offset 换算失败）
    Failed(String),
}

/// 从 `ver_adaptations` 里挑一个与当前版本匹配的键：
/// 完整版本精确匹配 > 同 `主.次.修订` 分支的三段规则。
///
/// 四段键（如 `4.1.6.40`）只对这一个构建有效；微信升级到 `4.1.6.41`
/// 时不能拿 `4.1.6.40` 的特征码硬套，否则很容易写错偏移，应等待软件更新。
pub fn compatible_version(target: &str, versions: &Map<String, Value>) -> Option<String> {
    if versions.contains_key(target) {
        return Some(target.to_string());
    }
    if versions.is_empty() {
        return None;
    }
    let parts: Vec<&str> = target.split('.').collect();
    if parts.len() >= 3 {
        let branch = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
        if versions.contains_key(&branch) {
            return Some(branch);
        }
    }
    None
}

/// 解析一条规则；返回 `None` 表示该规则在当前版本已弃用或格式不可用。
pub fn resolve_rule(rule: &Value, version: &str, data: &[u8]) -> RuleOutcome {
    let Some(obj) = rule.as_object() else {
        return RuleOutcome::Failed("规则不是对象".into());
    };
    let Some(versions) = obj.get("ver_adaptations").and_then(|v| v.as_object()) else {
        return RuleOutcome::Failed("规则缺少 ver_adaptations".into());
    };
    let Some(key) = compatible_version(version, versions) else {
        return RuleOutcome::Deprecated;
    };
    let Some(version_dict) = versions.get(&key) else {
        return RuleOutcome::Deprecated;
    };
    if version_dict.is_null() {
        return RuleOutcome::Deprecated;
    }
    let rule_type = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");

    let mut items = match rule_type {
        "simple" | "custom" => {
            let Some(original) = version_dict.get("original").and_then(|v| v.as_str()) else {
                return RuleOutcome::Failed("规则缺少 original".into());
            };
            let Some(modified) = version_dict.get("modified").and_then(|v| v.as_str()) else {
                return RuleOutcome::Failed("规则缺少 modified".into());
            };
            let left = version_dict.get("left_cut").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let right = version_dict
                .get("right_cut")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let Some(hits) = hex::scan(data, original, modified, left, right) else {
                return RuleOutcome::Failed("特征码格式错误".into());
            };
            if hits.is_empty() {
                return RuleOutcome::Failed("未匹配到特征码".into());
            }
            let mut out = Vec::new();
            for h in hits {
                out.push(PatchItem {
                    offset: h.offset,
                    original: h.original,
                    modified: h.modified,
                    customizable: rule_type == "custom",
                    extra: Map::new(),
                });
            }
            out
        }
        "jmp_offset" => match resolve_jmp_offset(version_dict, data) {
            Some(v) if !v.is_empty() => v,
            _ => return RuleOutcome::Failed("jmp_offset 规则未命中".into()),
        },
        "relation" => Vec::new(), // 关系由 build 流程单独收集
        other => return RuleOutcome::Failed(format!("未知规则类型 {other}")),
    };

    // 把规则级额外字段并进每条结果（排除 type / ver_adaptations）
    for item in items.iter_mut() {
        for (k, v) in obj {
            if k == "type" || k == "ver_adaptations" {
                continue;
            }
            item.extra.insert(k.clone(), v.clone());
        }
    }
    RuleOutcome::Ok(items)
}

fn resolve_jmp_offset(version_dict: &Value, data: &[u8]) -> Option<Vec<PatchItem>> {
    let targets: Vec<String> = version_dict
        .get("targets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let marked = hex::search_marked(data, &targets);
    if marked.len() != targets.len() {
        return None;
    }

    let original = version_dict.get("original")?.as_str()?;
    let modified = version_dict.get("modified")?.as_str()?;
    let left = version_dict.get("left_cut").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let right = version_dict
        .get("right_cut")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;

    let hits = hex::scan(data, original, modified, left, right)?;
    if hits.is_empty() {
        return None;
    }
    let pe = PeImage::parse(data);
    let mut target_idx = 0usize;
    let mut out = Vec::new();

    for hit in hits {
        let mut tokens: Vec<String> = hit.modified.split_whitespace().map(str::to_string).collect();
        let mut i = 0usize;
        let mut failed = false;
        while i < tokens.len() {
            if tokens[i] != FILL {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < tokens.len() && tokens[j] == FILL {
                j += 1;
            }
            if j - i != 4 {
                failed = true;
                break;
            }
            let target = match marked.get(target_idx).copied().flatten() {
                Some(t) => t,
                None => {
                    failed = true;
                    break;
                }
            };
            target_idx += 1;
            let pe = match pe.as_ref() {
                Some(p) => p,
                None => {
                    failed = true;
                    break;
                }
            };
            let off = match pe.jump_offset(target, hit.offset, i + 4) {
                Some(v) => v,
                None => {
                    failed = true;
                    break;
                }
            };
            let bytes = off.to_le_bytes();
            for k in 0..4 {
                tokens[i + k] = format!("{:02x}", bytes[k]);
            }
            i = j;
        }
        if failed {
            return None;
        }
        out.push(PatchItem {
            offset: hit.offset,
            original: hit.original,
            modified: tokens.join(" "),
            customizable: false,
            extra: Map::new(),
        });
    }
    Some(out)
}

/// 从规则里取渠道关系（`relation` 类型的版本字典）。
pub fn relation_of(rule: &Value, version: &str) -> Option<Map<String, Value>> {
    let obj = rule.as_object()?;
    if obj.get("type").and_then(|v| v.as_str()) != Some("relation") {
        return None;
    }
    let versions = obj.get("ver_adaptations")?.as_object()?;
    let key = compatible_version(version, versions)?;
    versions.get(&key)?.as_object().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn adaptations(keys: &[&str]) -> Map<String, Value> {
        keys.iter()
            .map(|k| ((*k).to_string(), json!({})))
            .collect()
    }

    #[test]
    fn exact_4part_version_wins() {
        let versions = adaptations(&["4.0.6.40", "4.0.6.0", "4.0.3"]);
        assert_eq!(
            compatible_version("4.0.6.40", &versions),
            Some("4.0.6.40".into())
        );
        let versions = adaptations(&["4.1.6.40", "4.1.5", "4.1.0"]);
        assert_eq!(
            compatible_version("4.1.6.40", &versions),
            Some("4.1.6.40".into())
        );
    }

    #[test]
    fn three_part_rule_covers_the_whole_branch() {
        let versions = adaptations(&["4.1.5", "4.1.0"]);
        assert_eq!(
            compatible_version("4.1.5.20", &versions),
            Some("4.1.5".into())
        );
    }

    #[test]
    fn newer_build_without_rule_waits_for_update() {
        let versions = adaptations(&["4.1.6.40", "4.1.5", "4.1.0"]);
        assert_eq!(compatible_version("4.1.6.41", &versions), None);
        let versions = adaptations(&["4.0.6.40", "4.0.6.0", "4.0.3"]);
        assert_eq!(compatible_version("4.0.6.41", &versions), None);
    }
}
