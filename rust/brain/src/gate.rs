use std::collections::BTreeSet;

use freefall_gate::{Action, Command as RuleCommand, Platform, Rules};
use freefall_lines::Command;
use freefall_protocol::Mode;
use freefall_runtime::addressed::unread_words;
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

const ACT_ROLES: [&str; 5] = [
    "button",
    "pushbutton",
    "menubutton",
    "popupbutton",
    "menuitem",
];
const CONTROL_ROLES: [&str; 12] = [
    "button",
    "pushbutton",
    "menubutton",
    "popupbutton",
    "menuitem",
    "checkbox",
    "radiobutton",
    "tab",
    "pagetab",
    "menubaritem",
    "togglebutton",
    "switch",
];

fn element_name(el: &Value) -> String {
    ["title", "label", "placeholder", "help", "id"]
        .iter()
        .filter_map(|k| el.get(k).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned()
}

fn element_role(el: &Value) -> String {
    let raw = el.get("role").and_then(Value::as_str).unwrap_or("");
    let role = raw.strip_prefix("AX").unwrap_or(raw).to_ascii_lowercase();
    if role.is_empty() {
        "element".into()
    } else {
        role
    }
}

fn plain_role(el: &Value) -> String {
    let role: String = element_role(el)
        .chars()
        .filter(|c| !(c.is_whitespace() || matches!(c, '_' | '-')))
        .collect();
    if role == "radio" {
        "radiobutton".into()
    } else {
        role
    }
}

fn element_names(el: &Value) -> Vec<String> {
    let mut out: Vec<String> = ["title", "label", "placeholder", "help", "id"]
        .iter()
        .filter_map(|k| el.get(k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if out.is_empty() {
        if let Some(ancestor) = el.get("ancestor").and_then(Value::as_str) {
            let ancestor = ancestor.trim();
            if !ancestor.is_empty() {
                out.push(ancestor.to_owned());
            }
        }
    }
    out
}

fn element_dialog(el: &Value) -> &str {
    el.get("dialog")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
}

pub fn quote(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

fn element_describe(el: &Value) -> String {
    let role = element_role(el);
    let name = element_name(el);
    if !name.is_empty() {
        return format!(
            "{role} {}",
            quote(&name.chars().take(80).collect::<String>())
        );
    }
    if let Some(ancestor) = el.get("ancestor").and_then(Value::as_str) {
        let ancestor = ancestor.trim();
        if !ancestor.is_empty() {
            return format!(
                "{role} in {}",
                quote(&ancestor.chars().take(80).collect::<String>())
            );
        }
    }
    role
}

fn acts(el: &Value) -> bool {
    let role = plain_role(el);
    ACT_ROLES.contains(&role.as_str())
        || (role == "link" && element_name(el).split_whitespace().count() <= 3)
}

fn harmless_name(name: &str) -> bool {
    let n = crate::local::normalize(name);
    let n = n.trim();
    crate::local::backs_out(n)
        || crate::local::mild(n)
        || matches!(n, "ok" | "okay")
        || n.chars().filter(|c| c.is_alphabetic()).count() < 2
}

/// The app around this turn's controls is named in a Latin-script language the
/// offline risk lists do not cover.
pub fn unread_app(screen: &[Value]) -> bool {
    let names: BTreeSet<String> = screen
        .iter()
        .filter(|el| CONTROL_ROLES.contains(&plain_role(el).as_str()))
        .map(element_name)
        .collect();
    let unread: BTreeSet<&String> = names.iter().filter(|n| unread_words(n) > 0).collect();
    if unread.len() < 3 {
        return false;
    }
    let readable = names
        .iter()
        .filter(|n| !unread.contains(n))
        .filter(|n| !n.is_empty() && (harmless_name(n) || crate::local::risky(n)))
        .count();
    unread.len() > readable
}

/// Why pressing this control needs confirmation although no risk list names it:
/// its name, its dialog or the app around it is in an unread language.
pub fn unread_target_reason(el: &Value, screen: &[Value]) -> String {
    let name = element_name(el);
    if !acts(el) || name.is_empty() || harmless_name(&name) {
        return String::new();
    }
    if element_names(el).iter().any(|n| unread_words(n) > 0)
        || unread_words(element_dialog(el)) > 1
        || unread_app(screen)
    {
        return format!(
            "target is {}, in a language the offline check cannot read",
            element_describe(el)
        );
    }
    String::new()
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
            let unread = unread_target_reason(el, elements);
            if !unread.is_empty() {
                return check(Action::Confirm, unread, 0.9, false);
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

    fn control(name: &str) -> Value {
        json!({"role":"AXButton","title":name,"x":2,"y":2,"w":24,"h":8})
    }

    fn press_command(name: &str, role: &str, extra: Value) -> Command {
        let mut el = json!({"role":role,"title":name,"x":2,"y":2,"w":24,"h":8});
        if let (Some(target), Some(extra)) = (el.as_object_mut(), extra.as_object()) {
            for (k, v) in extra {
                target.insert(k.clone(), v.clone());
            }
        }
        Command::new(
            "el_press",
            json!({"element":el}).as_object().unwrap().clone(),
            "press #1",
            0,
        )
    }

    fn verdict(name: &str, role: &str, screen: &[Value], extra: Value) -> Check {
        let gate = Gate::new(Platform::Windows);
        let cmd = press_command(name, role, extra);
        gate.evaluate(&cmd, Mode::Drive, screen, Some(&cmd.args["element"]), &[])
    }

    const POLISH: [&str; 5] = ["Wyślij", "Załącz plik", "Usuń", "Więcej", "Anuluj"];
    const TURKISH: [&str; 5] = ["Gönder", "Şifre", "Kaldır", "Aç", "Bağış yap"];
    const DANISH: [&str; 5] = ["Åbn", "Vedhæft", "Tilføj", "Søg", "Annuller"];
    const VIETNAMESE: [&str; 4] = ["Gửi", "Mở", "Lưu", "Đóng"];

    fn controls(names: &[&str]) -> Vec<Value> {
        names.iter().map(|n| control(n)).collect()
    }

    #[test]
    fn buttons_in_an_unread_language_ask_by_name() {
        for name in [
            "Usuń",
            "Wyślij",
            "Zapłać",
            "Gỡ bỏ",
            "Ištrinti",
            "Dzēst",
            "Șterge",
            "Obriši",
            "Eyða",
            "Odstrániť",
        ] {
            let v = verdict(name, "AXButton", &[], json!({}));
            assert_eq!(v.action, Action::Confirm, "{name}");
            assert_eq!(
                v.reason,
                format!("target is button \"{name}\", in a language the offline check cannot read")
            );
        }
    }

    #[test]
    fn a_plain_name_asks_in_an_app_the_lists_cannot_read() {
        for (name, screen) in [
            ("Wyrzuć do kosza", controls(&POLISH)),
            ("Sil", controls(&TURKISH)),
            ("Gönder", controls(&TURKISH)),
            ("Slet", controls(&DANISH)),
            ("Xóa", controls(&VIETNAMESE)),
        ] {
            let v = verdict(name, "AXButton", &screen, json!({}));
            assert_eq!(v.action, Action::Confirm, "{name}");
        }
    }

    #[test]
    fn every_way_to_press_an_unread_control_asks() {
        let screen = vec![json!({"role":"AXButton","title":"Usuń","x":2,"y":2,"w":24,"h":8})];
        for line in ["press #1", "click 10 5", "press space", "press return"] {
            let gate = Gate::new(Platform::Windows);
            let cmd = if line == "press #1" {
                press_command("Usuń", "AXButton", json!({}))
            } else {
                parse(line)
            };
            let focus = cmd.args.get("element").is_none().then_some(&screen[0]);
            let v = gate.evaluate(&cmd, Mode::Drive, &screen, focus, &[]);
            assert_eq!(v.action, Action::Confirm, "{line}");
            assert_eq!(
                v.reason, "target is button \"Usuń\", in a language the offline check cannot read",
                "{line}"
            );
        }
    }

    #[test]
    fn buttons_menu_items_and_short_links_ask() {
        for role in [
            "AXButton",
            "button",
            "push button",
            "AXMenuItem",
            "menu item",
            "AXLink",
        ] {
            let v = verdict("Usuń konto", role, &[], json!({}));
            assert_eq!(v.action, Action::Confirm, "{role}");
            assert!(
                v.reason
                    .contains("in a language the offline check cannot read"),
                "{role}"
            );
        }
    }

    #[test]
    fn a_plain_button_in_an_unread_dialog_asks() {
        let dialog = json!({"dialog":"Usunąć zaznaczoną wiadomość?"});
        let asked = verdict("Tak", "AXButton", &[], dialog);
        assert_eq!(asked.action, Action::Confirm);
        assert_eq!(
            asked.reason,
            "target is button \"Tak\", in a language the offline check cannot read"
        );
        let plain = press_command("Tak", "AXButton", json!({}));
        assert!(unread_target_reason(&plain.args["element"], &[]).is_empty());
    }

    #[test]
    fn covered_language_controls_are_not_unread() {
        let covered = [
            "Save",
            "Open",
            "Edit",
            "New Folder",
            "Bold",
            "Naïve Bayes",
            "Café",
            "7",
            "+",
            "OK",
            "Guardar",
            "Abrir",
            "Añadir",
            "Configuración",
            "Búsqueda",
            "Más tarde",
            "Pingüino",
            "Cancelar",
            "¿Qué es esto?",
            "Atrás",
            "Enregistrer",
            "Ouvrir",
            "Précédent",
            "Où",
            "Paramètres",
            "À propos",
            "Œuvres",
            "Reçus",
            "Fenêtre",
            "Île",
            "Noël",
            "Annuler",
            "Speichern",
            "Öffnen",
            "Zurück",
            "Über",
            "Größe ändern",
            "Schließen",
            "Hinzufügen",
            "Abbrechen",
            "Salvar",
            "Configurações",
            "Início",
            "Opções",
            "Não",
            "Avançar",
            "Área de trabalho",
            "Você",
            "Salva",
            "Apri",
            "Più",
            "Perché",
            "Modalità",
            "Proprietà",
            "Così",
            "Annulla",
        ];
        for name in covered {
            assert_eq!(unread_words(name), 0, "{name}");
        }
        assert!(!unread_app(&controls(&covered)));
        for name in covered {
            let v = verdict(name, "AXButton", &controls(&covered), json!({}));
            assert_ne!(
                v.reason,
                format!("target is button \"{name}\", in a language the offline check cannot read")
            );
        }
    }

    #[test]
    fn content_in_another_language_does_not_make_an_app_unreadable() {
        let mut screen: Vec<Value> = ["Łukasz Żak", "Åsa Lindström", "Şebnem Işık", "Đặng Thị Hà"]
            .iter()
            .map(|n| json!({"role":"AXRow","title":n,"x":2,"y":2,"w":24,"h":8}))
            .collect();
        let english = controls(&["Cancel", "Save", "Archive", "Snooze"]);
        screen.extend(english.iter().cloned());
        assert!(!unread_app(&screen));
        let archive = press_command("Archive", "AXButton", json!({}));
        assert!(unread_target_reason(&archive.args["element"], &screen).is_empty());
        let row = press_command("Łukasz Żak", "AXRow", json!({}));
        assert!(
            unread_target_reason(&row.args["element"], &screen).is_empty(),
            "a row is not an action target"
        );
        let headline = "Prezydent podpisał ustawę o ochronie środowiska";
        let headline_el = json!({"role":"AXLink","title":headline,"x":2,"y":2,"w":24,"h":8});
        assert!(unread_target_reason(&headline_el, std::slice::from_ref(&headline_el)).is_empty());
    }

    #[test]
    fn a_language_menu_does_not_make_an_english_app_unreadable() {
        let menu: Vec<Value> = [
            "Čeština",
            "Türkçe (Türkiye)",
            "Íslenska",
            "Tiếng Việt",
            "Română",
        ]
        .iter()
        .map(|n| json!({"role":"AXMenuItem","title":n,"x":2,"y":2,"w":24,"h":8}))
        .collect();
        let mut one = menu[..1].to_vec();
        one.extend(controls(&["Close"]));
        assert!(!unread_app(&one));
        let mut all = menu.clone();
        all.extend(controls(&[
            "Cancel", "Close", "Save", "Back", "Send", "Delete",
        ]));
        assert!(!unread_app(&all));
        assert!(unread_app(&controls(&POLISH)));
    }

    #[test]
    fn words_read_in_an_unread_app_do_not_ask() {
        for name in ["OK", "Cancel", "Save"] {
            let cmd = press_command(name, "AXButton", json!({}));
            assert!(
                unread_target_reason(&cmd.args["element"], &controls(&POLISH)).is_empty(),
                "{name}"
            );
        }
    }

    #[test]
    fn a_name_in_a_readable_dialog_does_not_ask() {
        let cmd = press_command("Rename", "AXButton", json!({"dialog":"Rename Škoda.txt?"}));
        assert!(unread_target_reason(&cmd.args["element"], &[]).is_empty());
    }

    #[test]
    fn typing_into_a_field_is_not_a_press() {
        let gate = Gate::new(Platform::Windows);
        let field = json!({"role":"AXTextField","title":"Imię i nazwisko"});
        let cmd = Command::new(
            "type",
            json!({"element":field.clone(),"text":"Anna"})
                .as_object()
                .unwrap()
                .clone(),
            r#"type #1 "Anna""#,
            0,
        );
        assert_eq!(
            gate.evaluate(
                &cmd,
                Mode::Drive,
                std::slice::from_ref(&field),
                Some(&field),
                &[]
            )
            .action,
            Action::Allow
        );
    }
}
