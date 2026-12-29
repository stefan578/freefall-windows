use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::time::Duration;

const MAX_REQUEST: u64 = 262_144;

pub fn run() -> Result<(), String> {
    serve(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        &mut |request| freefall_brain::control_call(request, Duration::from_secs(90)),
    )
}

pub(crate) fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    call: &mut impl FnMut(Value) -> Result<Value, String>,
) -> Result<(), String> {
    loop {
        let mut bytes = Vec::new();
        let count = input
            .by_ref()
            .take(MAX_REQUEST + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(|e| e.to_string())?;
        if count == 0 {
            return Ok(());
        }
        if count as u64 > MAX_REQUEST {
            return Err("MCP request exceeds 256 KiB".into());
        }
        let request: Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => {
                reply(
                    &mut output,
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
                )?;
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        if !request.is_object()
            || request["jsonrpc"] != "2.0"
            || !request["method"].is_string()
            || !(id.is_null() || id.is_number() || id.is_string())
        {
            reply(
                &mut output,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid request"}}),
            )?;
            continue;
        }
        if request.get("id").is_none() {
            continue;
        }
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(
                json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"freefall-rust","version":env!("CARGO_PKG_VERSION")},"instructions":"Start sharing in the Freefall Windows app before using desktop tools. Stop in the app ends access. Drive approval is granted only in the app."}),
            ),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools":tools()})),
            "tools/call" => {
                let result = control_request(&request["params"]).and_then(&mut *call);
                Ok(match result {
                    Ok(mut value) => {
                        let image = if request["params"]["name"] == "freefall_observe" {
                            value
                                .as_object_mut()
                                .and_then(|data| data.remove("jpeg"))
                                .and_then(|data| data.as_str().map(str::to_owned))
                        } else {
                            None
                        };
                        let mut content = vec![json!({"type":"text","text":value.to_string()})];
                        if let Some(data) = image {
                            content
                                .push(json!({"type":"image","data":data,"mimeType":"image/jpeg"}));
                        }
                        json!({"content":content})
                    }
                    Err(error) => json!({"isError":true,"content":[{"type":"text","text":error}]}),
                })
            }
            _ => Err(json!({"code":-32601,"message":"Method not found"})),
        };
        let response = match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
        };
        reply(&mut output, response)?;
    }
}

fn reply(output: &mut impl Write, value: Value) -> Result<(), String> {
    serde_json::to_writer(&mut *output, &value).map_err(|e| e.to_string())?;
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .map_err(|e| e.to_string())
}

fn tools() -> Vec<Value> {
    let mode = json!({"type":"string","enum":["dry-run","guide","background","drive"]});
    let entries = [
        (
            "freefall_observe",
            "Return the latest shared JPEG, frame sequence, mode, label and task states.",
            json!({}),
            vec![],
        ),
        (
            "freefall_run_task",
            "Start a task in the shared app session. Poll task_status for its outcome. Drive needs approval in the app.",
            json!({"text":{"type":"string","minLength":1,"maxLength":8000},"mode":mode,"provider":{"type":"string"},"decider":{"type":"string"}}),
            vec!["text"],
        ),
        (
            "freefall_task_status",
            "Look up one opaque numeric task ID. Unknown IDs never resolve to another task.",
            json!({"id":{"type":"integer","minimum":1}}),
            vec!["id"],
        ),
        (
            "freefall_tasks",
            "List tasks and their current states and outcomes.",
            json!({}),
            vec![],
        ),
        (
            "freefall_act",
            "Run at most 12 validated command lines through the current mode and safety gate. Coordinates are JPEG pixels.",
            json!({"lines":{"type":"array","minItems":1,"maxItems":12,"items":{"type":"string","maxLength":8000}}}),
            vec!["lines"],
        ),
        (
            "freefall_point",
            "Run one short mouse instruction through the configured pointer lane and current safety gate.",
            json!({"instruction":{"type":"string","minLength":1,"maxLength":2000}}),
            vec!["instruction"],
        ),
        (
            "freefall_decide",
            "Ask predicate, choice, or score questions about the shared screen without acting.",
            json!({"questions":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","properties":{"name":{"type":"string"},"kind":{"enum":["predicate","choice","score"]},"instructions":{"type":"string"},"options":{"type":["array","null"],"items":{"type":"string"}},"levels":{"type":["integer","null"],"minimum":2,"maximum":10}},"required":["name","kind","instructions"],"additionalProperties":false}}}),
            vec!["questions"],
        ),
        (
            "freefall_stop",
            "Cancel the current task and pending commands. A fresh frame is required to resume.",
            json!({}),
            vec![],
        ),
        (
            "freefall_set_mode",
            "Select a supported input mode while idle. Only the app can grant Drive consent.",
            json!({"mode":mode}),
            vec!["mode"],
        ),
    ];
    entries.into_iter().map(|(name,description,properties,required)|json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})).collect()
}

fn control_request(params: &Value) -> Result<Value, String> {
    let name = params["name"].as_str().ok_or("tool name is required")?;
    let schema = tools()
        .into_iter()
        .find(|tool| tool["name"] == name)
        .ok_or("unknown Freefall tool")?;
    let empty = serde_json::Map::new();
    let args = match params.get("arguments") {
        Some(value) => value
            .as_object()
            .ok_or("tool arguments must be an object")?,
        None => &empty,
    };
    let properties = schema["inputSchema"]["properties"]
        .as_object()
        .ok_or("invalid tool schema")?;
    if args.keys().any(|key| !properties.contains_key(key)) {
        return Err("tool arguments contain an unknown field".into());
    }
    for required in schema["inputSchema"]["required"]
        .as_array()
        .ok_or("invalid required fields")?
    {
        if !args.contains_key(required.as_str().ok_or("invalid field name")?) {
            return Err(format!(
                "{} is required",
                required.as_str().unwrap_or_default()
            ));
        }
    }
    let mut request = args.clone();
    request.insert(
        "op".into(),
        json!(name.strip_prefix("freefall_").ok_or("invalid tool name")?),
    );
    if name == "freefall_point" {
        let instruction = args
            .get("instruction")
            .and_then(Value::as_str)
            .ok_or("instruction must be a string")?
            .trim();
        if instruction.is_empty()
            || instruction.chars().count() > 2000
            || instruction.chars().any(char::is_control)
        {
            return Err("point instruction must be one printable line of 1–2000 characters".into());
        }
        let quoted = serde_json::to_string(instruction).map_err(|e| e.to_string())?;
        return Ok(json!({"op":"act","lines":[format!("point {quoted}")]}));
    }
    Ok(Value::Object(request))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_tool_names_and_operation_mapping_are_complete() {
        assert_eq!(tools().len(), 9);
        assert_eq!(
            control_request(&json!({"name":"freefall_observe"})).unwrap(),
            json!({"op":"observe"})
        );
        assert!(
            control_request(&json!({"name":"freefall_stop","arguments":{"op":"run_task"}}))
                .is_err()
        );
        assert_eq!(
            control_request(
                &json!({"name":"freefall_point","arguments":{"instruction":"Click \"Apply\""}})
            )
            .unwrap(),
            json!({"op":"act","lines":["point \"Click \\\"Apply\\\"\""]})
        );
        assert!(
            control_request(
                &json!({"name":"freefall_point","arguments":{"instruction":"Click\nApply"}})
            )
            .is_err()
        );
    }
    #[test]
    fn stdio_negotiates_and_returns_observation_images_without_starting_capture() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"freefall_observe\"}}\n"
        );
        let mut output = Vec::new();
        serve(std::io::Cursor::new(input), &mut output, &mut |request| {
            assert_eq!(request["op"], "observe");
            Ok(json!({"jpeg":"YWJj","seq":7}))
        })
        .unwrap();
        let response: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(response["result"]["content"][1]["type"], "image");
        assert_eq!(response["result"]["content"][1]["data"], "YWJj");
        assert!(
            !response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("YWJj")
        );
    }
    #[test]
    fn oversized_stdio_line_is_refused_before_json_parse() {
        let input = vec![b' '; MAX_REQUEST as usize + 1];
        assert!(
            serve(std::io::Cursor::new(input), Vec::new(), &mut |_| panic!(
                "must not dispatch"
            ))
            .is_err()
        );
    }
}
