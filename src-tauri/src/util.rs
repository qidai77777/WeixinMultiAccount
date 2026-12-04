//! 通用小工具：通配匹配（对齐 Python `fnmatch` 语义）、版本比较、十六进制。

/// `?` 单字符、`*` 任意串、`[seq]` 字符集，大小写不敏感。
pub fn glob_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    glob_rec(&t, &p)
}

fn glob_rec(text: &[char], pat: &[char]) -> bool {
    // 迭代 + 回溯，避免递归爆栈
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;

    while ti < text.len() {
        if pi < pat.len() {
            match pat[pi] {
                '?' => {
                    ti += 1;
                    pi += 1;
                    continue;
                }
                '*' => {
                    star = Some(pi);
                    mark = ti;
                    pi += 1;
                    continue;
                }
                '[' => {
                    if let Some((ok, next)) = match_class(text[ti], pat, pi) {
                        if ok {
                            ti += 1;
                            pi = next;
                            continue;
                        }
                    }
                }
                c if c == text[ti] => {
                    ti += 1;
                    pi += 1;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

/// 匹配 `[abc]` / `[a-z]` / `[!abc]`；返回 (是否命中, 字符集之后的模式下标)
fn match_class(c: char, pat: &[char], start: usize) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negate = i < pat.len() && (pat[i] == '!' || pat[i] == '^');
    if negate {
        i += 1;
    }
    let mut hit = false;
    let mut first = true;
    while i < pat.len() {
        if pat[i] == ']' && !first {
            return Some((hit != negate, i + 1));
        }
        first = false;
        if i + 2 < pat.len() && pat[i + 1] == '-' && pat[i + 2] != ']' {
            let (lo, hi) = (pat[i], pat[i + 2]);
            if c >= lo && c <= hi {
                hit = true;
            }
            i += 3;
        } else {
            if pat[i] == c {
                hit = true;
            }
            i += 1;
        }
    }
    None
}

/// 版本号数值比较（缺失段按 0）
pub fn cmp_version(a: &str, b: &str) -> std::cmp::Ordering {
    let pa: Vec<u64> = a.split('.').map(|x| x.trim().parse().unwrap_or(0)).collect();
    let pb: Vec<u64> = b.split('.').map(|x| x.trim().parse().unwrap_or(0)).collect();
    let n = pa.len().max(pb.len());
    for i in 0..n {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

pub fn hex_bytes(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .filter(|t| t.len() == 2)
        .filter_map(|t| u8::from_str_radix(t, 16).ok())
        .collect()
}

pub fn bytes_hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{:02x}", x))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn to_wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_basics() {
        assert!(glob_match("mmui::LoginWindow", "mmui::Login*"));
        assert!(glob_match("Weixin.exe", "Weixi?.exe"));
        assert!(glob_match("Weixi3.exe", "Weixi?.exe"));
        // `?` 也匹配 n —— 所以共存扫描必须显式排除原生 exe（见 account::scan_ids）
        assert!(glob_match("Weixin.exe", "Weixi?.exe"));
        assert!(!glob_match("Weixin.exe", "Weixi1.exe"));
        assert!(glob_match("ABC", "abc"));
        assert!(glob_match("Q3", "Q[0-9]"));
        assert!(!glob_match("QX", "Q[0-9]"));
    }

    #[test]
    fn version_cmp() {
        assert_eq!(cmp_version("4.1.0.15", "4.1.0"), std::cmp::Ordering::Greater);
        assert_eq!(cmp_version("4.0.6", "4.1.0"), std::cmp::Ordering::Less);
    }
}
