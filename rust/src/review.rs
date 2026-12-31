//! Route spoken language independently of the exact redraw score. Low visual
//! fit by itself must not silently remove a readable paragraph from a page.
use crate::model::{Document, Line};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Reason {
    Artwork,
    Fragment,
    Uncertain,
    Unrecognized,
    Garbled,
    Data,
}
impl Reason {
    pub fn title(self) -> &'static str {
        match self {
            Self::Artwork => "疑似图标",
            Self::Fragment => "短标签或残片",
            Self::Uncertain => "识别结果存疑",
            Self::Unrecognized => "缺少可靠字形",
            Self::Garbled => "文字不连贯",
            Self::Data => "编号或数据",
        }
    }
}
const TABLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vocabulary.bin"));
const OFFSETS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vocabulary.idx"));

pub fn prepare() {
    debug_assert!(OFFSETS.len() >= 8 && !TABLE.is_empty());
}

fn in_lexicon(term: &str) -> bool {
    let wanted = term.as_bytes();
    if wanted.len() > 24 || wanted.is_empty() {
        return false;
    }
    let offset =
        |i: usize| u32::from_le_bytes(OFFSETS[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
    // Upper bound on the first word of each block. Prefix lengths are
    // bytes and may cross a UTF-8 code unit, so compare only whole words.
    let (mut lo, mut hi) = (0, OFFSETS.len() / 4 - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let start = offset(mid);
        let key = &TABLE[start + 2..start + 2 + TABLE[start + 1] as usize];
        if key <= wanted {
            lo = mid + 1
        } else {
            hi = mid
        }
    }
    if lo == 0 {
        return false;
    }
    let mut data = &TABLE[offset(lo - 1)..offset(lo)];
    let mut word = [0u8; 24];
    while !data.is_empty() {
        let (start, n) = (data[0] as usize, data[1] as usize);
        word[start..start + n].copy_from_slice(&data[2..2 + n]);
        match word[..start + n].cmp(wanted) {
            std::cmp::Ordering::Equal => return true,
            std::cmp::Ordering::Greater => return false,
            _ => data = &data[2 + n..],
        }
    }
    false
}

#[test]
fn compressed_vocabulary_keeps_every_entry_and_exact_word_boundary() {
    for list in [
        include_str!("../assets/words-zh.txt"),
        include_str!("../assets/words-en.txt"),
        include_str!("../assets/words-ui.txt"),
    ] {
        for word in list.lines() {
            assert!(in_lexicon(word), "{word}")
        }
    }
    for word in [
        "",
        "a!",
        "微信!",
        "文字@",
        "🤫",
        "thisstringhasmorethantwentyfourletters",
    ] {
        assert!(!in_lexicon(word), "{word}");
    }
}
fn han(c: char) -> bool {
    matches!(c,'\u{3400}'..='\u{9fff}'|'\u{20000}'..='\u{2fa1f}')
}
fn known_han(s: &[char]) -> usize {
    // Maximum non-overlapping word coverage, not a bag of independently
    // matched characters. Leave single names, particles and OOV terms possible.
    let mut dp = vec![0; s.len() + 1];
    for i in 0..s.len() {
        dp[i + 1] = dp[i + 1].max(dp[i]);
        let mut term = String::with_capacity(24);
        for (k, &ch) in s[i..].iter().take(6).enumerate() {
            term.push(ch);
            if k > 0 && in_lexicon(&term) {
                dp[i + k + 1] = dp[i + k + 1].max(dp[i] + k + 1)
            }
        }
    }
    dp[s.len()]
}
#[derive(Clone, Copy, Default, Debug)]
pub struct Evidence {
    pub reason: Option<Reason>,
    pub coverage: f64,
    pub approximate: bool,
}
fn code(s: &str) -> bool {
    // Whole-token identifiers take precedence over dictionary names. A
    // product name inside a sentence must never veto the surrounding text.
    let Some((prefix, suffix)) = s.trim().rsplit_once(['-', '–', '_', '－']) else {
        return false;
    };
    let suffix = suffix.trim();
    let prefix = prefix.trim();
    (2..=18).contains(&suffix.len())
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && (1..=12).contains(&prefix.len())
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && prefix.bytes().any(|b| b.is_ascii_alphabetic())
}
fn plausibility(s: &str) -> (f64, Option<Reason>) {
    let chars = s.trim().chars().collect::<Vec<_>>();
    let n = chars.len();
    if n == 0 {
        return (0., Some(Reason::Unrecognized));
    }
    let alnum = chars.iter().filter(|c| c.is_alphanumeric()).count();
    let letters = chars.iter().filter(|c| c.is_alphabetic()).count();
    if alnum == 0
        || chars
            .iter()
            .any(|&c| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{fffd}' | '\u{25a1}'))
    {
        return (0., Some(Reason::Artwork));
    }
    if letters == 0 || letters * 4 < alnum || code(s) {
        return (0., Some(Reason::Data));
    }
    if letters < 2 {
        return (0., Some(Reason::Fragment));
    }
    let nonspace = chars.iter().filter(|c| !c.is_whitespace()).count();
    if alnum * 2 < nonspace
        || chars
            .windows(5)
            .any(|p| p[0].is_alphabetic() && p.iter().all(|c| *c == p[0]))
    {
        return (0., Some(Reason::Garbled));
    }
    let (mut known, mut i, mut singles, mut terms) = (0usize, 0usize, 0usize, 0);
    while i < n {
        let start = i;
        if han(chars[i]) {
            while i < n && han(chars[i]) {
                i += 1
            }
            let v = known_han(&chars[start..i]);
            if v > 0 {
                terms += 1
            }
            known += v;
        } else if chars[i].is_ascii_alphabetic() {
            while i < n && chars[i].is_ascii_alphabetic() {
                i += 1
            }
            let word: String = chars[start..i]
                .iter()
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if i - start == 1 {
                singles += 1;
            }
            if in_lexicon(&word) || matches!(word.as_str(), "i" | "a") {
                known += i - start;
                terms += 1
            }
        } else {
            i += 1
        }
    }
    let ratio = (known as f64 / letters as f64).min(1.);
    let invalid = terms == 0
        || (letters >= 6 && ratio < 0.32)
        || (letters < 6 && ratio < 0.40)
        || singles > terms + 2;
    (ratio, if invalid { Some(Reason::Garbled) } else { None })
}
pub fn assess(l: &Line) -> Evidence {
    let (coverage, language) = plausibility(l.text());
    let f = &l.fit;
    let weak = l.reading.scores.iter().filter(|&&q| q < 0.48).count();
    let text = l.text().trim();
    let count = text.chars().filter(|c| c.is_alphanumeric()).count();
    let uncertain_ink = !f.exact.is_finite() || f.exact < 0.70 || f.similarity < 0.95;
    // A narrow bad match is plausible for a bookmark, never for an
    // otherwise confident sentence. Short commands need lexical support.
    let symbol_like = count <= 1 && l.ink.w < 2 * l.ink.h && uncertain_ink;
    let reliable = l.reading.score >= 0.91 && weak * 6 <= l.reading.scores.len().max(1);
    let fluent =
        language.is_none() && (coverage >= 0.40 || count >= 8 || reliable && coverage >= 0.32);
    // Short proper names can have no vocabulary hits at all. Accept only
    // when both the recognizer and the fitted physical glyphs confirm them.
    let verified_name = (2..=4).contains(&count)
        && text.chars().all(han)
        && text.chars().any(|c| !text.starts_with(c))
        && reliable
        && l.reading.score >= 0.97
        && weak == 0
        && f.exact >= 0.985
        && f.similarity >= 0.995;
    let reason = if f.positions.is_empty() || text.is_empty() {
        Some(Reason::Unrecognized)
    } else if language == Some(Reason::Artwork) || symbol_like {
        Some(Reason::Artwork)
    } else if l.reading.score < 0.69 || weak * 3 > l.reading.scores.len().max(1) {
        Some(Reason::Uncertain)
    } else if verified_name
        || fluent && (reliable || l.reading.score >= 0.79 && coverage >= 0.56 || f.exact >= 0.98)
    {
        None
    } else if reliable
        && count >= 5
        && coverage > 0.0
        && language == Some(Reason::Garbled)
        && f.similarity >= 0.9
    {
        // Mixed names or product IDs often break one otherwise valid word.
        if coverage >= 0.25 { None } else { language }
    } else if language.is_some() {
        language
    } else {
        Some(Reason::Uncertain)
    };
    Evidence {
        reason,
        coverage,
        approximate: uncertain_ink,
    }
}

/// Apply to newly detected rows, never to explicit user edits. Rechecking a
/// scene cannot silently re-enable an unsafe row just because it moved.
pub fn inspect(doc: &mut Document) {
    for l in &mut doc.lines {
        l.review = assess(l);
        if l.manual {
            continue;
        }
        l.tune.enabled = l.review.reason.is_none();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn line(s: &str) -> Line {
        let mut l = Line::default();
        l.reading.text = s.into();
        l.reading.score = 0.999;
        l.fit.positions = vec![1.; s.chars().count()];
        l.fit.exact = 0.999;
        l.fit.similarity = 0.999;
        l
    }
    #[test]
    fn rejects_noise_and_keeps_meaningful_mixed_text() {
        for s in [
            "团队邮箱 Outlook 活动提醒",
            "林澈",
            "已读",
            "全部标为已读",
            "请复核工单 API-1205 的处理结果",
            "3 个新任务",
            "导出",
            "明天去会议室讨论这个问题。",
            "The project is ready for review",
            "本周的工作计划已经更新，请查收最新文件。",
        ] {
            assert_eq!(assess(&line(s)).reason, None, "{s}");
        }
        for s in [
            "✓",
            "☆",
            "◉$",
            "口",
            "F 8 * | 著",
            "A12-3456",
            "PDF-0384",
            "API-1205",
            "ID-00023",
            "2026/12/27",
            "譬锟鞲棍琏饕",
            "zxqptfrwx",
            "□□□□",
            "0000.12",
            "项目目目目目",
        ] {
            assert!(assess(&line(s)).reason.is_some(), "{s}");
        }
        let mut article = line("工作计划已经更新");
        article.fit.exact = 0.35;
        assert_eq!(assess(&article).reason, None);
        assert!(assess(&article).approximate);
        let mut doc = Document {
            lines: vec![article.clone(), line("✓"), line("已完成"), line("☆")],
            ..Default::default()
        };
        inspect(&mut doc);
        assert_eq!(
            doc.lines.iter().map(|l| l.tune.enabled).collect::<Vec<_>>(),
            [true, false, true, false]
        );
        article.fit.exact = 0.997;
        article.reading.score = 0.52;
        assert_eq!(assess(&article).reason, Some(Reason::Uncertain));
    }
}
