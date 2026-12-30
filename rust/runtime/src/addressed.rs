//! Native port of the reference offline `addressed_to_agent` and utterance rules.
//!
//! Every constant and Unicode range comes from `addressed_data.rs`, generated
//! from the checked-in Python reference with Python 3.12.10 (Unicode 15.0).
//! The functions below mirror `decide/addressed.py`, the unread-word helper in
//! `decide/local.py`, and the transcript helpers in `audio/utterance.py`.

use crate::addressed_data as d;
use crate::local_patterns::CASEFOLD;
use fancy_regex::{Regex, RegexBuilder};
use freefall_pycompat::pattern::{Flags, translate};
use freefall_pycompat::text;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

pub const REQUEST: f64 = 0.85;
pub const WAKE: f64 = REQUEST;
pub const QUESTION: f64 = 0.65;
pub const UNSURE: f64 = 0.3;
pub const TO_A_PERSON: f64 = 0.2;
pub const NAMED_PERSON: f64 = 0.1;

fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    ranges
        .binary_search_by(|&(a, b)| {
            if cp < a {
                Ordering::Greater
            } else if cp > b {
                Ordering::Less
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}

fn is_alnum(c: char) -> bool {
    in_ranges(d::ALNUM_RANGES, c)
}

fn is_word(c: char) -> bool {
    in_ranges(d::WORD_RANGES, c)
}

fn is_digit(c: char) -> bool {
    in_ranges(d::PY_DIGIT_RANGES, c)
}

fn is_letter_or_number(c: char) -> bool {
    in_ranges(d::LETTER_NUMBER_RANGES, c)
}

fn has(set: &[&str], word: &str) -> bool {
    set.binary_search(&word).is_ok()
}

fn map_get<'a>(map: &'a [(&str, &[&str])], key: &str) -> &'a [&'a str] {
    match map.binary_search_by_key(&key, |&(k, _)| k) {
        Ok(i) => map[i].1,
        Err(_) => &[],
    }
}

fn starts(words: &[&str], phrase: &str) -> bool {
    let parts: Vec<&str> = phrase.split_whitespace().collect();
    starts_tokens(words, &parts)
}

fn starts_tokens(words: &[&str], phrase: &[&str]) -> bool {
    words.len() >= phrase.len() && words[..phrase.len()] == *phrase
}

fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match CASEFOLD.binary_search_by_key(&(c as u32), |&(code, _)| code) {
            Ok(i) => out.push_str(CASEFOLD[i].1),
            Err(_) => out.extend(c.to_lowercase()),
        }
    }
    out
}

fn has_pair(first: &str, second: &str) -> bool {
    d::COMPUTER_PHRASES.contains(&(first, second))
}

/// All `\w+` tokens of `s`, with Python's word-character definition.
fn word_tokens(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in s.chars() {
        if is_word(c) {
            current.push(c);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// The `set(re.findall(r"\w+", text.lower()))` a local choice question uses.
pub fn choice_words(s: &str) -> BTreeSet<String> {
    word_tokens(&text::lower(s)).into_iter().collect()
}

fn things_has(words: &[&str], set: &[&str]) -> bool {
    words
        .iter()
        .enumerate()
        .any(|(i, w)| !(*w == "order" && i > 0 && words[i - 1] == "in") && has(set, w))
}

fn strong(words: &[&str]) -> bool {
    if things_has(words, d::COMPUTER_WORDS) {
        return true;
    }
    words.windows(2).any(|pair| has_pair(pair[0], pair[1]))
}

fn after(words: &[&str], i: usize, starts_set: &[&str]) -> bool {
    if i > 0 && has(starts_set, words[i - 1]) {
        return true;
    }
    i > 1 && has(starts_set, words[i - 2]) && has(d::MODIFIERS, words[i - 1])
}

fn names_a_thing(words: &[&str]) -> bool {
    if strong(words) {
        return true;
    }
    words
        .iter()
        .enumerate()
        .any(|(i, w)| has(d::EVERYDAY_WORDS, w) && after(words, i, d::POINTERS))
}

fn pointed(words: &[&str]) -> bool {
    words.iter().enumerate().any(|(i, w)| {
        (has(d::COMPUTER_WORDS, w) || has(d::EVERYDAY_WORDS, w)) && after(words, i, d::POINTERS)
    })
}

fn mine(words: &[&str], strong_only: bool) -> bool {
    let my = &["my"][..];
    words.iter().enumerate().any(|(i, w)| {
        (has(d::COMPUTER_WORDS, w) || (!strong_only && has(d::EVERYDAY_WORDS, w)))
            && after(words, i, my)
    })
}

fn account(rest: &[&str]) -> bool {
    let words = if matches!(rest.first(), Some(&"me") | Some(&"back")) {
        &rest[1..]
    } else {
        rest
    };
    let Some(&first) = words.first() else {
        return false;
    };
    if !matches!(first, "in" | "out" | "into" | "on" | "off") {
        return false;
    }
    let after = &words[1..];
    let mut end = after.len();
    while end > 0 && matches!(after[end - 1], "please" | "now" | "again" | "here") {
        end -= 1;
    }
    if end == 0 {
        return true;
    }
    if first == "into" {
        return strong(&after[..end]);
    }
    matches!(after[0], "to" | "of" | "from" | "into") && strong(&after[1..end])
}

fn roll_back(rest: &[&str]) -> bool {
    if rest.first() != Some(&"back") {
        return false;
    }
    let target = &rest[1..];
    names_a_thing(target)
        || target[..target.len().min(4)]
            .iter()
            .any(|w| has(d::ROLLED_BACK, w))
}

fn about_the_computer(body: &[&str], wh: &str) -> bool {
    if matches!(wh, "who" | "who's") {
        return pointed(body);
    }
    if matches!(wh, "what" | "which") && body.first().is_some_and(|w| has(d::COMPUTER_WORDS, w)) {
        return true;
    }
    if body
        .iter()
        .enumerate()
        .any(|(i, w)| i > 0 && has(d::COMPUTER_WORDS, w) && has(d::DETERMINERS, body[i - 1]))
    {
        return true;
    }
    body.iter()
        .enumerate()
        .any(|(i, w)| has(d::EVERYDAY_WORDS, w) && after(body, i, d::POINTERS))
}

fn imperative(words: &[&str]) -> f64 {
    let verb = words.first().copied().unwrap_or("");
    if !has(d::COMPUTER_VERBS, verb) && !has(d::SHARED_VERBS, verb) {
        return UNSURE;
    }
    let rest: Vec<&str> = words[1..].iter().copied().filter(|w| *w != ",").collect();
    if rest.first().is_some_and(|w| has(d::NOT_A_COMMAND, w)) {
        return UNSURE;
    }
    let head = &rest[..rest.len().min(3)];
    for i in 1..head.len() {
        if has(d::IS_WORDS, head[i]) && !head[..i].iter().any(|w| has(d::CLAUSE, w)) {
            return UNSURE;
        }
    }
    if map_get(d::PERSON_USES, verb)
        .iter()
        .any(|p| starts(&rest, p))
    {
        return TO_A_PERSON;
    }
    if verb == "put" && rest[..rest.len().min(4)].contains(&"away") {
        return TO_A_PERSON;
    }
    if verb == "leave"
        && rest.len() >= 2
        && rest[rest.len() - 2] == "to"
        && matches!(rest[rest.len() - 1], "me" | "us" | "him" | "her" | "them")
    {
        return TO_A_PERSON;
    }
    if has(d::REACHES, verb) && rest.first() == Some(&"me") {
        return TO_A_PERSON;
    }
    let joined = rest.join(" ").replace("thank you", " ");
    if text::split(&joined)
        .iter()
        .any(|w| has(d::SECOND_PERSON, w))
    {
        return TO_A_PERSON;
    }
    if matches!(verb, "sign" | "log") {
        return if account(&rest) { REQUEST } else { UNSURE };
    }
    if verb == "roll" {
        return if roll_back(&rest) { REQUEST } else { UNSURE };
    }
    let uses = map_get(d::COMPUTER_USES, verb)
        .iter()
        .any(|p| starts(&rest, p));
    if has(d::ONLY_WITH_USES, verb) && !uses {
        let back = rest.first() == Some(&"back") && names_a_thing(&rest);
        return if has(d::WITH_MINE, verb) && (pointed(&rest) || back) {
            REQUEST
        } else {
            UNSURE
        };
    }
    if has(d::COMPUTER_VERBS, verb) || uses {
        return REQUEST;
    }
    if matches!(verb, "mark" | "flag")
        && rest.windows(2).any(|w| w[0] == "as" && has(d::MARKS, w[1]))
    {
        return REQUEST;
    }
    if names_a_thing(&rest) {
        return REQUEST;
    }
    if has(d::NEEDS_A_THING, verb) {
        return UNSURE;
    }
    let ends = rest.len() == 1
        || (rest.len() > 1 && has(d::AFTER_PRONOUN, rest[1]))
        || (rest.len() >= 3 && rest[1] == "out" && rest[2] == "loud");
    if rest.first().is_some_and(|w| has(d::OBJECT_ONLY, w)) && ends {
        return REQUEST;
    }
    UNSURE
}

fn sentence(words: &[&str]) -> f64 {
    let n = words.len();
    for i in 0..n.min(4) {
        if has(d::WAKE_WORDS, words[i]) {
            let after = if i + 1 < n { words[i + 1] } else { "," };
            if (after == "," || (!has(d::NOT_A_COMMAND, after) && after != "or" && after != "and"))
                && words[..i]
                    .iter()
                    .all(|x| has(d::FILLERS, x) || *x == "," || has(d::GREETINGS, x))
            {
                return WAKE;
            }
        }
    }
    if n > 2 && words[n - 2] == "," && has(d::WAKE_WORDS, words[n - 1]) {
        return WAKE;
    }
    let mut i = 0;
    while i < n
        && (has(d::FILLERS, words[i])
            || words[i] == ","
            || (i + 1 < n && words[i] == "like" && words[i + 1] == ","))
    {
        i += 1;
    }
    let words = &words[i..];
    if words.is_empty() {
        return UNSURE;
    }
    let n = words.len();
    if n > 1 && words[1] == "," {
        return NAMED_PERSON;
    }
    if n > 2 && words[n - 2] == "," && !has(d::NOT_A_NAME, words[n - 1]) {
        return NAMED_PERSON;
    }
    for cue in d::POLITE {
        if starts_tokens(words, cue) {
            let mut rest = &words[cue.len()..];
            while rest
                .first()
                .is_some_and(|w| matches!(*w, "please" | "just" | ","))
            {
                rest = &rest[1..];
            }
            return imperative(rest);
        }
    }
    for cue in d::WISH {
        if starts_tokens(words, cue) {
            let rest = &words[cue.len()..];
            return if mine(rest, false) {
                imperative(rest)
            } else {
                UNSURE
            };
        }
    }
    for cue in d::WISH_A_THING {
        if starts_tokens(words, cue) {
            let rest = &words[cue.len()..];
            if rest
                .first()
                .is_some_and(|w| matches!(*w, "a" | "an" | "the"))
            {
                let tail = &rest[1..rest.len().min(3)];
                if things_has(tail, d::COMPUTER_WORDS)
                    && !rest.iter().any(|w| has(d::SECOND_PERSON, w))
                {
                    return REQUEST;
                }
            }
            return UNSURE;
        }
    }
    if has(d::WH, words[0]) {
        let body = &words[1..];
        if about_the_computer(body, words[0]) && !body.iter().any(|w| has(d::CHAT, w)) {
            return QUESTION;
        }
        if mine(body, true) && !body.iter().any(|w| has(d::CHAT, w) && !has(d::PAST, w)) {
            return QUESTION;
        }
        return UNSURE;
    }
    imperative(words)
}

fn join_hyphens(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let boundary = i == 0 || !is_word(chars[i - 1]);
        if is_alnum(c) && boundary {
            let mut j = i;
            while j < chars.len() && is_alnum(chars[j]) {
                j += 1;
            }
            if j < chars.len() && chars[j] == '-' {
                let mut k = j + 1;
                while k < chars.len() && is_alnum(chars[k]) {
                    k += 1;
                }
                if k > j + 1 && (k == chars.len() || !is_word(chars[k])) {
                    let first: String = chars[i..j].iter().collect();
                    let second: String = chars[j + 1..k].iter().collect();
                    let joined = text::lower(&format!("{first}{second}"));
                    if has(d::COMPUTER_WORDS, &joined) || has(d::COMPUTER_VERBS, &joined) {
                        out.push_str(&joined);
                    } else {
                        out.extend(&chars[i..k]);
                    }
                    i = k;
                    continue;
                }
            }
            out.extend(&chars[i..j]);
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn words_of(sentence_text: &str) -> Vec<String> {
    let chars: Vec<char> = text::lower(sentence_text).chars().collect();
    let mut words = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ',' {
            words.push(",".to_owned());
            i += 1;
            continue;
        }
        if is_alnum(chars[i]) {
            let start = i;
            i += 1;
            while i < chars.len() && is_alnum(chars[i]) {
                i += 1;
            }
            if i + 1 < chars.len() && chars[i] == '\'' && is_alnum(chars[i + 1]) {
                i += 1;
                while i < chars.len() && is_alnum(chars[i]) {
                    i += 1;
                }
            }
            words.push(chars[start..i].iter().collect());
            continue;
        }
        i += 1;
    }
    words
}

/// P(an English transcript is a request to the computer), from its form.
pub fn addressed(input: &str) -> f64 {
    let text = input.replace(['\u{2019}', '\u{2018}'], "'");
    let text = join_hyphens(&text);
    let mut best: Option<f64> = None;
    for part in text.split(['.', '?', '!', ';']).filter(|s| !s.is_empty()) {
        let owned = words_of(part);
        if owned.is_empty() {
            continue;
        }
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let p = sentence(&refs);
        best = Some(best.map_or(p, |b| b.max(p)));
    }
    best.unwrap_or(UNSURE)
}

/// `addressed_to_agent` offline: English form plus the other-language verb fallback.
pub fn addressed_probability(input: &str) -> f64 {
    let p = addressed(input);
    if p >= REQUEST {
        return p;
    }
    if text::split(input).len() <= 6 && is_stop(input) {
        return REQUEST;
    }
    if p == UNSURE && crate::local_decisions::imperative(input) {
        REQUEST
    } else {
        p
    }
}

/// How many different words have a Latin letter outside the risk lists' languages.
pub fn unread_words(input: &str) -> usize {
    if input.is_ascii() {
        return 0;
    }
    let shown: String = input.nfkc().collect();
    let mut unread = BTreeSet::new();
    for token in word_tokens(&shown) {
        if token.chars().any(|c| in_ranges(d::UNREAD_RANGES, c)) {
            unread.insert(casefold(&token));
        }
    }
    unread.len()
}

// ---------------------------------------------------------------- utterances

#[derive(Clone, Copy)]
enum TagKind {
    Full,
    Ascii,
}

fn tag_end(chars: &[char], i: usize, kind: TagKind) -> Option<usize> {
    let pairs: &[(char, char)] = match (chars[i], kind) {
        ('[', _) => &[('[', ']')],
        ('(', _) => &[('(', ')')],
        ('*', _) => {
            return chars[i + 1..]
                .iter()
                .position(|&c| c == '*')
                .map(|p| i + 1 + p + 1);
        }
        ('♪' | '♫', _) => {
            let mut k = i;
            while k < chars.len() && matches!(chars[k], '♪' | '♫') {
                k += 1;
            }
            return Some(k);
        }
        ('（', TagKind::Full) => &[('（', '）')],
        ('［', TagKind::Full) => &[('［', '］')],
        ('【', TagKind::Full) => &[('【', '】')],
        _ => return None,
    };
    let (open, close) = pairs[0];
    debug_assert_eq!(chars[i], open);
    chars[i + 1..]
        .iter()
        .position(|&c| c == close)
        .map(|p| i + 1 + p + 1)
}

fn replace_tags(input: &str, kind: TagKind, mut repl: impl FnMut(&str) -> String) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = tag_end(&chars, i, kind) {
            let matched: String = chars[i..end].iter().collect();
            out.push_str(&repl(&matched));
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn drop_tag(matched: &str) -> String {
    let mut words = Vec::new();
    let mut current = String::new();
    for c in matched.chars() {
        if is_alnum(c) {
            current.push(c);
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    if words.is_empty() {
        return " ".to_owned();
    }
    if matched.chars().any(is_digit) {
        return matched.to_owned();
    }
    if words.iter().any(|w| has(d::TAG_WORDS, &text::lower(w))) {
        " ".to_owned()
    } else {
        matched.to_owned()
    }
}

/// Spoken words only; empty when the transcript holds nothing but noise tags.
pub fn clean_transcript(input: &str) -> String {
    let removed = replace_tags(input, TagKind::Full, |_| " ".to_owned());
    if !removed.chars().any(is_letter_or_number) {
        return String::new();
    }
    let replaced = replace_tags(input, TagKind::Full, drop_tag);
    text::squash(&replaced)
}

fn ascii_clean(input: &str) -> String {
    let removed = replace_tags(input, TagKind::Ascii, |_| " ".to_owned());
    if !removed.chars().any(is_letter_or_number) {
        return String::new();
    }
    text::squash(&removed)
}

fn is_punctuation(cat: GeneralCategory) -> bool {
    matches!(
        cat,
        GeneralCategory::ConnectorPunctuation
            | GeneralCategory::DashPunctuation
            | GeneralCategory::ClosePunctuation
            | GeneralCategory::FinalPunctuation
            | GeneralCategory::InitialPunctuation
            | GeneralCategory::OtherPunctuation
            | GeneralCategory::OpenPunctuation
    )
}

fn norm(input: &str) -> String {
    let replaced = input.replace('\u{2019}', "'");
    let lowered = text::lower(&replaced);
    let decomposed: String = lowered.nfd().collect();
    let mut mapped = String::with_capacity(decomposed.len());
    for c in decomposed.chars() {
        let cat = get_general_category(c);
        if cat == GeneralCategory::NonspacingMark {
            continue;
        }
        if is_punctuation(cat) && c != '\'' && c != '-' {
            mapped.push(' ');
        } else {
            mapped.push(c);
        }
    }
    let joined = text::squash(&mapped);
    joined
        .trim_matches(|c| c == ' ' || c == '\'' || c == '-')
        .to_owned()
}

struct StopPatterns {
    lead: Regex,
    trail: Regex,
}

fn stop_patterns() -> &'static StopPatterns {
    static PATTERNS: OnceLock<StopPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let compile = |pattern: &str| {
            RegexBuilder::new(&translate(
                pattern,
                Flags {
                    ignore_case: false,
                    dotall: false,
                    ..Default::default()
                },
            ))
            .backtrack_limit(200_000)
            .build()
            .expect("reference stop pattern compiles")
        };
        let polite = d::STOP_POLITE;
        StopPatterns {
            lead: compile(&format!("^(?:(?:{polite})\\s+)+")),
            trail: compile(&format!("(?:\\s+(?:{polite}))+$")),
        }
    })
}

fn is_stop_words(cleaned: &str) -> bool {
    let mut s = norm(cleaned);
    let patterns = stop_patterns();
    s = patterns.lead.replace(&s, "").into_owned();
    s = patterns.trail.replace(&s, "").into_owned();
    let s = text::strip(&s).to_owned();
    if has(d::STOP_WORDS, &s) {
        return true;
    }
    let parts = text::split(&s);
    (parts.len() == 2 || parts.len() == 3)
        && parts.iter().all(|p| *p == parts[0])
        && has(d::STOP_WORDS, parts[0])
}

/// True when the whole utterance is a stop word ("stop", "arrête", "توقف").
pub fn is_stop(input: &str) -> bool {
    let cleaned = clean_transcript(input);
    let full_tags_removed = replace_tags(&cleaned, TagKind::Full, |_| " ".to_owned());
    is_stop_words(&full_tags_removed) || is_stop_words(&ascii_clean(input))
}
