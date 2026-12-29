use freefall_gate::{Action, Command as RuleCommand, Platform, Rules};
use freefall_lines::Command;
use freefall_protocol::Mode;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Check {
    pub action: Action,
    pub reason: String,
    pub risk: f64,
    pub needs_remote: bool,
    pub force: bool,
}

pub struct Gate {
    rules: Rules,
    pub held: Vec<String>,
    typed: String,
}

fn command(c: &Command) -> RuleCommand {
    RuleCommand {
        verb: c.verb.clone(),
        text: c
            .args
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned),
        keys: c.args.get("keys").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        }),
        key: c.args.get("key").and_then(Value::as_str).map(str::to_owned),
        modifier: c.args.get("modifier").and_then(Value::as_bool),
    }
}

fn check(action: Action, reason: impl Into<String>, risk: f64, needs_remote: bool) -> Check {
    Check {
        action,
        reason: reason.into(),
        risk,
        needs_remote,
        force: false,
    }
}

pub fn risky(text: &str) -> bool {
    crate::local::risky(text)
}

fn secure(el: &Value) -> bool {
    el.get("secure").and_then(Value::as_bool) == Some(true)
        || ["role", "subrole"]
            .iter()
            .filter_map(|k| el.get(k).and_then(Value::as_str))
            .any(|s| {
                let s = s.to_ascii_lowercase();
                s.contains("password") || s.contains("secure")
            })
}

fn names(el: &Value) -> String {
    [
        "title",
        "label",
        "placeholder",
        "help",
        "id",
        "ancestor",
        "dialog",
    ]
    .iter()
    .filter_map(|k| el.get(k).and_then(Value::as_str))
    .collect::<Vec<_>>()
    .join(" ")
}

fn field(el: &Value) -> bool {
    matches!(
        el.get("role").and_then(Value::as_str).unwrap_or(""),
        "field"
            | "combobox"
            | "document"
            | "AXTextField"
            | "AXTextArea"
            | "AXSearchField"
            | "AXComboBox"
    )
}

fn safe_navigation(el: &Value) -> bool {
    let text = ["title", "label", "placeholder"]
        .iter()
        .find_map(|k| {
            el.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("");
    let text = text.trim().to_ascii_lowercase();
    text.is_ascii()
        && [
            "search",
            "find",
            "back",
            "forward",
            "next page",
            "previous page",
            "home",
            "settings",
            "preferences",
            "view",
            "help",
            "cancel",
            "no",
            "not now",
            "later",
            "dismiss",
            "scroll",
            "expand",
            "collapse",
        ]
        .iter()
        .any(|s| text == *s)
}

pub fn target<'a>(
    c: &'a Command,
    elements: &'a [Value],
    focus: Option<&'a Value>,
) -> Option<&'a Value> {
    if let Some(el) = c.args.get("element") {
        return Some(el);
    }
    if matches!(c.verb.as_str(), "type" | "press" | "hold" | "release") {
        return focus;
    }
    let x = c.args.get("x").and_then(Value::as_f64)?;
    let y = c.args.get("y").and_then(Value::as_f64)?;
    elements
        .iter()
        .filter(|el| {
            let n = |k| el.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN);
            let (ex, ey, w, h) = (n("x"), n("y"), n("w"), n("h"));
            x >= ex && x < ex + w && y >= ey && y < ey + h && w > 0.0 && h > 0.0
        })
        .min_by(|a, b| {
            let area = |v: &Value| {
                v["w"].as_f64().unwrap_or(f64::MAX) * v["h"].as_f64().unwrap_or(f64::MAX)
            };
            area(a).total_cmp(&area(b))
        })
}

impl Gate {
    pub fn new(platform: Platform) -> Self {
        Self {
            rules: Rules::new(platform),
            held: Vec::new(),
            typed: String::new(),
        }
    }

    pub fn evaluate(
        &self,
        c: &Command,
        mode: Mode,
        elements: &[Value],
        focus: Option<&Value>,
        secrets: &[String],
    ) -> Check {
        let rc = command(c);
        if let Some(v) = self.rules.rule_check(&rc, &self.held) {
            return check(v.action, v.reason, 1.0, false);
        }
        if matches!(c.verb.as_str(), "type" | "el_type") {
            let text = c.args.get("text").and_then(Value::as_str).unwrap_or("");
            let accumulated = format!("{}{text}", self.typed);
            if accumulated.len() > 16_384 {
                return check(
                    Action::Deny,
                    "typed line exceeds the bounded gate buffer",
                    1.0,
                    false,
                );
            }
            if let Some(v) = self.rules.text_rules(&accumulated) {
                return check(v.action, v.reason, 1.0, false);
            }
            if secrets.iter().any(|s| s.len() >= 8 && text.contains(s)) {
                let mut result = check(
                    Action::Confirm,
                    "credentials: writes a configured API key",
                    1.0,
                    false,
                );
                result.force = true;
                return result;
            }
            if mode == Mode::Drive && text.chars().count() > 1_000 {
                return check(
                    Action::Deny,
                    "Windows Drive types at most 1000 characters per line",
                    1.0,
                    false,
                );
            }
        }
        let keys = self.rules.keys_down(&rc, &self.held);
        if keys.iter().any(|k| k == "return") && !self.typed.is_empty() {
            if let Some(v) = self.rules.text_rules(&self.typed) {
                return check(v.action, v.reason, 1.0, false);
            }
        }
        let el = target(c, elements, focus);
        if keys.iter().any(|k| k == "delete" || k == "forwarddelete") && !el.is_some_and(field) {
            return check(
                Action::Confirm,
                "deletes: Delete may remove the current selection",
                1.0,
                false,
            );
        }
        if !self.rules.needs_risk_check(&rc, &self.held) {
            return check(
                Action::Allow,
                "navigation or display-only command",
                0.0,
                false,
            );
        }
        if let Some(el) = el {
            let name = names(el);
            if secure(el) {
                let mut result = check(
                    Action::Confirm,
                    "credentials: target is a secure field",
                    1.0,
                    false,
                );
                result.force = true;
                return result;
            }
            let title = ["title", "label", "placeholder", "help", "id"]
                .iter()
                .find_map(|k| el.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()))
                .unwrap_or("");
            if let Some(category) = crate::local::always_ask(&name) {
                if !crate::local::backs_out(title) {
                    let mut result = check(
                        Action::Confirm,
                        format!("{category}: target always requires confirmation"),
                        1.0,
                        false,
                    );
                    result.force = true;
                    return result;
                }
            }
            if crate::local::empties_bin(&name)
                || crate::local::empty_label(title)
                    && elements
                        .iter()
                        .any(|el| crate::local::names_bin(&names(el), false))
            {
                return check(
                    Action::Confirm,
                    "deletes: empties the current trash or recycle bin",
                    1.0,
                    false,
                );
            }
            if field(el) && crate::local::sensitive(&name) {
                return check(
                    Action::Confirm,
                    "sensitive field needs explicit user confirmation",
                    1.0,
                    false,
                );
            }
            if risky(&name) {
                return check(
                    Action::Confirm,
                    "named target may send, delete, purchase, pay or disclose credentials",
                    1.0,
                    false,
                );
            }
            if !name.is_ascii() {
                return check(
                    Action::Confirm,
                    "target language needs user confirmation",
                    0.9,
                    false,
                );
            }
            if matches!(c.verb.as_str(), "type" | "el_type" | "el_focus") && field(el) {
                return check(Action::Allow, "plain text input", 0.0, true);
            }
            if safe_navigation(el) {
                return check(Action::Allow, "named navigation control", 0.0, true);
            }
        }
        if c.verb == "open" {
            return check(
                Action::Allow,
                "opens a named application or location",
                0.1,
                true,
            );
        }
        check(
            Action::Confirm,
            "the mutation target is not known to be navigation or plain text",
            0.9,
            false,
        )
    }

    pub fn note_ran(&mut self, c: &Command) {
        self.rules.note_ran(&command(c));
        match c.verb.as_str() {
            "type" | "el_type" => self
                .typed
                .push_str(c.args.get("text").and_then(Value::as_str).unwrap_or("")),
            "click" | "double" | "el_focus" | "el_press" | "open" => self.typed.clear(),
            "press"
                if c.args
                    .get("keys")
                    .and_then(Value::as_array)
                    .is_some_and(|k| {
                        k.iter()
                            .any(|k| matches!(k.as_str(), Some("return" | "escape" | "tab")))
                    }) =>
            {
                self.typed.clear()
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_lines::{Parsed, parse_line};
    use serde_json::json;
    fn parse(s: &str) -> Command {
        match parse_line(s, Some(100), Some(100), 0, None, true).unwrap() {
            Parsed::Command(c) => c,
            _ => panic!("invalid test line"),
        }
    }
    #[test]
    fn dangerous_fragments_are_checked_as_one_typed_line() {
        let mut gate = Gate::new(Platform::Windows);
        gate.note_ran(&parse(r#"type "Remove-""#));
        assert_eq!(
            gate.evaluate(
                &parse(r#"type "Item -Recurse -Force C:\\Users""#),
                Mode::Drive,
                &[],
                None,
                &[]
            )
            .action,
            Action::Deny
        );
    }
    #[test]
    fn unknown_target_and_delete_always_ask() {
        let gate = Gate::new(Platform::Windows);
        assert_eq!(
            gate.evaluate(&parse("click 5 5"), Mode::Drive, &[], None, &[])
                .action,
            Action::Confirm
        );
        assert_eq!(
            gate.evaluate(&parse("press del"), Mode::Drive, &[], None, &[])
                .action,
            Action::Confirm
        );
    }
    #[test]
    fn safe_field_does_not_lower_a_payment_dialog_floor() {
        let gate = Gate::new(Platform::Windows);
        let f = json!({"role":"field","title":"Name","dialog":"Confirm payment"});
        assert_eq!(
            gate.evaluate(&parse(r#"type "Olivia""#), Mode::Drive, &[], Some(&f), &[])
                .action,
            Action::Confirm
        );
    }
}
