use crate::queue_patterns as p;
use freefall_pycompat::{
    pattern::Flags,
    re::{PyRe, group},
    text,
};
use serde::Serialize;
use std::sync::OnceLock;

#[derive(Debug, PartialEq, Serialize)]
pub struct List {
    pub items: Vec<String>,
    pub keep_going: bool,
    pub checked: Vec<String>,
}
struct Patterns {
    item: PyRe,
    box_: PyRe,
    heading: PyRe,
    keep: PyRe,
    cjk_heading: PyRe,
    cjk_item: PyRe,
    cjk_dependency: PyRe,
    cjk_reference: PyRe,
}
fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let compile = |p: &str| {
            PyRe::new(
                p,
                Flags {
                    ignore_case: true,
                    ..Default::default()
                },
            )
        };
        Patterns {
            item: PyRe::plain(p::ITEM),
            box_: PyRe::plain(p::BOX),
            heading: compile(p::HEADING),
            keep: compile(p::KEEP_GOING),
            cjk_heading: PyRe::plain(p::CJK_HEADING),
            cjk_item: PyRe::plain(p::CJK_ITEM),
            cjk_dependency: compile(p::CJK_DEPENDENCY),
            cjk_reference: PyRe::plain(p::CJK_REFERENCE),
        }
    })
}

pub fn split(input: &str) -> Option<List> {
    let lines: Vec<&str> = input
        .split([
            '\n', '\r', '\u{000b}', '\u{000c}', '\u{001c}', '\u{001d}', '\u{001e}', '\u{0085}',
            '\u{2028}', '\u{2029}',
        ])
        .filter(|line| !text::strip(line).is_empty())
        .collect();
    let p = patterns();
    if lines
        .first()
        .is_some_and(|line| p.cjk_heading.is_full(text::strip(line)))
    {
        return cjk(&lines[1..], text::lstrip(lines[0]).starts_with("タスク"));
    }
    let mut list = List {
        items: Vec::new(),
        keep_going: false,
        checked: Vec::new(),
    };
    let mut owner = None::<bool>;
    let mut owner_indent = 0;
    for (i, line) in lines.iter().enumerate() {
        if let Some(item) = p.item.match_(line) {
            let indent = line.chars().count() - text::lstrip(line).chars().count();
            let content = group(&item, 1);
            let box_ = p.box_.match_(content);
            if let Some(checked) = owner {
                if indent > owner_indent && box_.is_none() {
                    let rows = if checked {
                        &mut list.checked
                    } else {
                        &mut list.items
                    };
                    let last = rows.last_mut()?;
                    last.push('\n');
                    last.push_str(text::rstrip(line));
                    continue;
                }
            }
            let (checked, content) = if let Some(box_) = box_ {
                (group(&box_, 1) != " ", group(&box_, 2).to_owned())
            } else {
                (false, content.to_owned())
            };
            if checked {
                list.checked.push(content);
            } else {
                list.items.push(content);
            }
            owner = Some(checked);
            owner_indent = indent;
        } else if p.keep.match_(line).is_some() {
            list.keep_going = true;
        } else if i == 0 && p.heading.match_(line).is_some() {
        } else {
            return None;
        }
    }
    (list.items.len() + list.checked.len() >= 2 && list.items.len() <= 20).then_some(list)
}

fn cjk(lines: &[&str], japanese: bool) -> Option<List> {
    if !(2..=20).contains(&lines.len()) {
        return None;
    }
    let p = patterns();
    let mut items = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let item = p.cjk_item.fullmatch(text::strip(line))?;
        let number = if group(&item, 1).is_empty() {
            group(&item, 2)
        } else {
            group(&item, 1)
        };
        let text = group(&item, 3);
        let value = text::int(number)
            .and_then(|n| usize::try_from(n).ok())
            .or_else(|| {
                p::HAN_NUMBERS
                    .iter()
                    .find(|(s, _)| *s == number)
                    .map(|(_, n)| *n)
            });
        if value != Some(index + 1)
            || text.chars().next().is_none_or(|c| !c.is_alphabetic())
            || text.ends_with([':', '：', ',', '，', '、'])
        {
            return None;
        }
        if text.starts_with('再')
            && !(japanese && text.chars().any(|c| matches!(c,'ぁ'..='ゖ'|'ァ'..='ヺ')))
        {
            return None;
        }
        if p.cjk_dependency.is_search(text) || p.cjk_reference.is_search(text) {
            return None;
        }
        if text.matches('"').count() % 2 != 0
            || text.matches('\u{60}').count() % 2 != 0
            || [
                ("“", "”"),
                ("‘", "’"),
                ("「", "」"),
                ("『", "』"),
                ("《", "》"),
                ("〈", "〉"),
                ("(", ")"),
                ("（", "）"),
            ]
            .iter()
            .any(|(a, b)| text.matches(a).count() != text.matches(b).count())
        {
            return None;
        }
        items.push(text.to_owned());
    }
    Some(List {
        items,
        checked: Vec::new(),
        keep_going: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_list_splitter_matches_original_reference() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/queue.json")).unwrap();
        for case in cases {
            let text = case["text"].as_str().unwrap();
            assert_eq!(
                serde_json::to_value(split(text)).unwrap(),
                case["result"],
                "{text:?}"
            );
        }
    }
}
