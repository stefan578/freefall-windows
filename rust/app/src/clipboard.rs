//! Clipboard shortcuts and direct OS clipboard access for the desktop UI.
//!
//! eframe's built-in shortcut handling is disabled (`NativeOptions::clipboard_shortcuts = false`)
//! so Freefall owns Ctrl+C/X/V and Shift+Insert. Reading through arboard directly keeps paste
//! working even when egui-winit's internal fallback is active without a live OS clipboard.

use std::time::Duration;

use eframe::egui;

const RETRIES: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    Copy,
    Cut,
    Paste,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardAction {
    None,
    Copy,
    Cut,
    Pasted,
    Empty,
    Unavailable(String),
}

fn shortcut_for(event: &egui::Event) -> Option<Shortcut> {
    let egui::Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let command = (modifiers.ctrl || modifiers.command) && !modifiers.alt;
    let shift_only = modifiers.shift
        && !modifiers.ctrl
        && !modifiers.command
        && !modifiers.alt
        && !modifiers.mac_cmd;
    if command && *key == egui::Key::V {
        return Some(Shortcut::Paste);
    }
    if shift_only && *key == egui::Key::Insert {
        return Some(Shortcut::Paste);
    }
    if command && *key == egui::Key::C {
        return Some(Shortcut::Copy);
    }
    if command && *key == egui::Key::X {
        return Some(Shortcut::Cut);
    }
    if command && *key == egui::Key::Insert {
        return Some(Shortcut::Copy);
    }
    None
}

/// Normalises clipboard line endings for single-line fields and multi-line editors.
pub fn normalize_text(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

/// Reads Unicode text from the OS clipboard, retrying transient lock errors.
/// `Ok(None)` means the clipboard holds no text right now (as opposed to failing to read it).
pub fn read_text() -> Result<Option<String>, String> {
    read_text_with(
        &mut || arboard::Clipboard::new().map_err(|e| e.to_string()),
        &mut |c: &mut arboard::Clipboard| c.get_text().map_err(ArboardRead::from),
    )
}

enum ArboardRead {
    NoText,
    Other(String),
}

impl From<arboard::Error> for ArboardRead {
    fn from(error: arboard::Error) -> Self {
        match error {
            arboard::Error::ContentNotAvailable => Self::NoText,
            other => Self::Other(other.to_string()),
        }
    }
}

fn read_text_with(
    open: &mut dyn FnMut() -> Result<arboard::Clipboard, String>,
    get: &mut dyn FnMut(&mut arboard::Clipboard) -> Result<String, ArboardRead>,
) -> Result<Option<String>, String> {
    let mut last = String::from("unknown clipboard error");
    for attempt in 0..RETRIES {
        match open() {
            Ok(mut clipboard) => match get(&mut clipboard) {
                Ok(text) => return Ok(Some(normalize_text(&text))),
                Err(ArboardRead::NoText) => return Ok(None),
                Err(ArboardRead::Other(error)) => last = error,
            },
            Err(error) => last = error,
        }
        if attempt + 1 < RETRIES {
            std::thread::sleep(Duration::from_millis(15 * u64::from(attempt + 1)));
        }
    }
    Err(format!("clipboard unavailable: {last}"))
}

/// Translates clipboard shortcuts into egui clipboard events for the focused text widget.
///
/// `reader` is injected so headless tests can provide fixture clipboard contents without
/// touching the desktop clipboard.
pub fn handle_shortcuts(
    ctx: &egui::Context,
    reader: &mut dyn FnMut() -> Result<Option<String>, String>,
) -> ClipboardAction {
    let shortcuts: Vec<Shortcut> =
        ctx.input(|i| i.events.iter().filter_map(shortcut_for).collect());
    if shortcuts.is_empty() {
        return ClipboardAction::None;
    }
    let mut events = Vec::new();
    let mut action = ClipboardAction::None;
    for shortcut in shortcuts {
        match shortcut {
            Shortcut::Copy => {
                events.push(egui::Event::Copy);
                action = ClipboardAction::Copy;
            }
            Shortcut::Cut => {
                events.push(egui::Event::Cut);
                action = ClipboardAction::Cut;
            }
            Shortcut::Paste => match reader() {
                Ok(Some(text)) if !text.is_empty() => {
                    events.push(egui::Event::Paste(text));
                    action = ClipboardAction::Pasted;
                }
                Ok(_) => action = ClipboardAction::Empty,
                Err(error) => action = ClipboardAction::Unavailable(error),
            },
        }
    }
    // Drop the raw shortcut keys so widgets only see the clipboard action we generated.
    ctx.input_mut(|i| {
        i.events.retain(|event| shortcut_for(event).is_none());
        i.events.extend(events);
    });
    action
}

/// Reads the clipboard once for an explicit Paste button. Empty or whitespace-only results are
/// reported as `Ok(None)` after trimming so callers can give a clean status message.
pub fn read_for_button() -> Result<Option<String>, String> {
    Ok(read_text()?
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        ctx: &egui::Context,
        input: egui::RawInput,
        add: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(input, add);
        output.textures_delta.clear();
        output
    }

    fn frame(
        ctx: &egui::Context,
        text: &mut String,
        id: egui::Id,
        password: bool,
        input: egui::RawInput,
        reader: &mut dyn FnMut() -> Result<Option<String>, String>,
    ) -> ClipboardAction {
        let mut action = ClipboardAction::None;
        let _ = run(ctx, input, |ui| {
            let ctx = ui.ctx().clone();
            action = handle_shortcuts(&ctx, reader);
            egui::TextEdit::singleline(text)
                .id(id)
                .password(password)
                .show(ui);
        });
        action
    }

    fn key_input(event: egui::Event) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(480.0, 240.0),
            )),
            events: vec![event],
            ..Default::default()
        }
    }

    fn ctrl_key(key: egui::Key) -> egui::RawInput {
        key_input(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        })
    }

    #[test]
    fn ctrl_v_pastes_into_plain_and_password_fields() {
        for password in [false, true] {
            let ctx = egui::Context::default();
            let id = egui::Id::unique("freefall-clipboard-field");
            let mut text = String::new();
            let _ = run(&ctx, egui::RawInput::default(), |ui| {
                ui.ctx().memory_mut(|m| m.request_focus(id));
                let _ = egui::TextEdit::singleline(&mut text)
                    .id(id)
                    .password(password)
                    .show(ui);
            });
            let payload = "sk-test-12345\r\nsecond line";
            let mut reader = || Ok(Some(normalize_text(payload)));
            let action = frame(
                &ctx,
                &mut text,
                id,
                password,
                ctrl_key(egui::Key::V),
                &mut reader,
            );
            assert_eq!(action, ClipboardAction::Pasted);
            // egui flattens newlines to spaces inside a single-line editor.
            assert_eq!(text, "sk-test-12345 second line", "password={password}");
        }
    }

    #[test]
    fn shift_insert_pastes_into_focused_field() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("freefall-clipboard-shift");
        let mut text = String::new();
        let mut reader = || Ok(Some("pasted".to_string()));
        let _ = run(&ctx, egui::RawInput::default(), |ui| {
            ui.ctx().memory_mut(|m| m.request_focus(id));
            let _ = egui::TextEdit::singleline(&mut text).id(id).show(ui);
        });
        let input = key_input(egui::Event::Key {
            key: egui::Key::Insert,
            physical_key: Some(egui::Key::Insert),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        let action = frame(&ctx, &mut text, id, false, input, &mut reader);
        assert_eq!(action, ClipboardAction::Pasted);
        assert_eq!(text, "pasted");
    }

    #[test]
    fn ctrl_c_forwards_a_copy_event_to_the_focused_editor() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("freefall-clipboard-copy");
        let mut text = String::from("copy me");
        let mut reader = || Ok(None);
        let _ = run(&ctx, egui::RawInput::default(), |ui| {
            ui.ctx().memory_mut(|m| m.request_focus(id));
            let _ = egui::TextEdit::singleline(&mut text).id(id).show(ui);
        });
        let action = frame(
            &ctx,
            &mut text,
            id,
            false,
            ctrl_key(egui::Key::A),
            &mut reader,
        );
        assert_eq!(action, ClipboardAction::None);
        let action = frame(
            &ctx,
            &mut text,
            id,
            false,
            ctrl_key(egui::Key::C),
            &mut reader,
        );
        assert_eq!(action, ClipboardAction::Copy);
    }

    #[test]
    fn empty_clipboard_reports_empty_without_injecting_text() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("freefall-clipboard-empty");
        let mut text = String::from("keep");
        let mut reader = || Ok(None);
        let _ = run(&ctx, egui::RawInput::default(), |ui| {
            ui.ctx().memory_mut(|m| m.request_focus(id));
            let _ = egui::TextEdit::singleline(&mut text).id(id).show(ui);
        });
        let action = frame(
            &ctx,
            &mut text,
            id,
            false,
            ctrl_key(egui::Key::V),
            &mut reader,
        );
        assert_eq!(action, ClipboardAction::Empty);
        assert_eq!(text, "keep");
    }

    #[test]
    fn clipboard_lock_errors_are_retried_and_surfaced() {
        let mut opens = 0;
        let result = read_text_with(
            &mut || {
                opens += 1;
                Err("occupied".into())
            },
            &mut |_| Ok(String::new()),
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("occupied"));
        assert_eq!(opens, RETRIES);
        assert_eq!(normalize_text("a\r\nb\rc"), "a\nb\nc");
    }
}
