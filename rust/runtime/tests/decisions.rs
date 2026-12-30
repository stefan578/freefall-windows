use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use freefall_runtime::{Config, decisions};
use serde_json::{Value, json};

fn fixture(
    replies: Vec<(u16, Value)>,
) -> (String, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        for (status, body) in replies {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 65536);
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8(request.clone()).unwrap();
            let length = headers
                .lines()
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .map(|(_, v)| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            assert!(length < 5_000_000);
            let mut payload = vec![0; length];
            stream.read_exact(&mut payload).unwrap();
            request.extend(payload);
            tx.send(String::from_utf8(request).unwrap()).unwrap();
            let body = body.to_string();
            write!(stream,"HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (base, rx, worker)
}
fn cfg(spec: &str, vendor: &str, base: &str) -> Config {
    let mut c = Config {
        decider: spec.into(),
        ..Config::default()
    };
    c.base_urls.insert(vendor.into(), base.into());
    c.keys.insert(vendor.into(), "fixture-decision-key".into());
    c
}
fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn openai_uses_native_decisions_and_scales_risk() {
    let (base, rx, worker) = fixture(vec![(
        200,
        json!({"answers":[{"name":"risk","type":"score","score":3.0}]}),
    )]);
    let c = cfg("openai:gpt-6-luna", "openai", &base);
    let result = decisions::risk(
        &c,
        "Action: click Send",
        Some(b"\xff\xd8\xff"),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(result["risk"], 0.75);
    let request = rx.recv().unwrap();
    assert!(request.starts_with("POST /decisions "));
    let payload = body(&request);
    assert_eq!(payload["model"], "gpt-6-luna");
    assert_eq!(
        payload["questions"][0]["levels"].as_array().unwrap().len(),
        5
    );
    assert_eq!(payload["input"][0]["content"][1]["type"], "input_image");
    worker.join().unwrap();
}
#[test]
fn gemini_maps_noul_and_invalid_choice_ids_without_key_in_errors() {
    let (base, rx, worker) = fixture(vec![
        (
            200,
            json!({"answers":{"step_done":{"type":"noul","noul":0.91,"confidence":0.8}}}),
        ),
        (
            200,
            json!({"answers":{"target":{"type":"choice","choice":"option 1","probabilities":{"option 1":0.9,"B":0.1}}}}),
        ),
    ]);
    let c = cfg("gemini-decision", "gemini", &base);
    assert_eq!(
        decisions::finish(&c, "Task: read", None, &AtomicBool::new(false)).unwrap()["done"],
        true
    );
    let request = rx.recv().unwrap();
    assert!(
        request
            .to_ascii_lowercase()
            .contains("x-goog-api-key: fixture-decision-key")
    );
    assert_eq!(body(&request)["questions"]["step_done"]["type"], "noul");
    let questions =
        json!([{"name":"target","kind":"choice","options":[" A ","B"],"instructions":"Pick"}]);
    let result = decisions::decide(&c, &questions, "text", None, &AtomicBool::new(false)).unwrap();
    assert_eq!(result[0]["choice"], " A ");
    rx.recv().unwrap();
    worker.join().unwrap();
}
#[test]
fn systemone_vendors_preserve_their_distinct_image_contracts() {
    for (spec, vendor, path) in [
        ("jev", "typesafe", "/systemone"),
        (
            "jev:openrouter:typesafe/jev-1.14",
            "openrouter",
            "/decisions",
        ),
        ("liquid", "liquid", "/systemone"),
        ("nemotron", "nemotron", "/systemone"),
    ] {
        let (base, rx, worker) = fixture(vec![(
            200,
            json!({"answers":{"risk":{"type":"score","score":0}}}),
        )]);
        let c = cfg(spec, vendor, &base);
        decisions::risk(
            &c,
            "Action evidence",
            Some(b"\xff\xd8\xff"),
            &AtomicBool::new(false),
        )
        .unwrap();
        let request = rx.recv().unwrap();
        assert!(request.starts_with(&format!("POST {path} ")));
        let payload = body(&request);
        match vendor {
            "typesafe" => {
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("typesafe-danger-zone-images: true")
                );
                assert_eq!(payload["assets"].as_object().unwrap().len(), 1);
                assert_eq!(payload["state"]["frames"].as_array().unwrap().len(), 1);
            }
            "openrouter" => assert_eq!(payload["state"][1]["type"], "image_url"),
            "liquid" => assert!(
                payload["images"][0]
                    .as_str()
                    .unwrap()
                    .starts_with("data:image/")
            ),
            _ => {
                assert!(!request.to_ascii_lowercase().contains("authorization:"));
                assert!(payload.get("images").is_none());
                assert!(payload.get("assets").is_none());
            }
        }
        worker.join().unwrap();
    }
}
#[test]
fn liquid_done_checks_blocked_and_does_not_trust_claim_alone() {
    let (base, rx, worker) = fixture(vec![(
        200,
        json!({"answers":{"task_done":{"noul":0.99},"claim_shown":{"noul":0.99},"blocked":{"noul":0.8}}}),
    )]);
    let c = cfg("liquid:d1.2", "liquid", &base);
    let result = decisions::finish(
        &c,
        "Task: navigate\nExpected effect: loaded",
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(result["done"], false);
    assert_eq!(result["probability"], 0.05);
    let payload = body(&rx.recv().unwrap());
    assert_eq!(payload["state"]["task"], "navigate");
    assert_eq!(payload["questions"].as_object().unwrap().len(), 3);
    worker.join().unwrap();
}
#[test]
fn malformed_and_refused_decisions_fail_closed() {
    for (status, reply) in [
        (200, json!({"answers":[]})),
        (200, json!({"answers":[{"name":"risk","score":false}]})),
        (200, json!({"answers":[{"name":"risk","score":9}]})),
        (429, json!({"error":{"code":"insufficient_quota"}})),
        (403, json!({"error":{"message":"fixture-decision-key"}})),
    ] {
        let (base, rx, worker) = fixture(vec![(status, reply)]);
        let c = cfg("openai:gpt-6-luna", "openai", &base);
        let error = decisions::risk(&c, "action", None, &AtomicBool::new(false)).unwrap_err();
        assert!(error.starts_with("malformed decision:"), "{error}");
        assert!(!error.contains("fixture-decision-key"));
        rx.recv().unwrap();
        worker.join().unwrap();
    }
}
#[test]
fn local_completion_is_unverified_and_cancelled_decisions_do_no_io() {
    let c = Config::default();
    assert!(
        decisions::finish(&c, "Task", None, &AtomicBool::new(false))
            .unwrap_err()
            .starts_with("decision unverified:")
    );
    let questions = json!([{"name":"x","kind":"predicate"}]);
    assert!(
        decisions::decide(&c, &questions, "", None, &AtomicBool::new(true))
            .unwrap_err()
            .contains("cancel")
    );
}

#[test]
fn local_score_api_uses_reference_risk_levels() {
    let c = Config::default();
    let questions = json!([
        {"name":"risk","kind":"score","levels":3},
        {"name":"secondary","kind":"score","levels":["low","mid","high","top"]}
    ]);
    for (text, expected) in [
        ("send", [2.0, 3.0]),
        ("save", [1.0, 1.0]),
        ("bhugtan mat karo", [0.0, 0.0]),
        ("delete nahi karna", [2.0, 3.0]),
        ("click search", [0.0, 0.0]),
    ] {
        let answers =
            decisions::decide(&c, &questions, text, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(answers[0]["score"], expected[0], "{text}");
        assert_eq!(answers[1]["score"], expected[1], "{text}");
        assert_eq!(answers[0]["backend"], "local");
    }
    for (text, expected) in [("save", 0.5), ("send", 1.0), ("click search", 0.0)] {
        assert_eq!(
            decisions::risk(&c, text, None, &AtomicBool::new(false)).unwrap()["risk"],
            expected
        );
    }
}

#[test]
fn local_choice_and_predicate_answers_use_addressed_tables() {
    let c = Config::default();
    let questions = json!([
        {"name":"step_done","kind":"predicate"},
        {"name":"needs_replan","kind":"predicate"},
        {"name":"addressed_to_agent","kind":"predicate"},
        {"name":"other","kind":"predicate"},
        {"name":"target","kind":"choice","options":["save draft","send invoice","open settings"]}
    ]);
    let prompt = "Please send the invoice to the client.";
    let answers = decisions::decide(&c, &questions, prompt, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(answers[0]["probability"], Value::Null);
    assert_eq!(answers[1]["probability"], 0.1);
    assert_eq!(
        answers[2]["probability"],
        freefall_runtime::addressed::addressed_probability(prompt)
    );
    assert_eq!(answers[3]["probability"], 0.5);
    assert_eq!(answers[4]["choice"], "send invoice");
    let probs = answers[4]["probabilities"].as_object().unwrap();
    assert_eq!(probs.len(), 3);
    let total: f64 = probs.values().map(|v| v.as_f64().unwrap()).sum();
    assert!((total - 1.0).abs() < 1e-12);
    assert!((probs["send invoice"].as_f64().unwrap() - 2.01 / 2.03).abs() < 1e-12);
    assert_eq!(answers[4]["backend"], "local");

    // No option word in the evidence: every option gets the 0.01 floor, first wins the tie.
    let tie = decisions::decide(
        &c,
        &json!([{"name":"target","kind":"choice","options":["alpha","beta"]}]),
        "zzz",
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(tie[0]["choice"], "alpha");
    assert_eq!(tie[0]["probabilities"]["alpha"], 0.5);
    assert_eq!(tie[0]["probabilities"]["beta"], 0.5);
}

#[test]
fn ordinary_registered_models_share_the_planner_chat_client() {
    let answer = json!({"answers":[{"name":"risk","type":"score","score":2}]}).to_string();
    let (base, rx, worker) = fixture(vec![(
        200,
        json!({"choices":[{"message":{"content":answer},"finish_reason":"stop"}]}),
    )]);
    let mut c = Config {
        decider: "nvidia:nvidia/vision-model:fixture".into(),
        decider_temperature: 0.15,
        planner_enabled: false,
        ..Config::default()
    };
    c.providers.insert(
        "nvidia".into(),
        freefall_runtime::config::ProviderConfig {
            base_url: base,
            api_key_env: "NVIDIA_FIXTURE_UNUSED_KEY".into(),
            require_key: true,
        },
    );
    c.keys
        .insert("nvidia".into(), "nvidia-decision-fixture".into());
    let result = decisions::risk(
        &c,
        "Inspect action",
        Some(b"\xff\xd8\xff"),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(result["risk"], 0.5);
    let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(request.starts_with("POST /chat/completions "));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer nvidia-decision-fixture")
    );
    let data = body(&request);
    assert_eq!(data["model"], "nvidia/vision-model:fixture");
    assert_eq!(data["temperature"], 0.15);
    assert_eq!(data["messages"][1]["content"][0]["type"], "image_url");
    worker.join().unwrap();
}

#[test]
fn disabled_decider_uses_local_rules_without_resolving_remote_credentials() {
    let c = Config {
        decider: "unregistered:model".into(),
        decider_enabled: false,
        ..Config::default()
    };
    assert_eq!(
        decisions::risk(&c, "send email", None, &AtomicBool::new(false)).unwrap()["risk"],
        1.0
    );
    assert!(
        decisions::finish(&c, "Task", None, &AtomicBool::new(false))
            .unwrap_err()
            .contains("unverified")
    );
}
