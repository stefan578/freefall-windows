use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use freefall_client_core::{media, owner};
use freefall_runtime::Config;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

fn connect(brain: &freefall_brain::BrainHandle, nonce: &str) -> WebSocket<TcpStream> {
    connect_capabilities(brain, nonce, json!(["activity.log"]))
}

fn connect_capabilities(
    brain: &freefall_brain::BrainHandle,
    nonce: &str,
    capabilities: Value,
) -> WebSocket<TcpStream> {
    let addr = freefall_client_core::transport::loopback_addr(&brain.url).unwrap();
    let stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (mut ws, _) = tungstenite::client::client(brain.url.as_str(), stream).unwrap();
    send(
        &mut ws,
        "session.create",
        json!({"client":"freefall-windows/test","modes":["dry-run"],"mode":"dry-run","platform":"windows","capabilities":capabilities,"owner_nonce":nonce,"owner_proof":owner::proof(&brain.owner_token,owner::Role::App,nonce)}),
    );
    ws
}

fn send(ws: &mut WebSocket<TcpStream>, kind: &str, data: Value) {
    ws.send(Message::Text(
        json!({"type":kind,"ts":0.0,"data":data}).to_string().into(),
    ))
    .unwrap();
}

fn receive(ws: &mut WebSocket<TcpStream>) -> Value {
    loop {
        match ws.read().unwrap() {
            Message::Text(text) => return serde_json::from_str(&text).unwrap(),
            Message::Ping(_) => {}
            other => panic!("unexpected message {other:?}"),
        }
    }
}

fn until(ws: &mut WebSocket<TcpStream>, kind: &str) -> Value {
    for _ in 0..40 {
        let value = receive(ws);
        if value["type"] == kind {
            return value;
        }
    }
    panic!("missing event {kind}")
}

fn frame(ws: &mut WebSocket<TcpStream>, seq: u32, at: f64) {
    send(
        ws,
        "media.frame.meta",
        json!({"seq":seq,"width":1280,"height":800,"display":1,"scale":1.0,"captured":at}),
    );
    ws.send(Message::Binary(
        media::encode(
            media::MediaKind::ScreenFrame,
            at,
            seq,
            include_bytes!("../../../clients/core/fixtures/frame.jpg"),
        )
        .into(),
    ))
    .unwrap();
}

#[test]
fn owner_is_mutually_proven_and_nonce_cannot_be_replayed() {
    let mut brain = freefall_brain::spawn(Config::default()).unwrap();
    let nonce = owner::random_hex().unwrap();
    let mut ws = connect(&brain, &nonce);
    let created = until(&mut ws, "session.created");
    assert_eq!(
        created["data"]["owner_proof"],
        owner::proof(&brain.owner_token, owner::Role::Brain, &nonce)
    );
    let mut replay = connect(&brain, &nonce);
    match replay.read().unwrap() {
        Message::Close(Some(close)) => assert_eq!(
            close.code,
            tungstenite::protocol::frame::coding::CloseCode::Policy
        ),
        other => panic!("replay accepted: {other:?}"),
    }
    brain.shutdown();
}

#[test]
fn configured_dry_run_refuses_an_acting_session_before_creation() {
    let mut brain = freefall_brain::spawn(Config {
        dry_run: true,
        ..Config::default()
    })
    .unwrap();
    let stream =
        TcpStream::connect(freefall_client_core::transport::loopback_addr(&brain.url).unwrap())
            .unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (mut ws, _) = tungstenite::client::client(brain.url.as_str(), stream).unwrap();
    let nonce = owner::random_hex().unwrap();
    send(
        &mut ws,
        "session.create",
        json!({
            "client":"freefall-windows/test", "modes":["drive"], "mode":"drive",
            "platform":"windows", "drive_consent":true, "owner_nonce":nonce,
            "owner_proof":owner::proof(&brain.owner_token,owner::Role::App,&nonce)
        }),
    );
    match ws.read().unwrap() {
        Message::Close(Some(close)) => {
            assert_eq!(
                close.code,
                tungstenite::protocol::frame::coding::CloseCode::Policy
            );
            assert!(close.reason.contains("dry_run"));
        }
        other => panic!("acting session accepted: {other:?}"),
    }
    brain.shutdown();
}

#[test]
fn configured_session_timeout_reports_once_then_closes_the_connection() {
    let mut brain = freefall_brain::spawn(Config {
        session_timeout_seconds: 1,
        ..Config::default()
    })
    .unwrap();
    let mut ws = connect(&brain, &owner::random_hex().unwrap());
    until(&mut ws, "session.created");
    let started = Instant::now();
    let mut timeouts = 0;
    let mut closed = false;
    while started.elapsed() < Duration::from_secs(5) {
        match ws.read().unwrap() {
            Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                assert_ne!(event["type"], "computer.commands");
                if event["type"] == "error" && event["data"]["code"] == "session_timeout" {
                    timeouts += 1;
                }
            }
            Message::Close(_) => {
                closed = true;
                break;
            }
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected timeout event: {other:?}"),
        }
    }
    assert!(closed, "session remained connected beyond its deadline");
    assert_eq!(timeouts, 1);
    brain.shutdown();
}

#[test]
fn offline_demo_finishes_through_the_real_wire_without_python() {
    let mut brain = freefall_brain::spawn(Config::default()).unwrap();
    let mut ws = connect(&brain, &owner::random_hex().unwrap());
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 0.1);
    send(
        &mut ws,
        "input.text.append",
        json!({"text":"show me a demo"}),
    );
    let mut done = false;
    let mut said = false;
    for _ in 0..30 {
        let event = receive(&mut ws);
        if event["type"] == "say" {
            said = true;
        }
        assert_ne!(event["type"], "computer.commands");
        if event["type"] == "model.call" {
            assert!(event["data"]["provider"].is_string());
            assert!(event["data"]["images"].is_number());
            assert!(event["data"]["cmd_ids"].is_array());
        }
        if event["type"] == "task.updated" && event["data"]["state"] == "done" {
            done = true;
            break;
        }
    }
    assert!(done && said);
    brain.shutdown();
}

fn mock_provider(replies: Vec<String>) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let requests = count.clone();
    let thread = thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut received = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert_ne!(n, 0);
                received.extend_from_slice(&buf[..n]);
                if let Some(i) = received.windows(4).position(|s| s == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&received[..i]).to_ascii_lowercase();
                    let length = headers
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse::<usize>()
                        .unwrap();
                    if received.len() >= i + 4 + length {
                        break;
                    }
                }
            }
            requests.fetch_add(1, Ordering::Release);
            let data = json!({"choices":[{"delta":{"content":reply}}]}).to_string();
            let body = format!("data: {data}\n\ndata: [DONE]\n\n");
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            stream.flush().unwrap();
        }
    });
    (format!("http://{address}/v1"), count, thread)
}

#[test]
fn next_turn_waits_for_ack_and_a_frame_captured_after_that_ack() {
    let (url, count, provider) = mock_provider(vec![
        "click 10 10\n".into(),
        "done \"Observed the dry run.\"\n".into(),
    ]);
    let mut config = Config {
        provider: "openai-compatible:test".into(),
        ..Config::default()
    };
    config.base_urls.insert("openai-compatible".into(), url);
    let mut brain = freefall_brain::spawn(config).unwrap();
    let mut ws = connect(&brain, &owner::random_hex().unwrap());
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 1.0);
    send(&mut ws, "input.text.append", json!({"text":"click once"}));
    let commands = until(&mut ws, "computer.commands");
    let cmd = commands["data"]["cmds"][0]["cmd_id"]
        .as_str()
        .unwrap()
        .to_owned();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(count.load(Ordering::Acquire), 1);
    frame(&mut ws, 2, 1.5);
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":cmd,"ok":true,"at":2.0}]}),
    );
    thread::sleep(Duration::from_millis(100));
    assert_eq!(count.load(Ordering::Acquire), 1);
    frame(&mut ws, 3, 2.1);
    loop {
        let event = until(&mut ws, "task.updated");
        if event["data"]["state"] == "done" {
            break;
        }
    }
    assert_eq!(count.load(Ordering::Acquire), 2);
    provider.join().unwrap();
    brain.shutdown();
}

#[test]
fn controller_task_views_preserve_needs_input_and_failed_outcomes() {
    for (reply, state, outcome) in [
        ("say \"Which document?\"\n", "done", "needs_input"),
        ("", "stopped", "failed"),
    ] {
        let (url, _, provider) = mock_provider(vec![reply.into(), "click 10 10\n".into()]);
        let mut config = Config {
            provider: "openai-compatible:test".into(),
            ..Config::default()
        };
        config.max_turns = 1;
        config.base_urls.insert("openai-compatible".into(), url);
        let path = control_path();
        let root = path.parent().unwrap().parent().unwrap().to_owned();
        let mut brain = freefall_brain::spawn(config).unwrap();
        brain.enable_control_at(&path).unwrap();
        let mut ws = connect(&brain, &owner::random_hex().unwrap());
        until(&mut ws, "session.created");
        frame(&mut ws, 1, 1.0);
        wait_observe(&path);
        send(
            &mut ws,
            "input.text.append",
            json!({"text":"inspect the document"}),
        );
        let task = loop {
            let event = until(&mut ws, "task.updated");
            if event["data"]["state"] == state {
                break event["data"]["task_id"].clone();
            }
        };
        for request in [
            json!({"op":"task_status","id":task}),
            json!({"op":"tasks"}),
            json!({"op":"observe"}),
        ] {
            let value =
                freefall_brain::control_call_at(&path, request.clone(), Duration::from_secs(2))
                    .unwrap();
            let status = match request["op"].as_str().unwrap() {
                "tasks" => &value[0],
                "observe" => &value["tasks"][0],
                _ => &value,
            };
            assert_eq!(status["task_id"], task);
            assert_eq!(status["state"], state);
            assert_eq!(status["outcome"], outcome, "{request}");
        }
        send(&mut ws, "task.activate", json!({"task_id":task}));
        until(&mut ws, "computer.commands");
        let resumed = freefall_brain::control_call_at(
            &path,
            json!({"op":"task_status","id":task}),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(resumed["state"], "active");
        assert!(resumed["outcome"].is_null());
        assert_eq!(resumed["completion_verified"], false);
        assert_eq!(
            resumed["turns"], 1,
            "reactivation restarted the step budget"
        );
        provider.join().unwrap();
        brain.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn queued_tasks_record_their_own_request() {
    let (url, count, provider) = mock_provider(vec![
        "click 10 10\n".into(),
        "done \"First request observed.\"\n".into(),
        "click 20 20\n".into(),
        "done \"Second request observed.\"\n".into(),
    ]);
    let mut config = Config {
        provider: "openai-compatible:test".into(),
        ..Config::default()
    };
    config.base_urls.insert("openai-compatible".into(), url);
    let mut brain = freefall_brain::spawn(config).unwrap();
    let addr = freefall_client_core::transport::loopback_addr(&brain.url).unwrap();
    let stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (mut ws, _) = tungstenite::client::client(brain.url.as_str(), stream).unwrap();
    let nonce = owner::random_hex().unwrap();
    send(
        &mut ws,
        "session.create",
        json!({"client":"freefall-windows/test","modes":["dry-run"],"mode":"dry-run","platform":"windows","capture":"app","target_app":"Notepad","capabilities":["routines"],"owner_nonce":nonce,"owner_proof":owner::proof(&brain.owner_token,owner::Role::App,&nonce)}),
    );
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 1.0);
    send(
        &mut ws,
        "input.text.append",
        json!({"text":"Tasks:\n- Search for Alder\n- Search for Birch\n- [x] Search for Cedar"}),
    );
    let mut checked = false;
    let first = loop {
        let event = receive(&mut ws);
        if event["type"] == "task.updated" && event["data"]["title"] == "Search for Cedar" {
            assert_eq!(event["data"]["state"], "done");
            assert!(event["data"].get("routine").is_none());
            checked = true;
        }
        if event["type"] == "computer.commands" {
            break event;
        }
    };
    assert!(checked);
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":first["data"]["cmds"][0]["cmd_id"],"ok":true,"at":2.0}]}),
    );
    frame(&mut ws, 2, 2.1);
    let first_done = until(&mut ws, "task.updated");
    assert_eq!(first_done["data"]["state"], "done");
    assert_eq!(first_done["data"]["routine"]["request"], "Search for Alder");
    let second = until(&mut ws, "computer.commands");
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":second["data"]["cmds"][0]["cmd_id"],"ok":true,"at":3.0}]}),
    );
    frame(&mut ws, 3, 3.1);
    let second_done = until(&mut ws, "task.updated");
    assert_eq!(second_done["data"]["state"], "done");
    assert_eq!(second_done["data"]["title"], "Search for Birch");
    assert_eq!(
        second_done["data"]["routine"]["request"],
        "Search for Birch"
    );
    assert_eq!(second_done["data"]["routine"]["target"], "Notepad");
    assert_eq!(
        second_done["data"]["routine"]["steps"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(count.load(Ordering::Acquire), 4);
    provider.join().unwrap();
    brain.shutdown();
}

#[test]
fn non_loopback_bind_is_rejected_before_opening_a_listener() {
    assert!(
        freefall_brain::serve(
            Config::default(),
            "0.0.0.0:0".parse().unwrap(),
            None,
            Arc::new(AtomicBool::new(false))
        )
        .unwrap_err()
        .contains("loopback")
    );
}

#[test]
fn shutdown_wakes_idle_websocket_sessions() {
    let mut brain = freefall_brain::spawn(Config::default()).unwrap();
    let mut ws = connect(&brain, &owner::random_hex().unwrap());
    until(&mut ws, "session.created");
    let start = Instant::now();
    brain.shutdown();
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn native_live_function_waits_for_ack_and_fresh_pixels_before_returning_the_result() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let returned = Arc::new(AtomicBool::new(false));
    let result_seen = returned.clone();
    let provider = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        let setup = receive(&mut ws);
        assert_eq!(setup["type"], "session.update");
        ws.send(Message::Text(
            json!({"type":"session.updated"}).to_string().into(),
        ))
        .unwrap();
        loop {
            let event = receive(&mut ws);
            if event
                .pointer("/item/content/0/text")
                .and_then(Value::as_str)
                == Some("click once")
            {
                break;
            }
        }
        let call = json!({"type":"response.output_item.done","item":{"type":"function_call","status":"completed","call_id":"live_call","name":"computer","arguments":"{\"line\":\"click 10 10\"}"}});
        ws.send(Message::Text(call.to_string().into())).unwrap();
        loop {
            let event = receive(&mut ws);
            if event.pointer("/item/type").and_then(Value::as_str) == Some("function_call_output") {
                let output: Value =
                    serde_json::from_str(event["item"]["output"].as_str().unwrap()).unwrap();
                assert_eq!(output["ok"], true);
                assert_eq!(output["dry_run"], true);
                result_seen.store(true, Ordering::Release);
                break;
            }
        }
        ws.send(Message::Text(
            json!({"type":"response.output_audio.delta","delta":"AAAAAA=="})
                .to_string()
                .into(),
        ))
        .unwrap();
        ws.send(Message::Text(
            json!({"type":"response.output_audio_transcript.delta","delta":"Observed."})
                .to_string()
                .into(),
        ))
        .unwrap();
        thread::sleep(Duration::from_millis(200));
    });
    let mut config = Config::default();
    config
        .base_urls
        .insert("openai".into(), format!("http://{addr}/v1"));
    config
        .keys
        .insert("openai".into(), "fixture-not-a-real-api-key".into());
    let mut brain = freefall_brain::spawn(config).unwrap();
    let mut ws = connect_capabilities(
        &brain,
        &owner::random_hex().unwrap(),
        json!(["live", "voice.out"]),
    );
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 1.0);
    send(
        &mut ws,
        "live.start",
        json!({"provider":"openai-realtime:fixture","speak":true}),
    );
    let live = until(&mut ws, "live.state");
    assert_eq!(live["data"]["on"], true);
    send(&mut ws, "input.text.append", json!({"text":"click once"}));
    let commands = until(&mut ws, "computer.commands");
    let id = commands["data"]["cmds"][0]["cmd_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!returned.load(Ordering::Acquire));
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":id,"ok":true,"at":2.0}]}),
    );
    thread::sleep(Duration::from_millis(100));
    assert!(!returned.load(Ordering::Acquire));
    frame(&mut ws, 2, 2.1);
    let mut audio = false;
    let mut transcript = false;
    for _ in 0..20 {
        match ws.read().unwrap() {
            Message::Binary(bytes) => {
                let (kind, _, _, pcm) = media::decode(&bytes).unwrap();
                assert_eq!(kind, media::MediaKind::VoiceOut);
                assert_eq!(pcm, &[0u8; 4]);
                audio = true;
            }
            Message::Text(text) => {
                let event: Value = serde_json::from_str(&text).unwrap();
                if event["type"] == "live.transcript" {
                    assert_eq!(event["data"]["role"], "agent");
                    transcript = true;
                }
            }
            Message::Ping(_) => {}
            other => panic!("unexpected event {other:?}"),
        }
        if audio && transcript {
            break;
        }
    }
    assert!(returned.load(Ordering::Acquire) && audio && transcript);
    provider.join().unwrap();
    brain.shutdown();
}

fn control_path() -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!(
            "freefall-control-test-{}",
            owner::random_hex().unwrap()
        ))
        .join("native/control.json")
}

fn wait_observe(path: &std::path::Path) -> Value {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        match freefall_brain::control_call_at(path, json!({"op":"observe"}), Duration::from_secs(2))
        {
            Ok(value) => return value,
            Err(error) => {
                assert!(Instant::now() < until, "observe failed: {error}");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[test]
fn authenticated_control_uses_only_the_owned_shared_session_and_removes_its_private_descriptor() {
    let path = control_path();
    let root = path.parent().unwrap().parent().unwrap().to_owned();
    let mut brain = freefall_brain::spawn(Config::default()).unwrap();
    brain.enable_control_at(&path).unwrap();
    assert!(
        freefall_brain::control_call_at(&path, json!({"op":"observe"}), Duration::from_secs(2))
            .unwrap_err()
            .contains("session")
    );
    let mut other = freefall_brain::spawn(Config::default()).unwrap();
    assert!(
        other
            .enable_control_at(&path)
            .unwrap_err()
            .contains("another Freefall")
    );
    other.shutdown();
    let mut ws = connect(&brain, &owner::random_hex().unwrap());
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 1.0);
    let view = wait_observe(&path);
    assert_eq!(view["seq"], 1);
    assert!(view["jpeg"].as_str().unwrap().starts_with("/9j/"));
    let descriptor: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut intruder =
        TcpStream::connect(("127.0.0.1", descriptor["port"].as_u64().unwrap() as u16)).unwrap();
    intruder
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    writeln!(
        intruder,
        "{}",
        json!({"token":"0".repeat(64),"op":"observe"})
    )
    .unwrap();
    let mut byte = [0u8; 1];
    assert_eq!(intruder.read(&mut byte).unwrap(), 0);
    assert!(
        freefall_brain::control_call_at(&path, json!({"op":"tasks"}), Duration::from_secs(2))
            .unwrap()
            .is_array()
    );
    send(
        &mut ws,
        "client.state",
        json!({"pointer":{"x":0,"y":0},"held":[],"frames_held":"user"}),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while freefall_brain::control_call_at(&path, json!({"op":"observe"}), Duration::from_secs(2))
        .is_ok()
    {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    brain.shutdown();
    assert!(!path.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn control_action_batch_waits_for_each_ack_and_fresh_frame() {
    let path = control_path();
    let root = path.parent().unwrap().parent().unwrap().to_owned();
    let mut brain = freefall_brain::spawn(Config::default()).unwrap();
    brain.enable_control_at(&path).unwrap();
    let mut ws = connect(&brain, &owner::random_hex().unwrap());
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 1.0);
    wait_observe(&path);
    assert!(
        freefall_brain::control_call_at(
            &path,
            json!({"op":"act","lines":vec!["click 10 10";13]}),
            Duration::from_secs(2)
        )
        .unwrap_err()
        .contains("12 commands")
    );
    let target = path.clone();
    let call = thread::spawn(move || {
        freefall_brain::control_call_at(
            &target,
            json!({"op":"act","lines":["click 10 10","click 20 20"]}),
            Duration::from_secs(10),
        )
    });
    let first = until(&mut ws, "computer.commands");
    let id = first["data"]["cmds"][0]["cmd_id"].clone();
    assert!(!call.is_finished());
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":id,"ok":true,"at":2.0}]}),
    );
    frame(&mut ws, 2, 1.5);
    thread::sleep(Duration::from_millis(100));
    assert!(!call.is_finished());
    frame(&mut ws, 3, 2.1);
    let second = until(&mut ws, "computer.commands");
    let id = second["data"]["cmds"][0]["cmd_id"].clone();
    assert_eq!(second["data"]["frame_seq"], 3);
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":id,"ok":true,"at":3.0}]}),
    );
    thread::sleep(Duration::from_millis(50));
    assert!(!call.is_finished());
    frame(&mut ws, 4, 3.1);
    let results = call.join().unwrap().unwrap();
    assert_eq!(results.as_array().unwrap().len(), 2);
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["line"], "click 20 20");
    brain.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn native_dexter_gesture_runs_through_the_client_and_waits_for_fresh_acknowledged_pixels() {
    fn read_packet(ws: &mut WebSocket<TcpStream>) -> Value {
        struct Binary(Vec<u8>);
        impl<'de> serde::Deserialize<'de> for Binary {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct Visitor;
                impl<'de> serde::de::Visitor<'de> for Visitor {
                    type Value = Binary;
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str("binary image")
                    }
                    fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<Binary, E> {
                        Ok(Binary(bytes.to_vec()))
                    }
                    fn visit_byte_buf<E: serde::de::Error>(
                        self,
                        bytes: Vec<u8>,
                    ) -> Result<Binary, E> {
                        Ok(Binary(bytes))
                    }
                }
                deserializer.deserialize_byte_buf(Visitor)
            }
        }
        #[derive(serde::Deserialize)]
        struct Packet {
            #[serde(rename = "type")]
            kind: String,
            #[serde(default)]
            frame: Option<Binary>,
            #[serde(flatten)]
            other: serde_json::Map<String, Value>,
        }
        loop {
            match ws.read().unwrap() {
                Message::Binary(bytes) => {
                    let packet: Packet = rmp_serde::from_slice(&bytes).unwrap();
                    let mut value = Value::Object(packet.other);
                    value["type"] = json!(packet.kind);
                    if let Some(Binary(bytes)) = packet.frame {
                        value["frame"] = json!(bytes);
                    }
                    return value;
                }
                Message::Ping(_) => {}
                other => panic!("unexpected Dexter packet {other:?}"),
            }
        }
    }
    fn packet(ws: &mut WebSocket<TcpStream>, value: Value) {
        ws.send(Message::Binary(
            rmp_serde::to_vec_named(&value).unwrap().into(),
        ))
        .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let pressed = Arc::new(AtomicBool::new(false));
    let received = pressed.clone();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        let config = read_packet(&mut ws);
        assert_eq!(config["protocol_version"], 106);
        assert_eq!(config["platform"], "windows");
        packet(
            &mut ws,
            json!({"type":"server_config","protocol_version":106,"control_hz":30,"image_schedule":{"request_stride":3,"images_per_request":1,"image_stride":1,"image_on_every_capture":true},"play":{"button_threshold":0.5,"cursor_deadzone":0.0,"scroll_threshold":0.5,"scroll_gain":1.0},"combine":{"name":"play_steps"}}),
        );
        let view = read_packet(&mut ws);
        assert_eq!(view["type"], "view");
        packet(
            &mut ws,
            json!({"type":"view_set","capture":{"x":0,"y":0,"w":1280,"h":800}}),
        );
        let warmup = read_packet(&mut ws);
        assert_eq!(warmup["type"], "warmup");
        assert!(warmup["frame"].as_array().unwrap().len() > 100);
        packet(&mut ws, json!({"type":"warmup_done"}));
        let begin = read_packet(&mut ws);
        let sid = begin["session_id"].clone();
        packet(&mut ws, json!({"type":"session_ready","session_id":sid}));
        let instruction = read_packet(&mut ws);
        assert_eq!(instruction["text"], "click the test button");
        loop {
            let obs = read_packet(&mut ws);
            if obs["type"] == "obs" && obs["request"] == true {
                let id = obs["frame_id"].as_u64().unwrap();
                packet(
                    &mut ws,
                    json!({"type":"actions","session_id":sid,"rows":[[0.25,0.5,1.0,0.0,0.0],[0.25,0.5,0.0,0.0,0.0]],"first_frame_id":id+1,"read_frame_id":id,"inference_ms":1.0,"step_status":"none"}),
                );
                break;
            }
        }
        loop {
            let event = read_packet(&mut ws);
            if event["type"] == "session_end" {
                received.store(true, Ordering::Release);
                break;
            }
        }
    });
    let path = control_path();
    let root = path.parent().unwrap().parent().unwrap().to_owned();
    let cfg = Config {
        pointer: format!("dexter:ws://{addr}/ws"),
        ..Config::default()
    };
    let mut brain = freefall_brain::spawn(cfg).unwrap();
    brain.enable_control_at(&path).unwrap();
    let stream =
        TcpStream::connect(freefall_client_core::transport::loopback_addr(&brain.url).unwrap())
            .unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    let (mut ws, _) = tungstenite::client::client(brain.url.as_str(), stream).unwrap();
    let nonce = owner::random_hex().unwrap();
    send(
        &mut ws,
        "session.create",
        json!({"client":"freefall-windows/test","modes":["dry-run"],"mode":"dry-run","platform":"windows","capture":"app","target_app":"Notepad","owner_nonce":nonce,"owner_proof":owner::proof(&brain.owner_token,owner::Role::App,&nonce)}),
    );
    until(&mut ws, "session.created");
    frame(&mut ws, 1, 1.0);
    wait_observe(&path);
    let target = path.clone();
    let call = thread::spawn(move || {
        freefall_brain::control_call_at(
            &target,
            json!({"op":"point","instruction":"click the test button"}),
            Duration::from_secs(15),
        )
    });
    let command = until(&mut ws, "computer.commands");
    assert_eq!(command["data"]["cmds"][0]["line"], "click 320 400");
    let id = command["data"]["cmds"][0]["cmd_id"].clone();
    send(
        &mut ws,
        "computer.command.results",
        json!({"results":[{"cmd_id":id,"ok":true,"at":2.0}]}),
    );
    thread::sleep(Duration::from_millis(80));
    assert!(!call.is_finished());
    assert!(!pressed.load(Ordering::Acquire));
    frame(&mut ws, 2, 2.1);
    let result = call.join().unwrap().unwrap();
    assert_eq!(result[0]["status"], "pressed");
    server.join().unwrap();
    assert!(pressed.load(Ordering::Acquire));
    brain.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}
