use std::time::Duration;

use freefall_client_core::fakes;
use freefall_client_core::media::{self, MediaKind};
use freefall_client_core::protocol::{Mode, ev};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use serde_json::{Value, json};

fn send(brain: &mut MemTransport, kind: &str, data: Value) {
    brain
        .send_text(json!({ "type": kind, "session": "desktop", "data": data }).to_string())
        .unwrap();
}

fn next(brain: &mut MemTransport) -> Value {
    let Some(Incoming::Text(text)) = brain.recv(Duration::from_millis(100)).unwrap() else {
        panic!("expected a text event");
    };
    serde_json::from_str(&text).unwrap()
}

fn session() -> (Client<MemTransport>, MemTransport) {
    let (wire, mut brain) = mem_pair();
    let mut client = Client::new(ClientConfig::new("freefall-windows/0.4"), wire, fakes::backends(None).0);
    send(
        &mut brain,
        ev::SESSION_CREATED,
        json!({"session":"desktop","brain":"fake"}),
    );
    client.start(Duration::from_secs(1)).unwrap();
    assert_eq!(next(&mut brain)["type"], ev::SESSION_CREATE);
    (client, brain)
}

fn ask(client: &mut Client<MemTransport>, brain: &mut MemTransport, id: &str) {
    send(
        brain,
        ev::CONFIRM_REQUEST,
        json!({
            "confirm_id":id,"summary":"Confirm this action","countdown_s":30.0
        }),
    );
    client.pump(Duration::from_millis(100)).unwrap();
}

#[test]
fn manual_confirmation_waits_for_one_matching_reply_and_headless_still_denies() {
    let (mut client, mut brain) = session();
    ask(&mut client, &mut brain, "headless");
    assert_eq!(next(&mut brain)["data"]["approved"], false);
    client.set_manual_confirmations();
    ask(&mut client, &mut brain, "manual");
    assert!(brain.recv(Duration::from_millis(1)).unwrap().is_none());
    assert!(client.reply_confirmation("unknown", true).is_err());
    client.reply_confirmation("manual", true).unwrap();
    let reply = next(&mut brain);
    assert_eq!(reply["type"], ev::CONFIRM_REPLY);
    assert_eq!(reply["data"]["confirm_id"], "manual");
    assert_eq!(reply["data"]["approved"], true);
    assert!(client.reply_confirmation("manual", true).is_err());
}

#[test]
fn an_expired_manual_confirmation_can_only_be_denied() {
    let (mut client, mut brain) = session();
    client.set_manual_confirmations();
    send(
        &mut brain,
        ev::CONFIRM_REQUEST,
        json!({
            "confirm_id":"expired","summary":"Expired action","countdown_s":0.0
        }),
    );
    client.pump(Duration::from_millis(100)).unwrap();
    assert!(
        client
            .reply_confirmation("expired", true)
            .unwrap_err()
            .contains("expired")
    );
    assert_eq!(next(&mut brain)["data"]["approved"], false);
}

#[test]
fn pause_cancels_confirmation_and_blocks_frames_audio_text_and_input() {
    let (mut client, mut brain) = session();
    client.set_manual_confirmations();
    ask(&mut client, &mut brain, "cancelled");
    client.pause().unwrap();
    assert_eq!(next(&mut brain)["data"]["approved"], false);
    assert_eq!(next(&mut brain)["type"], ev::INPUT_NACK);
    assert!(client.paused());
    assert!(!client.capture_once().unwrap());
    assert!(client.send_audio(&[0, 0]).is_err());
    assert!(client.send_text("request").is_err());
    assert!(client.reply_confirmation("cancelled", true).is_err());
    send(
        &mut brain,
        ev::COMMANDS,
        json!({"cmds":[{"cmd_id":"paused","line":"click 10 10"}]}),
    );
    client.pump(Duration::from_millis(100)).unwrap();
    assert_eq!(next(&mut brain)["data"]["results"][0]["ok"], false);
    client.resume().unwrap();
    assert!(!client.paused());
    client.send_text("new request").unwrap();
    assert_eq!(next(&mut brain)["type"], ev::INPUT_TEXT_APPEND);
    client.stop().unwrap();
    assert!(client.stopped());
    assert!(client.resume().is_err());
}

#[test]
fn stop_releases_held_input_even_when_the_transport_has_closed() {
    let (wire, mut brain) = mem_pair();
    let (backends, handles) = fakes::backends(None);
    let mut cfg = ClientConfig::new("freefall-windows/0.4");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let mut client = Client::new(cfg, wire, backends);
    send(
        &mut brain,
        ev::SESSION_CREATED,
        json!({"session":"desktop","brain":"fake"}),
    );
    client.start(Duration::from_secs(1)).unwrap();
    next(&mut brain);
    client.capture_once().unwrap();
    while brain.recv(Duration::from_millis(1)).unwrap().is_some() {}
    send(
        &mut brain,
        ev::COMMANDS,
        json!({"cmds":[{"cmd_id":"hold","line":"hold control"}]}),
    );
    client.pump(Duration::from_millis(100)).unwrap();
    assert!(!handles.held.borrow().is_empty());
    drop(brain);
    let _ = client.stop();
    assert!(handles.held.borrow().is_empty());
    assert!(client.stopped());
}

#[test]
fn audio_uses_the_wire_header_and_voice_output_is_preserved() {
    let (mut client, mut brain) = session();
    let pcm = [1u8, 2, 3, 4];
    client.send_audio(&pcm).unwrap();
    let Some(Incoming::Binary(bytes)) = brain.recv(Duration::from_millis(100)).unwrap() else {
        panic!("audio missing")
    };
    let (kind, ts, sequence, payload) = media::decode(&bytes).unwrap();
    assert_eq!(kind, MediaKind::AudioIn);
    assert!(ts.is_finite());
    assert_eq!(sequence, 1);
    assert_eq!(payload, pcm);
    client.end_audio().unwrap();
    assert_eq!(next(&mut brain)["type"], ev::INPUT_AUDIO_END);
    assert!(client.send_audio(&[1]).is_err());
    brain
        .send_binary(media::encode(MediaKind::VoiceOut, 0.5, 3, &pcm))
        .unwrap();
    client.pump(Duration::from_millis(100)).unwrap();
    assert_eq!(client.take_voice_frames(), [pcm.to_vec()]);
    assert!(client.take_voice_frames().is_empty());
}

#[test]
fn wire_events_keep_payloads_and_outgoing_events_cannot_forge_input() {
    let (mut client, mut brain) = session();
    send(&mut brain, ev::INK_DRAW, json!({"shapes":[{"kind":"rect","x":10}]}));
    client.pump(Duration::from_millis(100)).unwrap();
    let events = client.take_wire_events();
    assert_eq!(events.last().unwrap()["data"]["shapes"][0]["x"], 10);
    assert!(client.send_desktop_event(ev::COMMAND_RESULTS, json!({})).is_err());
    assert!(
        client
            .send_desktop_event(ev::CONFIRM_REPLY, json!({"confirm_id":"forged","approved":true}))
            .is_err()
    );
    client.send_desktop_event(ev::LIVE_STOP, json!({})).unwrap();
    assert_eq!(next(&mut brain)["type"], ev::LIVE_STOP);
}
