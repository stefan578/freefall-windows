use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use freefall_runtime::{
    Config,
    realtime::{Event, RealtimeSession, Tool},
};
use serde_json::{Value, json};

fn receive(ws: &mut tungstenite::WebSocket<std::net::TcpStream>) -> Value {
    loop {
        match ws.read().unwrap() {
            tungstenite::Message::Text(text) => return serde_json::from_str(&text).unwrap(),
            tungstenite::Message::Ping(_) => {}
            other => panic!("unexpected fixture frame {other:?}"),
        }
    }
}
fn send(ws: &mut tungstenite::WebSocket<std::net::TcpStream>, value: Value) {
    ws.send(tungstenite::Message::Text(value.to_string().into()))
        .unwrap();
}

#[test]
fn interactions_streams_silence_bargein_and_resumes_same_interaction() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        let setup = receive(&mut ws);
        assert_eq!(setup["event_type"], "interaction.create");
        assert_eq!(setup["store"], false);
        assert_eq!(
            setup["generation_config"]["audio_config"]["input_stream"],
            "audio/pcm;rate=16000"
        );
        send(
            &mut ws,
            json!({"event_type":"interaction.created","interaction_id":"session-fixture-1"}),
        );
        let silence = receive(&mut ws);
        assert_eq!(silence["event_type"], "input.audio.append");
        use base64::Engine;
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(silence["data"].as_str().unwrap())
                .unwrap(),
            vec![0; 3200]
        );
        send(
            &mut ws,
            json!({"events":[{"event_type":"output.transcript.start","source":"user","transcript_id":"u1"},{"event_type":"output.transcript.delta","transcript_id":"u1","text":"open "},{"event_type":"output.transcript.delta","transcript_id":"u1","text":"fixture"},{"event_type":"output.transcript.stop","transcript_id":"u1"},{"event_type":"function_call","call_id":"tool-1","name":"computer","arguments":"{\"line\":\"press tab\"}"}]}),
        );
        loop {
            let message = receive(&mut ws);
            if message["event_type"] == "function_result" {
                assert_eq!(message["call_id"], "tool-1");
                assert_eq!(message["result"]["ok"], true);
                break;
            }
        }
        send(
            &mut ws,
            json!({"event_type":"interaction.requires_reconnection"}),
        );
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut second = tungstenite::accept(stream).unwrap();
        let reconnect = receive(&mut second);
        assert_eq!(
            reconnect,
            json!({"event_type":"interaction.connect","id":"session-fixture-1"})
        );
        send(
            &mut second,
            json!({"event_type":"interaction.connected","interaction_id":"session-fixture-1"}),
        );
        send(
            &mut second,
            json!({"events":[{"event_type":"function_call","call_id":"tool-1","name":"computer","arguments":{"line":"press tab"}},{"event_type":"output.audio.append","data":"AAAAAA=="},{"event_type":"output.transcript.start","source":"model","transcript_id":"m1"},{"event_type":"output.transcript.delta","transcript_id":"m1","text":"Done"},{"event_type":"output.transcript.stop","transcript_id":"m1"},{"event_type":"interaction.completed"}]}),
        );
    });
    let mut config = Config::default();
    config.base_urls.insert("gemini".into(), base);
    config.keys.insert("gemini".into(), "fixture-key".into());
    let cancel = AtomicBool::new(false);
    let mut session = RealtimeSession::connect(
        &config,
        "gemini-duplex:gemini-live-duplex-1",
        "system",
        &[Tool {
            name: "computer".into(),
            description: "line".into(),
            parameters: json!({"type":"object"}),
        }],
        true,
        &cancel,
    )
    .unwrap();
    assert!(session.full_duplex());
    assert!(!session.accepts_text());
    assert!(session.send_text("ignored").is_err());
    let mut interrupted = false;
    let mut final_text = String::new();
    let mut tool_calls = 0;
    let mut audio = false;
    let mut out = String::new();
    loop {
        match session
            .recv(Duration::from_secs(5), &cancel)
            .unwrap()
            .expect("missing Interactions event")
        {
            Event::Interrupted => interrupted = true,
            Event::TranscriptIn { text, final_: true } => final_text = text,
            Event::ToolCall { id, name, .. } => {
                tool_calls += 1;
                session
                    .send_tool_result(&id, &name, json!({"ok":true}))
                    .unwrap();
            }
            Event::AudioOut { pcm, rate } => {
                assert_eq!(rate, 24000);
                assert_eq!(pcm, vec![0; 4]);
                audio = true;
            }
            Event::TranscriptOut(text) => out.push_str(&text),
            Event::Closed => break,
            _ => {}
        }
    }
    assert!(interrupted && audio);
    assert_eq!(final_text, "open fixture");
    assert_eq!(out, "Done");
    assert_eq!(tool_calls, 1);
    session.close();
    server.join().unwrap();
}

#[test]
fn gemini_bidi_goaway_uses_latest_resumption_handle() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        receive(&mut ws);
        send(&mut ws, json!({"setupComplete":{}}));
        send(
            &mut ws,
            json!({"sessionResumptionUpdate":{"resumable":true,"newHandle":"resume-fixture"}}),
        );
        send(&mut ws, json!({"goAway":{"timeLeft":"1s"}}));
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut second = tungstenite::accept(stream).unwrap();
        let setup = receive(&mut second);
        assert_eq!(
            setup["setup"]["sessionResumption"]["handle"],
            "resume-fixture"
        );
        send(&mut second, json!({"setupComplete":{}}));
        send(&mut second, json!({"serverContent":{"turnComplete":true}}));
    });
    let mut config = Config::default();
    config.base_urls.insert("gemini".into(), base);
    config.keys.insert("gemini".into(), "fixture-key".into());
    let cancel = AtomicBool::new(false);
    let mut session =
        RealtimeSession::connect(&config, "gemini-live:fixture", "system", &[], true, &cancel)
            .unwrap();
    assert_eq!(
        session.recv(Duration::from_secs(5), &cancel).unwrap(),
        Some(Event::TurnDone)
    );
    session.close();
    server.join().unwrap();
}

#[test]
fn gemini_live_preserves_audio_transcripts_and_tool_acknowledgments() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        let setup = receive(&mut ws);
        assert_eq!(setup["setup"]["model"], "models/fixture-live");
        assert!(setup["setup"].get("inputAudioTranscription").is_some());
        send(&mut ws, json!({"setupComplete":{}}));
        let audio = receive(&mut ws);
        assert_eq!(
            audio["realtimeInput"]["audio"]["mimeType"],
            "audio/pcm;rate=16000"
        );
        let frame = receive(&mut ws);
        assert_eq!(frame["realtimeInput"]["video"]["mimeType"], "image/jpeg");
        let end = receive(&mut ws);
        assert_eq!(end["realtimeInput"]["audioStreamEnd"], true);
        send(
            &mut ws,
            json!({"serverContent":{"inputTranscription":{"text":"open ","finished":false}}}),
        );
        send(
            &mut ws,
            json!({"serverContent":{"inputTranscription":{"text":"fixture","finished":true}}}),
        );
        send(
            &mut ws,
            json!({"toolCall":{"functionCalls":[{"id":"call-1","name":"computer","args":{"line":"press tab"}}]}}),
        );
        let result = receive(&mut ws);
        assert_eq!(
            result["toolResponse"]["functionResponses"][0]["id"],
            "call-1"
        );
        assert_eq!(
            result["toolResponse"]["functionResponses"][0]["response"]["ok"],
            true
        );
        send(&mut ws, json!({"serverContent":{"turnComplete":true}}));
        let _ = ws.close(None);
    });
    let mut config = Config::default();
    config.base_urls.insert("gemini".into(), base);
    config.keys.insert("gemini".into(), "fixture-key".into());
    let cancel = AtomicBool::new(false);
    let tools = [Tool {
        name: "computer".into(),
        description: "One gated command".into(),
        parameters: json!({"type":"object","properties":{"line":{"type":"string"}},"required":["line"]}),
    }];
    let mut session = RealtimeSession::connect(
        &config,
        "gemini-live:fixture-live",
        "Fixture instructions",
        &tools,
        false,
        &cancel,
    )
    .unwrap();
    session.send_audio(&vec![0; 480], 24000).unwrap();
    session.send_frame(&[0xff, 0xd8, 0xff, 0xd9]).unwrap();
    session.end_audio().unwrap();
    assert_eq!(
        session.recv(Duration::from_secs(3), &cancel).unwrap(),
        Some(Event::TranscriptIn {
            text: "open ".into(),
            final_: false
        })
    );
    assert_eq!(
        session.recv(Duration::from_secs(3), &cancel).unwrap(),
        Some(Event::TranscriptIn {
            text: "open fixture".into(),
            final_: true
        })
    );
    assert_eq!(
        session.recv(Duration::from_secs(3), &cancel).unwrap(),
        Some(Event::ToolCall {
            id: "call-1".into(),
            name: "computer".into(),
            args: json!({"line":"press tab"})
        })
    );
    session
        .send_tool_result("call-1", "computer", json!({"ok":true}))
        .unwrap();
    assert_eq!(
        session.recv(Duration::from_secs(3), &cancel).unwrap(),
        Some(Event::TurnDone)
    );
    session.close();
    server.join().unwrap();
}

#[test]
fn openai_realtime_uses_completed_tool_calls_and_conversation_outputs() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        let setup = receive(&mut ws);
        assert_eq!(setup["type"], "session.update");
        assert_eq!(setup["session"]["output_modalities"], json!(["text"]));
        send(&mut ws, json!({"type":"session.updated"}));
        assert_eq!(receive(&mut ws)["type"], "conversation.item.create");
        assert_eq!(receive(&mut ws)["type"], "response.create");
        send(
            &mut ws,
            json!({"type":"response.function_call_arguments.done","call_id":"early","name":"computer","arguments":"{\"line\":\"press return\"}"}),
        );
        send(
            &mut ws,
            json!({"type":"response.output_item.done","item":{"type":"function_call","status":"completed","call_id":"call-2","name":"computer","arguments":"{\"line\":\"press tab\"}"}}),
        );
        let result = receive(&mut ws);
        assert_eq!(result["item"]["type"], "function_call_output");
        assert_eq!(result["item"]["call_id"], "call-2");
        assert_eq!(receive(&mut ws)["type"], "response.create");
        send(
            &mut ws,
            json!({"type":"response.done","response":{"status":"completed"}}),
        );
        let _ = ws.close(None);
    });
    let mut config = Config::default();
    config.base_urls.insert("openai".into(), base);
    config.keys.insert("openai".into(), "fixture-key".into());
    let cancel = AtomicBool::new(false);
    let mut session = RealtimeSession::connect(
        &config,
        "openai-realtime:fixture-live",
        "Fixture instructions",
        &[],
        false,
        &cancel,
    )
    .unwrap();
    session.send_text("fixture task").unwrap();
    assert_eq!(
        session.recv(Duration::from_secs(3), &cancel).unwrap(),
        Some(Event::ToolCall {
            id: "call-2".into(),
            name: "computer".into(),
            args: json!({"line":"press tab"})
        })
    );
    session
        .send_tool_result("call-2", "computer", json!({"ok":true}))
        .unwrap();
    assert_eq!(
        session.recv(Duration::from_secs(3), &cancel).unwrap(),
        Some(Event::TurnDone)
    );
    session.close();
    server.join().unwrap();
}
