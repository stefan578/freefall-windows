use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use freefall_runtime::{
    Config, audio,
    config::ProviderConfig,
    providers::{self, Message},
};
use serde_json::Value;

fn request(stream: &mut TcpStream) -> String {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut byte = [0];
    while !bytes.ends_with(b"\r\n\r\n") {
        assert!(bytes.len() < 65536);
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
    }
    let headers = String::from_utf8(bytes.clone()).unwrap();
    let length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map(|(_, v)| v.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    assert!(length < 8 * 1024 * 1024);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    bytes.extend(body);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn fixture(
    replies: Vec<(u16, &'static str, String)>,
) -> (String, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        for (status, kind, body) in replies {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut stream = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "request never arrived");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            tx.send(request(&mut stream)).unwrap();
            write!(stream,"HTTP/1.1 {status} OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (base, rx, handle)
}

fn config(vendor: &str, model: &str, base: &str) -> Config {
    let mut cfg = Config {
        provider: format!("{vendor}:{model}"),
        request_timeout_seconds: 5,
        ..Config::default()
    };
    let canonical = freefall_runtime::config::canonical_vendor(vendor);
    cfg.base_urls.insert(canonical.into(), base.into());
    cfg.keys
        .insert(canonical.into(), "fixture-key-never-real".into());
    cfg
}

fn prompt() -> Vec<Message> {
    vec![
        Message {
            role: "system".into(),
            text: "Return Freefall lines.".into(),
            images: vec![],
        },
        Message {
            role: "user".into(),
            text: "Read the fixture.".into(),
            images: vec![],
        },
    ]
}

fn complete(cfg: &Config) -> Result<String, String> {
    providers::complete(cfg, &prompt(), &AtomicBool::new(false), &mut |_| {})
}

#[test]
fn responses_separates_output_messages_and_disables_storage() {
    let body = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"say \\\"one\\\"\",\"output_index\":0}\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"done \\\"two\\\"\\n\",\"output_index\":1}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n";
    let (base, rx, server) = fixture(vec![(200, "text/event-stream", body.into())]);
    let cfg = config("openai", "fixture-model", &base);
    assert_eq!(complete(&cfg).unwrap(), "say \"one\"\ndone \"two\"\n");
    let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(req.starts_with("POST /responses "));
    let data: Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(data["store"], false);
    assert_eq!(data["stream"], true);
    assert!(
        req.to_ascii_lowercase()
            .contains("authorization: bearer fixture-key-never-real")
    );
    server.join().unwrap();
}

#[test]
fn gateway_and_anthropic_use_their_real_protocols() {
    let cases = [
        (
            "openrouter",
            "vendor/model",
            "data: {\"choices\":[{\"delta\":{\"content\":\"done \\\"yes\\\"\\n\"},\"finish_reason\":null}]}\n\ndata: [DONE]\n\n",
            "/chat/completions",
        ),
        (
            "anthropic",
            "claude-5-fixture",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"done \\\"yes\\\"\\n\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n",
            "/messages",
        ),
        (
            "gemini",
            "gemini-3-flash",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done \\\"yes\\\"\\n\"}]},\"finishReason\":\"STOP\"}]}\n\n",
            "/models/gemini-3-flash:streamGenerateContent?alt=sse",
        ),
    ];
    for (vendor, model, body, path) in cases {
        let (base, rx, server) = fixture(vec![(200, "text/event-stream", body.into())]);
        let cfg = config(vendor, model, &base);
        assert_eq!(complete(&cfg).unwrap(), "done \"yes\"\n");
        let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(req.starts_with(&format!("POST {path} ")));
        if vendor == "anthropic" {
            assert!(
                req.to_ascii_lowercase()
                    .contains("anthropic-version: 2023-06-01")
            );
        }
        if vendor == "gemini" {
            assert!(req.to_ascii_lowercase().contains("x-goog-api-key:"));
            assert!(!req.lines().next().unwrap().contains("fixture-key"));
        }
        server.join().unwrap();
    }
}

#[test]
fn mandatory_reasoning_retries_once_without_replaying_text() {
    let(base,rx,server)=fixture(vec![(400,"application/json","{\"error\":{\"message\":\"Reasoning is mandatory\"}}".into()),(200,"text/event-stream","data: {\"choices\":[{\"delta\":{\"content\":\"done \\\"ok\\\"\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into())]);
    let cfg = config("openrouter", "vendor/model", &base);
    let mut deltas = String::new();
    let out = providers::complete(&cfg, &prompt(), &AtomicBool::new(false), &mut |s| {
        deltas.push_str(s)
    })
    .unwrap();
    assert_eq!(out, deltas);
    let first = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let second = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let one: Value = serde_json::from_str(first.split_once("\r\n\r\n").unwrap().1).unwrap();
    let two: Value = serde_json::from_str(second.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(one["reasoning"]["enabled"], false);
    assert_eq!(two["reasoning"]["effort"], "low");
    // A reasoning retry must stay inside the configured hard token ceiling.
    assert_eq!(two["max_tokens"], cfg.max_tokens);
    server.join().unwrap();
}

#[test]
fn computer_use_actions_are_converted_and_safety_blocks_do_not_click() {
    let body = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"click_at\",\"args\":{\"x\":500,\"y\":500,\"safety_decision\":{\"decision\":\"blocked\"}}}}]},\"finishReason\":\"STOP\"}]}\n\n";
    let (base, _rx, server) = fixture(vec![(200, "text/event-stream", body.into())]);
    let cfg = config("gemini-computer-use", "fixture", &base);
    let out = complete(&cfg).unwrap();
    assert!(out.starts_with("say "));
    assert!(!out.starts_with("click "));
    server.join().unwrap();
}

#[test]
fn truncated_or_invalid_streams_are_not_reported_complete() {
    for body in [
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"say x\"}\n\n",
        "data: broken-json\n\n",
    ] {
        let (base, _rx, server) = fixture(vec![(200, "text/event-stream", body.into())]);
        let cfg = config("openai", "fixture", &base);
        assert!(complete(&cfg).is_err());
        server.join().unwrap();
    }
}

#[test]
fn cancellation_does_not_emit_more_provider_text() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (server_tx, server_rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = request(&mut stream);
        server_tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    });
    let cfg = config("openai", "fixture", &base);
    let flag = Arc::new(AtomicBool::new(false));
    let trigger = flag.clone();
    let stopper = std::thread::spawn(move || {
        server_rx.recv().unwrap();
        trigger.store(true, Ordering::Release);
    });
    let start = Instant::now();
    let mut deltas = 0;
    let result = providers::complete(&cfg, &prompt(), &flag, &mut |_| deltas += 1);
    assert_eq!(result.unwrap_err(), "request cancelled");
    assert_eq!(deltas, 0);
    assert!(start.elapsed() < Duration::from_millis(400));
    stopper.join().unwrap();
    server.join().unwrap();
}

#[test]
fn config_redacts_keys_and_preserves_atomic_readback() {
    let directory = std::env::temp_dir().join(format!(
        "freefall-config-test-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("config.toml");
    let mut cfg = Config::default();
    cfg.keys
        .insert("openai".into(), "fixture-never-persist".into());
    assert!(!format!("{cfg:?}").contains("fixture-never-persist"));
    cfg.save(&path).unwrap();
    cfg.fps = 5.0;
    cfg.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("fixture-never-persist"));
    let back = Config::load(Some(&path)).unwrap();
    assert_eq!(back.fps, 5.0);
    assert!(back.keys.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn config_rejects_cleartext_keys_bad_urls_and_nonfinite_numbers() {
    let mut cfg = Config {
        risk_threshold: f64::NAN,
        ..Config::default()
    };
    assert!(cfg.validate().is_err());
    cfg.risk_threshold = 0.6;
    cfg.base_urls.insert(
        "openai".into(),
        "https://user:password@example.com/v1".into(),
    );
    assert!(cfg.validate().is_err());
    cfg.base_urls
        .insert("openai".into(), "http://example.com/v1".into());
    assert!(cfg.validate().is_err());
}

#[test]
fn transcription_uploads_whole_wav_and_honors_language() {
    let (base, rx, server) = fixture(vec![(
        200,
        "application/json",
        "{\"text\":\"fixture transcript\"}".into(),
    )]);
    let mut cfg = config("openai", "fixture", &base);
    cfg.stt = "openai:fixture-speech".into();
    cfg.stt_language = "fr".into();
    let pcm = vec![0; 4800];
    assert_eq!(
        audio::transcribe(&cfg, &pcm, 24000, &AtomicBool::new(false)).unwrap(),
        "fixture transcript"
    );
    let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(req.starts_with("POST /audio/transcriptions "));
    assert!(req.contains("audio.wav"));
    assert!(req.contains("fixture-speech"));
    assert!(req.contains("RIFF"));
    assert!(req.contains("name=\"language\"\r\n\r\nfr"));
    server.join().unwrap();
    assert!(audio::pcm_to_wav(&[0], 24000).is_err());
    assert!(audio::pcm_to_wav(&[0, 0], 0).is_err());
}

#[test]
fn demo_is_explicit_and_realtime_is_not_replaced_with_another_vendor() {
    let cfg = Config::default();
    assert!(complete(&cfg).unwrap().contains("offline demo"));
    let mut cfg = cfg;
    cfg.provider = "gemini-live:fixture".into();
    assert!(
        complete(&cfg)
            .unwrap_err()
            .contains("realtime voice session")
    );
}

#[test]
fn configured_chat_provider_preserves_model_colons_and_temperature() {
    let reply = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices":[{"delta":{"content":"done \"registry\""},"finish_reason":"stop"}]})
    );
    let (base, rx, server) = fixture(vec![(200, "text/event-stream", reply)]);
    let mut cfg = Config {
        provider: "custom-router:qwen3-vl:4b-instruct".into(),
        temperature: 0.65,
        ..Config::default()
    };
    cfg.providers.insert(
        "custom-router".into(),
        ProviderConfig {
            base_url: format!("{base}/custom/v1"),
            api_key_env: "UNUSED_CUSTOM_ROUTER_TEST_KEY".into(),
            require_key: true,
        },
    );
    cfg.keys
        .insert("custom-router".into(), "arbitrary-registry-secret".into());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(async { complete(&cfg) });
    assert_eq!(result.unwrap(), "done \"registry\"");
    let wire = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(wire.starts_with("POST /custom/v1/chat/completions "));
    assert!(
        wire.to_ascii_lowercase()
            .contains("authorization: bearer arbitrary-registry-secret")
    );
    let body: Value = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "qwen3-vl:4b-instruct");
    assert_eq!(body["temperature"], 0.65);
    server.join().unwrap();
}

#[test]
fn optional_provider_never_sends_a_configured_key() {
    let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"done optional\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let (base, rx, server) = fixture(vec![(200, "text/event-stream", reply.into())]);
    let mut cfg = Config {
        provider: "keyless:local:model".into(),
        ..Config::default()
    };
    cfg.providers.insert(
        "keyless".into(),
        ProviderConfig {
            base_url: base,
            api_key_env: "UNUSED_KEYLESS_TEST_KEY".into(),
            require_key: false,
        },
    );
    cfg.keys
        .insert("keyless".into(), "never-send-this-optional-key".into());
    assert_eq!(complete(&cfg).unwrap(), "done optional");
    let wire = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!wire.to_ascii_lowercase().contains("authorization:"));
    assert!(!wire.contains("never-send-this-optional-key"));
    server.join().unwrap();
}

#[test]
fn custom_provider_errors_redact_the_actual_resolved_key() {
    let (base, rx, server) = fixture(vec![(
        400,
        "application/json",
        "{\"error\":{\"message\":\"key rejected: uncommon-secret-value\"}}".into(),
    )]);
    let mut cfg = Config {
        provider: "private-gateway:model".into(),
        ..Config::default()
    };
    cfg.providers.insert(
        "private-gateway".into(),
        ProviderConfig {
            base_url: base,
            api_key_env: "UNUSED_PRIVATE_GATEWAY_TEST_KEY".into(),
            require_key: true,
        },
    );
    cfg.keys
        .insert("private-gateway".into(), "uncommon-secret-value".into());
    let error = complete(&cfg).unwrap_err();
    assert!(error.contains("[redacted]"));
    assert!(!error.contains("uncommon-secret-value"));
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    server.join().unwrap();
}

#[test]
fn configured_request_timeout_is_enforced_by_async_transport() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        request(&mut stream);
        std::thread::sleep(Duration::from_millis(1300));
    });
    let mut cfg = config("openai", "fixture", &base);
    cfg.request_timeout_seconds = 1;
    let started = Instant::now();
    assert!(complete(&cfg).unwrap_err().contains("timed out"));
    assert!(started.elapsed() < Duration::from_secs(2));
    server.join().unwrap();
}
