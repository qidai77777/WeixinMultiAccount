//! 特征码扫描核心。
//!
//! 特征码扫描核心：
//! - `??` = 任意字节，`!!` = 待填序号占位，`...` = 截断（只允许在 modified 开头）；
//! - `original` 决定"扫什么"，`modified` 决定"改成什么"；
//! - 某位 original 是 `??`、modified 是具体字节时，该位参与匹配（用于识别"已打补丁"状态）。

pub const WILDCARD: &str = "??";
pub const FILL: &str = "!!";
pub const TRUNCATE: &str = "...";

#[derive(Debug, Clone)]
pub struct ScanHit {
    pub offset: usize,
    pub original: String,
    pub modified: String,
}

/// 纯分词：按空白切分，原样保留 token（`??` / `!!` / `!05` / `...`）。
pub fn tokenize_plain(s: &str) -> Vec<String> {
    s.split_whitespace().map(|x| x.to_string()).collect()
}

/// 通配分词：去空白转大写；开头的 `...` 保留为占位，结尾的 `...` 丢弃；其余按 2 字符切。
pub fn tokenize_wildcard(s: &str) -> Option<Vec<String>> {
    let mut t: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    let mut out = Vec::new();
    if let Some(rest) = t.strip_prefix(TRUNCATE) {
        out.push(TRUNCATE.to_string());
        t = rest.to_string();
    } else if let Some(rest) = t.strip_suffix(TRUNCATE) {
        t = rest.to_string();
    }
    if t.len() % 2 != 0 {
        return None;
    }
    let bytes = t.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let pair = &t[i..i + 2];
        let ok = pair.chars().all(|c| c.is_ascii_hexdigit() || c == '?' || c == '!');
        if !ok {
            return None;
        }
        if pair == WILDCARD || pair == FILL {
            out.push(pair.to_string());
        } else if pair.contains('?') || pair.contains('!') {
            return None; // 半通配
        } else {
            out.push(pair.to_string());
        }
        i += 2;
    }
    Some(out)
}

/// 把 modified 对齐到 original 的长度（处理 `...` 与 left/right cut）。
fn align(
    original: &str,
    modified: &str,
    left_cut: usize,
    right_cut: usize,
) -> Option<(Vec<String>, Vec<String>)> {
    let orig = tokenize_wildcard(original)?;
    if orig.is_empty() || orig.len() <= left_cut + right_cut || orig.iter().any(|t| t == TRUNCATE) {
        return None;
    }
    let mut m = tokenize_wildcard(modified)?;
    if m.is_empty() {
        return None;
    }
    let truncated = orig.len() - left_cut - right_cut;

    if m[0] == TRUNCATE {
        if m.len() - 1 > truncated {
            return None;
        }
        let mut padded = vec![WILDCARD.to_string(); truncated - (m.len() - 1)];
        padded.extend(m[1..].iter().cloned());
        m = padded;
    } else if m.iter().any(|t| t == TRUNCATE) {
        return None;
    } else {
        if m.len() > truncated {
            return None;
        }
        while m.len() < truncated {
            m.push(WILDCARD.to_string());
        }
    }
    for _ in 0..left_cut {
        m.insert(0, WILDCARD.to_string());
    }
    for _ in 0..right_cut {
        m.push(WILDCARD.to_string());
    }
    if m.len() != orig.len() {
        return None;
    }
    Some((orig, m))
}

fn expect_of(orig: &[String], modified: &[String]) -> Vec<i32> {
    let mut expect = vec![-1i32; orig.len()];
    for i in 0..orig.len() {
        if orig[i] != WILDCARD {
            expect[i] = i32::from_str_radix(&orig[i], 16).unwrap_or(-1);
        } else if modified[i] != WILDCARD && modified[i] != FILL {
            expect[i] = i32::from_str_radix(&modified[i], 16).unwrap_or(-1);
        }
    }
    expect
}

/// 找一段连续确定字节做锚点，先排除绝大多数位置。
fn anchor(expect: &[i32]) -> (usize, usize) {
    let mut best = (0usize, 1usize);
    let mut i = 0;
    while i < expect.len() {
        if expect[i] >= 0 {
            let mut j = i;
            while j < expect.len() && expect[j] >= 0 && j - i < 4 {
                j += 1;
            }
            let len = j - i;
            if len > best.1 {
                best = (i, len);
                if len >= 3 {
                    break;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    best
}

pub fn find_matches(data: &[u8], expect: &[i32], first_only: bool) -> Vec<usize> {
    let mut out = Vec::new();
    let plen = expect.len();
    if plen == 0 || plen > data.len() {
        return out;
    }
    if expect.iter().all(|&e| e < 0) {
        out.push(0);
        return out;
    }
    let (aidx, alen) = anchor(expect);
    let last = data.len() - plen;
    for i in 0..=last {
        let mut pre = true;
        for k in 0..alen {
            if data[i + aidx + k] as i32 != expect[aidx + k] {
                pre = false;
                break;
            }
        }
        if !pre {
            continue;
        }
        let mut ok = true;
        for j in 0..plen {
            let e = expect[j];
            if e >= 0 && data[i + j] as i32 != e {
                ok = false;
                break;
            }
        }
        if ok {
            out.push(i);
            if first_only {
                return out;
            }
        }
    }
    out
}

/// 扫描一个 `simple` / `custom` 规则。
/// 返回 None = 规则格式错误；Some(vec) = 命中列表（可能为空）。
pub fn scan(
    data: &[u8],
    original: &str,
    modified: &str,
    left_cut: usize,
    right_cut: usize,
) -> Option<Vec<ScanHit>> {
    let (orig, m) = align(original, modified, left_cut, right_cut)?;
    let expect = expect_of(&orig, &m);
    let mut out = Vec::new();

    for start in find_matches(data, &expect, false) {
        let mut orig_bytes = Vec::with_capacity(orig.len());
        let mut mod_bytes = Vec::with_capacity(orig.len());
        for i in 0..orig.len() {
            let b = data[start + i];
            orig_bytes.push(b);
            if m[i] == WILDCARD {
                mod_bytes.push(b);
            } else if m[i] == FILL {
                mod_bytes.push(b'!');
            } else {
                mod_bytes.push(u8::from_str_radix(&m[i], 16).unwrap_or(0));
            }
        }
        let mut mod_hex = crate::util::bytes_hex(&mod_bytes);
        // 把待填序号的位置标回 "!!"（截断前按原串位置算）
        if m.iter().any(|t| t == FILL) {
            let mut parts: Vec<String> = mod_hex.split(' ').map(str::to_string).collect();
            for (i, t) in m.iter().enumerate() {
                if t == FILL {
                    parts[i] = FILL.to_string();
                }
            }
            mod_hex = parts.join(" ");
        }
        let mut orig_hex = crate::util::bytes_hex(&orig_bytes);
        let mut offset = start;

        if left_cut > 0 || right_cut > 0 {
            let o: Vec<&str> = orig_hex.split(' ').collect();
            let mm: Vec<&str> = mod_hex.split(' ').collect();
            let keep = o.len().saturating_sub(left_cut + right_cut);
            if keep == 0 {
                continue;
            }
            orig_hex = o[left_cut..left_cut + keep].join(" ");
            mod_hex = mm[left_cut..left_cut + keep].join(" ");
            offset += left_cut;
        }
        out.push(ScanHit {
            offset,
            original: orig_hex,
            modified: mod_hex,
        });
    }
    Some(out)
}

/// 扫描"带 ! 锚点"的目标特征码，返回标记位置（用于 jmp_offset 规则）。
pub fn search_marked(data: &[u8], features: &[String]) -> Vec<Option<usize>> {
    let mut out = Vec::new();
    for feature in features {
        let mut tokens = tokenize_plain(feature);
        let mut bang = 0usize;
        for (i, t) in tokens.iter_mut().enumerate() {
            if let Some(stripped) = t.strip_prefix('!') {
                bang = i;
                *t = stripped.to_string();
                break;
            }
        }
        for t in tokens.iter_mut() {
            if let Some(stripped) = t.strip_prefix('!') {
                *t = stripped.to_string();
            }
        }
        let expect: Vec<i32> = tokens
            .iter()
            .map(|t| {
                if t == WILDCARD || t == TRUNCATE {
                    -1
                } else {
                    i32::from_str_radix(t, 16).unwrap_or(-1)
                }
            })
            .collect();
        let found = find_matches(data, &expect, true);
        out.push(found.first().map(|&start| start + bang));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_finds_and_builds_modified() {
        // 48 B8 67 6C 6F 62 61 6C 5F 63  →  ... !!（末字节待填）
        let data = [0x48, 0xB8, 0x67, 0x6C, 0x6F, 0x62, 0x61, 0x6C, 0x5F, 0x63];
        let hits = scan(
            &data,
            "48 B8 67 6C 6F 62 61 6C 5F 63",
            "... !!",
            0,
            0,
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].offset, 0);
        assert_eq!(hits[0].original, "48 b8 67 6c 6f 62 61 6c 5f 63");
        assert_eq!(hits[0].modified, "48 b8 67 6c 6f 62 61 6c 5f !!");
    }

    #[test]
    fn truncate_prefix_pads_wildcards() {
        let data = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE];
        let hits = scan(&data, "AA BB CC DD EE", "... CC DD EE", 0, 0).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].modified, "aa bb cc dd ee");
    }

    #[test]
    fn marked_offset() {
        let data = [0x00, 0xE8, 0x11, 0x22, 0x33, 0x44, 0x48, 0x8B];
        let r = search_marked(&data, &["E8 ?? ?? ?? ?? !48 8B".into()]);
        assert_eq!(r[0], Some(1 + 5));
    }
}
