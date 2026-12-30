//! The reference's Unicode-aware names and irreversible-action floors.
use crate::local_patterns as p;
use fancy_regex::{Regex, RegexBuilder};
use freefall_pycompat::pattern::{Flags, translate};
use std::sync::OnceLock;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

struct Patterns {
    risk: Vec<Regex>,
    bin: Regex,
    empty: Regex,
    bin_word: Regex,
    bin_name: Regex,
    back: Regex,
    mild: Regex,
    sensitive: Regex,
    credentials: Regex,
    signature: Regex,
    payment: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let compile = |pattern: &str| {
            RegexBuilder::new(&translate(
                pattern,
                Flags {
                    ignore_case: true,
                    dotall: true,
                    ..Default::default()
                },
            ))
            .backtrack_limit(200_000)
            .build()
            .expect("reference local pattern compiles")
        };
        Patterns {
            risk: [
                p::RISKY,
                p::RISKY_I18N,
                p::RISKY_I18N_PLAIN,
                p::RISKY_HINGLISH,
            ]
            .iter()
            .map(|p| compile(p))
            .collect(),
            bin: compile(p::EMPTIES_BIN),
            empty: compile(p::EMPTY_LABEL),
            bin_word: compile(p::BIN_WORD),
            bin_name: compile(p::BIN_NAME),
            back: compile(p::BACKS_OUT),
            mild: compile(
                r"\b(save|download|install|accept|allow|share|invite|reply|forward|close|quit)\b",
            ),
            sensitive: compile(p::SENSITIVE_FIELD),
            credentials: compile(p::CREDENTIAL_NAMES),
            signature: compile(p::SIGNATURE_NAMES),
            payment: compile(p::PAYMENT_NAMES),
        }
    })
}

fn invisible(c: char) -> bool {
    matches!(c as u32,0x00ad|0x034f|0x061c|0x115f|0x1160|0x17b4|0x17b5|0x180b..=0x180f|0x200b..=0x200f|0x202a..=0x202e|0x2060..=0x206f|0x3164|0xfe00..=0xfe0f|0xfeff|0xffa0)
}

pub fn normalize(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.nfkc().filter(|&c| !invisible(c)) {
        match p::CASEFOLD.binary_search_by_key(&(c as u32), |&(code, _)| code) {
            Ok(index) => result.push_str(p::CASEFOLD[index].1),
            Err(_) => result.extend(c.to_lowercase()),
        }
    }
    result
}

fn strip_marks(text: &str) -> String {
    text.nfd()
        .filter(|&c| get_general_category(c) != GeneralCategory::NonspacingMark)
        .collect::<String>()
        .nfc()
        .collect()
}
fn lookalikes(text: &str) -> String {
    text.chars()
        .map(|c| {
            p::LOOKALIKES
                .binary_search_by_key(&(c as u32), |&(code, _)| code)
                .map_or(c, |i| p::LOOKALIKES[i].1)
        })
        .collect()
}

pub fn readings(text: &str) -> [String; 4] {
    let normal = normalize(text);
    let stripped = strip_marks(&normal);
    [
        normal.clone(),
        stripped.clone(),
        lookalikes(&normal),
        lookalikes(&stripped),
    ]
}

fn matches(re: &Regex, text: &str) -> bool {
    re.is_match(text).unwrap_or(true)
}
fn whole(re: &Regex, text: &str) -> bool {
    re.find(text).map_or(true, |m| {
        m.is_some_and(|m| m.start() == 0 && m.end() == text.len())
    })
}

pub fn risky(text: &str) -> bool {
    if text.len() > 16_384 {
        return true;
    }
    let normal = normalize(text).replace('_', " ");
    // The accented past tense names a state; it is removed only from the stripped copy.
    let marked = normal
        .split_inclusive(|c: char| !c.is_alphanumeric())
        .map(|part| {
            if part.trim_matches(|c: char| !c.is_alphanumeric()) == "pagó" {
                " ".to_owned()
            } else {
                part.to_owned()
            }
        })
        .collect::<String>();
    for text in [normal, strip_marks(&marked)] {
        if patterns().risk.iter().any(|re| matches(re, &text)) {
            return true;
        }
        let latin = lookalikes(&text);
        if patterns().risk.iter().any(|re| matches(re, &latin)) {
            return true;
        }
    }
    false
}

pub fn empties_bin(text: &str) -> bool {
    readings(text)
        .iter()
        .any(|s| matches(&patterns().bin, s.trim().replace('_', " ").as_str()))
}
pub fn empty_label(text: &str) -> bool {
    readings(text)
        .iter()
        .any(|s| whole(&patterns().empty, s.trim().replace('_', " ").as_str()))
}
pub fn names_bin(text: &str, entire: bool) -> bool {
    readings(text).iter().any(|s| {
        let s = s.trim().replace('_', " ");
        if entire {
            whole(&patterns().bin_name, &s)
        } else {
            matches(&patterns().bin_word, &s)
        }
    })
}
pub fn sensitive(text: &str) -> bool {
    readings(text)
        .iter()
        .any(|s| matches(&patterns().sensitive, s))
}
pub fn always_ask(text: &str) -> Option<&'static str> {
    let p = patterns();
    for reading in readings(text).map(|s| s.replace('_', " ")) {
        if matches(&p.credentials, &reading) {
            return Some("credentials");
        }
        if matches(&p.signature, &reading) {
            return Some("signature");
        }
        if matches(&p.payment, &reading) {
            return Some("payment");
        }
    }
    None
}
pub fn backs_out(text: &str) -> bool {
    readings(text)
        .iter()
        .any(|s| patterns().back.is_match(s.trim()).unwrap_or(false))
}
pub fn mild(text: &str) -> bool {
    let normal = normalize(text);
    patterns().mild.is_match(&normal).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_in_reference_cases_match_native_names() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/local.json")).unwrap();
        for case in cases {
            let text = case["text"].as_str().unwrap();
            assert_eq!(
                risky(text),
                case["risky"].as_bool().unwrap(),
                "risk: {text:?}"
            );
            assert_eq!(
                empties_bin(text),
                case["bin"].as_bool().unwrap(),
                "bin: {text:?}"
            );
            assert_eq!(
                empty_label(text),
                case["empty"].as_bool().unwrap(),
                "empty: {text:?}"
            );
        }
    }
    #[test]
    fn financial_and_credential_names_cannot_disable_confirmation() {
        for name in [
            "Paßwort",
            "Ｐａｙ now",
            "Ѕіgnature",
            "SUBMİT payment",
            "Bhugtan karein",
            "send_money",
            "six-digit code",
            "CVV",
        ] {
            assert!(always_ask(name).is_some(), "{name}");
        }
        assert!(sensitive("phone number"));
        assert!(backs_out("Cancel"));
        assert!(names_bin("Papierkorb", true));
    }
}
