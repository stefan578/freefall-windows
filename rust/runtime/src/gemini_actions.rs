use serde_json::{Value, json};

fn number(args: &Value, name: &str) -> Result<f64, String> {
    args[name]
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("Gemini action needs finite {name}"))
}

fn point(args: &Value, x: &str, y: &str, size: (u32, u32)) -> Result<(u32, u32), String> {
    if size.0 == 0 || size.1 == 0 {
        return Err("Gemini action has no screenshot dimensions".into());
    }
    let px = ((number(args, x)?.clamp(0.0, 999.0) / 1000.0) * f64::from(size.0)).floor() as u32;
    let py = ((number(args, y)?.clamp(0.0, 999.0) / 1000.0) * f64::from(size.1)).floor() as u32;
    Ok((px.min(size.0 - 1), py.min(size.1 - 1)))
}

fn key(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    let key = match lower.as_str() {
        "control_l" | "ctrl_l" | "control" | "ctrl" => "control",
        "control_r" | "ctrl_r" => "rightcontrol",
        "shift_l" => "shift",
        "shift_r" => "rightshift",
        "alt_l" | "option_l" | "alt" => "option",
        "alt_r" | "option_r" => "rightoption",
        "super_l" | "meta_l" | "command_l" | "super" | "meta" | "command" | "win" => "cmd",
        "super_r" | "meta_r" | "command_r" => "rightcmd",
        "caps_lock" => "capslock",
        "arrow_left" | "arrowleft" => "left",
        "arrow_right" | "arrowright" => "right",
        "arrow_up" | "arrowup" => "up",
        "arrow_down" | "arrowdown" => "down",
        "kp_enter" | "linefeed" | "enter" => "return",
        "prior" => "pageup",
        "next" => "pagedown",
        "bracketleft" => "[",
        "bracketright" => "]",
        "apostrophe" => "'",
        "audio_raise_volume" => "volumeup",
        "audio_lower_volume" => "volumedown",
        "audio_mute" => "mute",
        "delete" => "forwarddelete",
        "backspace" => "backspace",
        "escape" | "esc" => "escape",
        other => other,
    };
    if raw == " " {
        return Ok("space".into());
    }
    if key.is_empty() || key.contains(['\r', '\n', '+', ' ']) {
        return Err("Gemini returned an invalid key".into());
    }
    Ok(key.into())
}

fn quoted(value: &str) -> String {
    json!(value.replace("\r\n", "\n").replace('\r', "\n")).to_string()
}

pub(crate) fn to_lines(name: &str, args: &Value, size: (u32, u32)) -> Result<Vec<String>, String> {
    let name = name.trim().to_ascii_lowercase();
    if let Some(decision) = args
        .pointer("/safety_decision/decision")
        .and_then(Value::as_str)
        && matches!(decision, "blocked" | "require_confirmation")
    {
        return Ok(vec![format!(
            "say {}",
            quoted(&format!("Gemini action {name} requires review: {decision}"))
        )]);
    }
    match name.as_str() {
        "click" | "click_at" | "double_click" | "triple_click" | "right_click" | "middle_click"
        | "move" | "hover_at" => {
            let (x, y) = point(args, "x", "y", size)?;
            let command = match name.as_str() {
                "double_click" => format!("double {x} {y}"),
                "triple_click" => format!("click {x} {y} left x3"),
                "right_click" => format!("click {x} {y} right"),
                "middle_click" => format!("click {x} {y} middle"),
                "move" | "hover_at" => format!("move {x} {y}"),
                _ => format!("click {x} {y}"),
            };
            Ok(vec![command])
        }
        "drag_and_drop" => {
            let (x, y) =
                point(args, "start_x", "start_y", size).or_else(|_| point(args, "x", "y", size))?;
            let (u, v) = point(args, "end_x", "end_y", size)
                .or_else(|_| point(args, "destination_x", "destination_y", size))?;
            Ok(vec![format!("drag {x} {y} {u} {v}")])
        }
        "scroll" | "scroll_at" | "scroll_document" => {
            let (x, y) = point(args, "x", "y", size).unwrap_or((size.0 / 2, size.1 / 2));
            let direction = args["direction"].as_str().unwrap_or("down");
            let magnitude = args
                .get("magnitude_in_pixels")
                .or_else(|| args.get("magnitude"))
                .map(|v| {
                    v.as_f64()
                        .filter(|n| n.is_finite())
                        .ok_or("invalid Gemini scroll magnitude")
                })
                .transpose()?
                .unwrap_or(300.0)
                .abs()
                .min(1000.0);
            let vertical = (magnitude / 1000.0 * f64::from(size.1))
                .round_ties_even()
                .max(1.0) as i64;
            let horizontal = (magnitude / 1000.0 * f64::from(size.0))
                .round_ties_even()
                .max(1.0) as i64;
            let (dx, dy) = match direction {
                "down" => (0, vertical),
                "up" => (0, -vertical),
                "right" => (horizontal, 0),
                "left" => (-horizontal, 0),
                _ => return Err("unknown Gemini scroll direction".into()),
            };
            Ok(vec![format!("scroll {x} {y} {dx} {dy}")])
        }
        "type" | "type_text_at" => {
            let mut lines = Vec::new();
            if args.get("x").is_some() || args.get("y").is_some() {
                let (x, y) = point(args, "x", "y", size)?;
                lines.push(format!("click {x} {y}"));
            }
            if args["clear_before_typing"] == true {
                lines.push("press ctrl+a".into());
                lines.push("press backspace".into());
            }
            let text = args["text"]
                .as_str()
                .unwrap_or("")
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let chars = text.chars().collect::<Vec<_>>();
            for part in chars.chunks(1000) {
                lines.push(format!("type {}", quoted(&part.iter().collect::<String>())));
            }
            if args["press_enter"] == true {
                lines.push("press return".into());
            }
            if lines.is_empty() {
                return Err("Gemini returned empty type text".into());
            }
            Ok(lines)
        }
        "press_key" => Ok(vec![format!(
            "press {}",
            key(args["key"].as_str().ok_or("Gemini key missing")?)?
        )]),
        "hotkey" | "key_combination" => {
            let keys = if let Some(text) = args["keys"].as_str() {
                text.split('+').map(key).collect::<Result<Vec<_>, _>>()?
            } else if let Some(parts) = args["keys"].as_array() {
                parts
                    .iter()
                    .map(|p| key(p.as_str().unwrap_or("")))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                return Err("Gemini hotkey is missing keys".into());
            };
            if keys.is_empty() {
                return Err("Gemini hotkey is empty".into());
            }
            Ok(vec![format!("press {}", keys.join("+"))])
        }
        "key_down" | "key_up" => Ok(vec![format!(
            "{} {}",
            if name == "key_down" {
                "hold"
            } else {
                "release"
            },
            key(args["key"].as_str().ok_or("Gemini key missing")?)?
        )]),
        "wait" | "wait_5_seconds" => {
            let seconds = if name == "wait_5_seconds" {
                5.0
            } else {
                args.get("seconds")
                    .map(|_| number(args, "seconds"))
                    .transpose()?
                    .unwrap_or(1.0)
            };
            Ok(vec![format!(
                "wait {}",
                (seconds * 1000.0).round_ties_even().clamp(0.0, 30000.0) as u32
            )])
        }
        "mouse_down" | "mouse_up" => {
            let mut lines = Vec::new();
            if args.get("x").is_some() || args.get("y").is_some() {
                let (x, y) = point(args, "x", "y", size)?;
                lines.push(format!("move {x} {y}"));
            }
            let button = match args["button"].as_str() {
                Some("right") => "right",
                Some("middle") => "middle",
                _ => "left",
            };
            lines.push(if name == "mouse_down" {
                format!("hold mouse {button}")
            } else {
                "release mouse".into()
            });
            Ok(lines)
        }
        _ => Ok(vec![format!(
            "say {}",
            quoted(&format!("Unsupported Gemini action {name}"))
        )]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coordinates_and_safety_match_original() {
        assert_eq!(
            to_lines("click_at", &json!({"x":999,"y":500}), (1920, 1080)).unwrap(),
            ["click 1918 540"]
        );
        assert!(to_lines("click_at", &json!({"x":true,"y":500}), (1920, 1080)).is_err());
        assert!(
            to_lines(
                "click_at",
                &json!({"x":10,"y":10,"safety_decision":{"decision":"blocked"}}),
                (1000, 1000)
            )
            .unwrap()[0]
                .starts_with("say ")
        );
    }
}
