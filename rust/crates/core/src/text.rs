use crate::config::{ParagraphMode, PunctuationMode};
use regex::Regex;
use std::sync::OnceLock;

const REPLACE_PUNCT: &str = "，。！？；：、…—～";

fn sent_chunk_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r".+?(?:[。！？!?；;]+[”’」』）】》〉]*|$)").unwrap())
}

fn trail_punct_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[，。！？；：、,.!?;:…—～]+([”’」』）】》〉]*)$").unwrap())
}

fn trail_period_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[。．.]+([”’」』）】》〉]*)$").unwrap())
}

fn multi_space_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[ \t]+").unwrap())
}

fn space_before_close_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r" ([”’」』）】》〉])").unwrap())
}

fn space_after_open_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([“‘「『（【《〈]) ").unwrap())
}

fn multi_newline_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\n{3,}").unwrap())
}

pub fn normalize_paragraphs(text: &str, mode: ParagraphMode) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if mode == ParagraphMode::None {
        return normalized;
    }
    let mut parts = Vec::new();
    for line in normalized.split('\n') {
        let trimmed = line.trim();
        for m in sent_chunk_re().find_iter(trimmed) {
            let piece = m.as_str().trim();
            if !piece.is_empty() {
                parts.push(piece);
            }
        }
    }
    if parts.is_empty() {
        return String::new();
    }
    let sep = if mode == ParagraphMode::Blank {
        "\n\n"
    } else {
        "\n"
    };
    parts.join(sep)
}

pub fn format_text(
    text: &str,
    punctuation: PunctuationMode,
    paragraph: ParagraphMode,
    short_no_punct: usize,
) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let mut out = normalize_paragraphs(text, paragraph);
    if short_no_punct > 0 {
        out = out
            .split('\n')
            .map(|line| {
                let stripped = line.trim_end();
                if !stripped.is_empty() && stripped.chars().count() <= short_no_punct {
                    trail_punct_re().replace(stripped, "$1").into_owned()
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    out = match punctuation {
        PunctuationMode::KeepAll => out,
        PunctuationMode::RemovePeriod => out
            .split('\n')
            .map(|line| trail_period_re().replace(line.trim_end(), "$1").into_owned())
            .collect::<Vec<_>>()
            .join("\n"),
        PunctuationMode::RemoveTrailing => out
            .split('\n')
            .map(|line| trail_punct_re().replace(line.trim_end(), "$1").into_owned())
            .collect::<Vec<_>>()
            .join("\n"),
        PunctuationMode::SpaceReplace => {
            let replaced: String = out
                .chars()
                .map(|ch| if REPLACE_PUNCT.contains(ch) { ' ' } else { ch })
                .collect();
            let s = multi_space_re().replace_all(&replaced, " ");
            let s = space_before_close_re().replace_all(&s, "$1");
            let s = space_after_open_re().replace_all(&s, "$1");
            let lines = s
                .split('\n')
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n");
            multi_newline_re().replace_all(&lines, "\n\n").into_owned()
        }
    };
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_and_short_no_punct() {
        let s = format_text(
            "好的。收到！谢谢。",
            PunctuationMode::KeepAll,
            ParagraphMode::Blank,
            6,
        );
        assert_eq!(s, "好的\n\n收到\n\n谢谢");
    }

    #[test]
    fn remove_period_keeps_question_mark() {
        assert_eq!(
            format_text("你好吗？", PunctuationMode::RemovePeriod, ParagraphMode::None, 0),
            "你好吗？"
        );
        assert_eq!(
            format_text("你好。”", PunctuationMode::RemovePeriod, ParagraphMode::None, 0),
            "你好”"
        );
    }

    #[test]
    fn space_replace_cleans_quotes() {
        assert_eq!(
            format_text("他说：“你好，世界！”", PunctuationMode::SpaceReplace, ParagraphMode::None, 0),
            "他说 “你好 世界”"
        );
    }
}
