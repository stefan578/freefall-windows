use std::collections::BTreeSet;

use freefall_lines::{Command, Elements, Parsed};
use freefall_protocol::brain::{Routine, RoutineAction, RoutinePlan, RoutineStep};
use serde_json::Value;

pub fn key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn public(text: &str, limit: usize, secrets: &[String]) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= limit
        && !text.chars().any(char::is_control)
        && !secrets
            .iter()
            .any(|secret| secret.len() >= 8 && text.contains(secret))
}

fn search_field(role: &str, label: &str) -> bool {
    matches!(
        role,
        "field" | "combobox" | "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox"
    ) && label.to_ascii_lowercase().contains("search")
        && !crate::gate::risky(label)
}

pub fn word(request: &str, index: Option<u32>) -> Result<&str, String> {
    let index = index
        .filter(|i| *i > 0)
        .ok_or("routine word is one-based")?;
    let word = request
        .split_whitespace()
        .nth((index - 1) as usize)
        .ok_or("routine word is outside the request")?;
    if word.chars().count() > 40
        || !word.chars().all(char::is_alphabetic)
        || crate::gate::risky(word)
    {
        return Err("routine word must be a plain search term".into());
    }
    Ok(word)
}

pub fn validate(rows: &[Routine], secrets: &[String]) -> Result<(), String> {
    if rows.len() > 32 {
        return Err("at most 32 named routines are supported".into());
    }
    let mut names = BTreeSet::new();
    for row in rows {
        if !public(&row.name, 80, secrets) || !names.insert(key(&row.name)) {
            return Err("routine names must be unique printable text of 1-80 characters".into());
        }
        let plan = &row.plan;
        if !public(&plan.request, 512, secrets)
            || crate::local::sensitive(&plan.request)
            || !public(&plan.target, 256, secrets)
            || plan.steps.is_empty()
            || plan.steps.len() > 40
        {
            return Err("routine needs a bounded request, target and 1-40 steps".into());
        }
        for step in &plan.steps {
            if step.action == RoutineAction::Plan
                && step.role.is_none()
                && step.label.is_none()
                && step.word.is_none()
            {
                continue;
            }
            let role = step.role.as_deref().unwrap_or("");
            let label = step.label.as_deref().unwrap_or("");
            if ![
                "AXButton",
                "AXCheckBox",
                "AXRadioButton",
                "AXMenuItem",
                "AXMenuButton",
                "AXPopUpButton",
                "AXLink",
                "AXDisclosureTriangle",
                "AXTab",
                "AXTextField",
                "AXSecureTextField",
                "AXTextArea",
                "AXSearchField",
                "AXComboBox",
                "AXCell",
                "AXRow",
                "AXSlider",
                "AXIncrementor",
                "AXColorWell",
                "button",
                "field",
                "link",
                "tab",
                "menuitem",
                "cell",
                "row",
                "checkbox",
                "radio",
                "combobox",
                "slider",
            ]
            .contains(&role)
                || !public(label, 200, secrets)
            {
                return Err("routine step needs an actionable role and a public label".into());
            }
            if step.action == RoutineAction::Type {
                if !search_field(role, label) {
                    return Err("routine typing is restricted to a named search field".into());
                }
                word(&plan.request, step.word)?;
            } else if step.word.is_some() {
                return Err("only routine type steps carry a word".into());
            }
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct Recording {
    request: String,
    target: String,
    steps: Vec<RoutineStep>,
    eligible: bool,
}
impl Recording {
    pub fn new(request: String, target: String) -> Self {
        Self {
            request,
            target,
            steps: Vec::new(),
            eligible: true,
        }
    }
    pub fn acknowledge(&mut self, command: &Command, hit: Option<&Value>) {
        if !self.eligible
            || ![
                "type", "el_type", "el_press", "el_focus", "click", "double", "move", "drag",
                "scroll", "press", "hold", "release", "open",
            ]
            .contains(&command.verb.as_str())
        {
            return;
        }
        if self.steps.len() >= 40
            || command.verb == "type"
            || command.args.contains_key("dictation_id")
        {
            self.eligible = false;
            return;
        }
        let el = command.args.get("element").or(hit);
        let mut action = match command.verb.as_str() {
            "el_press" => RoutineAction::Press,
            "el_focus" => RoutineAction::Focus,
            "el_type" => RoutineAction::Type,
            _ => RoutineAction::Plan,
        };
        if command.verb == "click"
            && command
                .args
                .get("button")
                .and_then(Value::as_str)
                .is_none_or(|s| s == "left")
            && command
                .args
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                == 1
        {
            action = RoutineAction::Press;
        }
        let mut index = None;
        if command.verb == "el_type" {
            let Some(el) = el else {
                self.eligible = false;
                return;
            };
            let label = element_name(el);
            let role = el["role"].as_str().unwrap_or("");
            let typed = command
                .args
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("");
            index = self
                .request
                .split_whitespace()
                .position(|w| w == typed)
                .map(|n| n as u32 + 1);
            if !search_field(role, label) || word(&self.request, index).is_err() {
                self.eligible = false;
                return;
            }
        }
        if let Some(el) = el {
            let label = element_name(el);
            let role = el["role"].as_str().unwrap_or("");
            if !role.is_empty()
                && !label.is_empty()
                && el["enabled"].as_bool() != Some(false)
                && !el["dialog"].as_str().is_some_and(|s| !s.is_empty())
                && !crate::local::always_ask(label).is_some()
                && !crate::local::sensitive(label)
                && ![
                    "ok",
                    "yes",
                    "continue",
                    "allow",
                    "confirm",
                    "apply",
                    "replace",
                    "overwrite",
                ]
                .contains(&label.to_ascii_lowercase().as_str())
            {
                self.steps.push(RoutineStep {
                    action,
                    role: Some(role.to_owned()),
                    label: Some(label.to_owned()),
                    word: index,
                });
                return;
            }
        }
        self.steps.push(RoutineStep {
            action: RoutineAction::Plan,
            role: None,
            label: None,
            word: None,
        });
    }
    pub fn candidate(&self, secrets: &[String]) -> Option<RoutinePlan> {
        if !self.eligible || self.steps.is_empty() {
            return None;
        }
        let plan = RoutinePlan {
            request: self.request.clone(),
            target: self.target.clone(),
            steps: self.steps.clone(),
        };
        validate(
            &[Routine {
                name: "candidate".into(),
                plan: plan.clone(),
            }],
            secrets,
        )
        .ok()?;
        Some(plan)
    }
}
fn element_name(el: &Value) -> &str {
    ["title", "label", "placeholder", "help", "id"]
        .iter()
        .find_map(|k| el.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()))
        .unwrap_or("")
}

pub fn find<'a>(rows: &'a [Routine], text: &str, exact: bool) -> Option<&'a Routine> {
    let request = key(text);
    let name = request.strip_prefix("run ")?;
    rows.iter().find(|r| key(&r.name) == name).or_else(|| {
        if exact {
            None
        } else {
            rows.iter()
                .find(|r| key(&r.name) == name.trim_end_matches('.'))
        }
    })
}

pub fn same_app(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(s)
            .trim()
            .to_lowercase();
        s.strip_suffix(".exe").unwrap_or(&s).to_owned()
    };
    norm(a) == norm(b)
}

pub fn resolve(
    step: &RoutineStep,
    request: &str,
    elements: &Elements,
    width: u32,
    height: u32,
) -> Result<Option<Command>, String> {
    if step.action == RoutineAction::Plan {
        return Ok(None);
    }
    let (role, label) = (
        step.role.as_deref().unwrap_or(""),
        step.label.as_deref().unwrap_or(""),
    );
    let matching: Vec<_> = elements
        .items
        .iter()
        .filter(|(_, el)| {
            let name = ["title", "label", "placeholder", "help", "id"]
                .iter()
                .find_map(|k| el.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()))
                .unwrap_or("");
            el["role"].as_str() == Some(role) && name == label
        })
        .collect();
    if matching.len() != 1 {
        return Ok(None);
    }
    let (&n, el) = matching[0];
    if el.get("enabled").and_then(Value::as_bool) == Some(false)
        || el
            .get("dialog")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        || [
            "ok",
            "okay",
            "yes",
            "no",
            "cancel",
            "continue",
            "allow",
            "accept",
            "confirm",
            "apply",
            "replace",
            "overwrite",
            "retry",
            "ignore",
            "abort",
            "close",
            "done",
        ]
        .contains(&label.to_ascii_lowercase().as_str())
    {
        return Ok(None);
    }
    let line = match step.action {
        RoutineAction::Press => format!("press #{n}"),
        RoutineAction::Focus => format!("focus #{n}"),
        RoutineAction::Type => {
            if !search_field(role, label) {
                return Ok(None);
            }
            format!(
                "type #{n} {}",
                freefall_lines::commands::quote(word(request, step.word)?)
            )
        }
        RoutineAction::Plan => return Ok(None),
    };
    Ok(
        match freefall_lines::parse_line(
            &line,
            Some(i64::from(width)),
            Some(i64::from(height)),
            0,
            Some(elements),
            true,
        ) {
            Some(Parsed::Command(command)) => Some(command),
            _ => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn step() -> RoutineStep {
        RoutineStep {
            action: RoutineAction::Type,
            role: Some("field".into()),
            label: Some("Search".into()),
            word: Some(2),
        }
    }
    #[test]
    fn words_are_one_based_and_never_store_arbitrary_typed_text() {
        assert_eq!(word("find cats", Some(2)).unwrap(), "cats");
        assert!(word("find cats", Some(0)).is_err());
        assert!(word("find api_key", Some(2)).is_err());
    }
    #[test]
    fn ambiguous_and_disabled_targets_handoff() {
        let mut table = Elements {
            table: json!("t"),
            items: Default::default(),
        };
        table.items.insert(
            1,
            json!({"role":"field","title":"Search","x":0,"y":0,"w":100,"h":20}),
        );
        assert!(
            resolve(&step(), "find cats", &table, 1280, 800)
                .unwrap()
                .is_some()
        );
        table.items.insert(2, table.items[&1].clone());
        assert!(
            resolve(&step(), "find cats", &table, 1280, 800)
                .unwrap()
                .is_none()
        );
        table.items.remove(&2);
        table.items.get_mut(&1).unwrap()["enabled"] = json!(false);
        assert!(
            resolve(&step(), "find cats", &table, 1280, 800)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn target_binding_is_exact_and_names_require_run() {
        assert!(same_app("Notepad.exe", "notepad"));
        assert!(!same_app("Notepad", "AnotherNotepad"));
        assert!(find(&[], "run search", true).is_none());
    }
}
