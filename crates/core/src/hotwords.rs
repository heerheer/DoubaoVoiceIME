use regex::{Captures, Regex};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

pub const HOTWORDS_HEADER: &str = "# 热词替换：每行一条，格式：原文 -> 替换为\n\
# 以 # 开头的行会被忽略；替换为里可用 \\s 表示空格、\\t 表示制表符、\n\
# \\n 表示换行、\\0 表示删除（替换为空）；修改后下次识别自动生效\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotwordRule {
    pub src: String,
    pub dst: String,
}

pub fn decode_hotword_dst(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('0') => {}
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn ensure_hotwords_file(path: &Path) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    fs::write(path, HOTWORDS_HEADER)
}

pub fn parse_hotwords(content: &str) -> Vec<HotwordRule> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut map: HashMap<String, String> = HashMap::new();
    for line in content.lines() {
        let item = line.trim();
        if item.is_empty() || item.starts_with('#') {
            continue;
        }
        let normalized = item.replace('→', "->").replace("=>", "->");
        let Some((raw_src, raw_dst)) = normalized.split_once("->") else {
            continue;
        };
        let src = raw_src.trim();
        let dst = raw_dst.trim();
        if src.is_empty() || dst.is_empty() {
            continue;
        }
        map.insert(src.to_string(), decode_hotword_dst(dst));
    }
    let mut rules: Vec<HotwordRule> = map
        .into_iter()
        .map(|(src, dst)| HotwordRule { src, dst })
        .collect();
    rules.sort_by(|a, b| {
        b.src
            .chars()
            .count()
            .cmp(&a.src.chars().count())
            .then_with(|| a.src.cmp(&b.src))
    });
    rules
}

pub fn load_hotwords(path: &Path) -> Vec<HotwordRule> {
    match fs::read_to_string(path) {
        Ok(content) => parse_hotwords(&content),
        Err(_) => Vec::new(),
    }
}

pub fn apply_hotwords(text: &str, rules: &[HotwordRule]) -> String {
    if text.is_empty() || rules.is_empty() {
        return text.to_string();
    }
    let gap = r"[^\w]*";
    let mut branches = Vec::with_capacity(rules.len());
    for rule in rules {
        let escaped: Vec<String> = rule
            .src
            .chars()
            .map(|ch| regex::escape(&ch.to_string()))
            .collect();
        branches.push(format!("({})", escaped.join(gap)));
    }
    let Ok(re) = Regex::new(&branches.join("|")) else {
        return text.to_string();
    };
    re.replace_all(text, |caps: &Captures<'_>| {
        for (idx, rule) in rules.iter().enumerate() {
            if caps.get(idx + 1).is_some() {
                return rule.dst.clone();
            }
        }
        caps.get(0).map_or("", |m| m.as_str()).to_string()
    })
    .into_owned()
}

pub fn add_hotword(path: &Path, src: &str, dst: &str) -> io::Result<bool> {
    let src = src.trim();
    let dst = dst.trim();
    if src.is_empty()
        || dst.is_empty()
        || src.starts_with('#')
        || src.contains("->")
        || src.contains("=>")
        || src.contains('→')
    {
        return Ok(false);
    }
    ensure_hotwords_file(path)?;
    let existing = fs::read_to_string(path).unwrap_or_default();
    let prefix = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let mut file = OpenOptions::new().append(true).open(path)?;
    write!(file, "{prefix}{src} -> {dst}\n")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_escapes() {
        assert_eq!(decode_hotword_dst(r"a\sb\tc\nd\0\\e\x"), "a b\tc\nd\\e\\x");
    }

    #[test]
    fn parse_and_apply_with_punctuation_gap() {
        let rules = parse_hotwords(
            "\u{feff}# comment\n\
             多大新强 -> 多大新强!\n\
             那个 => \\0\n\
             豆包 → Doubao\n",
        );
        assert_eq!(rules.len(), 3);
        let out = apply_hotwords("那个多、大、新、强是用豆包做的", &rules);
        assert_eq!(out, "多大新强!是用Doubao做的");
    }

    #[test]
    fn longest_rule_wins() {
        let rules = parse_hotwords("AI -> A\nAI助手 -> Assistant\n");
        assert_eq!(apply_hotwords("你好AI助手", &rules), "你好Assistant");
    }
}
