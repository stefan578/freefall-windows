//! Session drawing checks use only fixture backends and an in-memory surface.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use freefall_client_core::drawing::{DrawFeedback, DrawRefresh, DrawRequest, Drawing};
use freefall_client_core::fakes::{self, FakeHandles};
use freefall_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use freefall_client_core::protocol::{AxElement, Mode, ev};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use serde_json::{Value, json};

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};

#[derive(Default)]
struct SurfaceState {
    requests: Vec<DrawRequest>,
    frames: Vec<DrawRefresh>,
    clears: usize,
    active: bool,
}
struct Surface(Rc<RefCell<SurfaceState>>);
impl Drawing for Surface {
    fn draw(&mut self, request: &DrawRequest) -> Result<Value, String> {
        let mut state = self.0.borrow_mut();
        state.requests.push(request.clone());
        state.active = true;
        Ok(json!({"via":"fixture-surface"}))
    }
    fn active(&self) -> bool {
        self.0.borrow().active
    }
    fn references(&self) -> Vec<AxElement> {
        self.0
            .borrow()
            .requests
            .iter()
            .flat_map(|request| request.elements.clone())
            .collect()
    }
    fn refresh(&mut self, frame: DrawRefresh) -> Result<(), String> {
        self.0.borrow_mut().frames.push(frame);
        Ok(())
    }
    fn tick(&mut self) -> Result<Vec<DrawFeedback>, String> {
        Ok(Vec::new())
    }
    fn clear(&mut self) -> Result<bool, String> {
        let mut state = self.0.borrow_mut();
        state.clears += 1;
        Ok(std::mem::replace(&mut state.active, false))
    }
}

fn send(brain: &mut MemTransport, kind: &str, data: Value) {
    brain.send_text(json!({"type":kind,"data":data}).to_string()).unwrap();
}
fn receive(brain: &mut MemTransport) -> Vec<Value> {
    let mut out = Vec::new();
    while let Some(message) = brain.recv(Duration::from_millis(1)).unwrap() {
        if let Incoming::Text(text) = message {
            out.push(serde_json::from_str(&text).unwrap());
        }
    }
    out
}
fn setup() -> (
    Client<MemTransport>,
    MemTransport,
    FakeHandles,
    Rc<RefCell<SurfaceState>>,
) {
    let (wire, mut brain) = mem_pair();
    let (backends, handles) = fakes::backends(Some(APP));
    let mut config = ClientConfig::new("drawing-fixture");
    config.mode = Mode::Guide;
    config.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "Fixture".into(),
    };
    let state = Rc::new(RefCell::new(SurfaceState::default()));
    let mut client = Client::new(config, wire, backends);
    client.set_drawing(Box::new(Surface(Rc::clone(&state)))).unwrap();
    send(
        &mut brain,
        ev::SESSION_CREATED,
        json!({"session":"draw","brain":"fixture"}),
    );
    client.start(Duration::from_secs(1)).unwrap();
    let created = receive(&mut brain);
    assert!(
        created[0]["data"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("draw"))
    );
    (client, brain, handles, state)
}
fn command(client: &mut Client<MemTransport>, brain: &mut MemTransport, data: Value) -> Value {
    send(brain, ev::COMMANDS, json!({"cmds":[data]}));
    client.pump(Duration::from_millis(10)).unwrap();
    receive(brain)
        .into_iter()
        .find(|event| event["type"] == ev::COMMAND_RESULTS)
        .unwrap()["data"]["results"][0]
        .clone()
}

#[test]
fn guide_drawings_need_a_retained_frame_and_receive_secure_rectangles_and_private_masks() {
    let (mut client, mut brain, handles, state) = setup();
    assert_eq!(
        command(
            &mut client,
            &mut brain,
            json!({"cmd_id":"missing","line":"box 10 10 20 20","frame_seq":99})
        )["ok"],
        false
    );
    handles.tree.borrow_mut().push(AxNode {
        owner: Some(APP),
        role: "password".into(),
        secure: true,
        rect: [200, 150, 100, 20],
        ..Default::default()
    });
    client.capture_once().unwrap();
    receive(&mut brain);
    let result = command(
        &mut client,
        &mut brain,
        json!({"cmd_id":"draw","line":"box 120 120 20 20","frame_seq":1}),
    );
    assert_eq!(result["ok"], true);
    assert_eq!(result["observed"]["via"], "fixture-surface");
    let state = state.borrow();
    let request = &state.requests[0];
    assert_eq!(request.secure_rects, [[200, 150, 100, 20]]);
    assert_eq!(request.allowed, Some(vec![[100.0, 100.0, 800.0, 500.0]]));
    assert!(handles.posted.borrow().is_empty());
}

#[test]
fn element_drawings_use_a_fresh_unambiguous_identity_and_refresh_without_a_new_wire_table() {
    let (mut client, mut brain, handles, state) = setup();
    handles.tree.borrow_mut().push(AxNode {
        owner: Some(APP),
        role: "button".into(),
        id: Some("save".into()),
        title: Some("Save".into()),
        enabled: true,
        rect: [220, 200, 80, 25],
        ..Default::default()
    });
    client.capture_once().unwrap();
    let events = receive(&mut brain);
    let table = events.iter().find(|event| event["type"] == ev::AX_ELEMENTS).unwrap()["data"]["table"]
        .as_str()
        .unwrap()
        .to_owned();
    handles.tree.borrow_mut()[0].rect = [250, 220, 80, 25];
    let result = command(
        &mut client,
        &mut brain,
        json!({"cmd_id":"element","line":"box #1","frame_seq":1,"element":{"table":table,"n":1}}),
    );
    assert_eq!(result["ok"], true);
    assert_eq!(state.borrow().requests[0].elements[0].x, 250);
    handles.tree.borrow_mut()[0].rect = [300, 250, 80, 25];
    client.capture_once().unwrap();
    receive(&mut brain);
    assert_eq!(state.borrow().frames.last().unwrap().elements[0].x, 300);
    let duplicate = handles.tree.borrow()[0].clone();
    handles.tree.borrow_mut().push(duplicate);
    assert_eq!(
        command(
            &mut client,
            &mut brain,
            json!({"cmd_id":"ambiguous","line":"box #1","frame_seq":1,"element":{"table":table,"n":1}})
        )["error"],
        "stale_target"
    );
}

#[test]
fn clear_needs_no_frame_and_pause_or_failed_security_refresh_clears_the_surface() {
    let (mut client, mut brain, handles, state) = setup();
    assert_eq!(
        command(&mut client, &mut brain, json!({"cmd_id":"clear","line":"clear"}))["ok"],
        true
    );
    client.capture_once().unwrap();
    receive(&mut brain);
    command(
        &mut client,
        &mut brain,
        json!({"cmd_id":"draw","line":"box 120 120 20 20","frame_seq":1}),
    );
    *handles.ax_fail.borrow_mut() = Some("unavailable".into());
    // send_table also fails after the surface was cleared; it cannot retain
    // old safe-field assumptions while accessibility is unavailable.
    assert!(client.capture_once().is_err());
    assert!(!state.borrow().active);
    assert_eq!(state.borrow().clears, 2);
    *handles.ax_fail.borrow_mut() = None;
    client.pause().unwrap();
    assert_eq!(state.borrow().clears, 3);
}
