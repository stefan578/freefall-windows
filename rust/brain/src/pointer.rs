//! Native Dexter protocol 106. Gestures only leave this worker through the session gate.
use crate::session::Frame;
use freefall_client_core::owner;
use freefall_runtime::Config;
use image::{Rgb, RgbImage};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket, client::IntoClientRequest, stream::MaybeTlsStream};

pub enum Update {
    Command {
        line: String,
        frame: Frame,
        reply: SyncSender<bool>,
    },
    Done(Value),
    Error(String),
}
pub struct Bridge {
    pub updates: Receiver<Update>,
    latest: Arc<Mutex<Frame>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Bridge {
    pub fn spawn(
        config: Config,
        instruction: String,
        frame: Frame,
        dry_run: bool,
    ) -> Result<Self, String> {
        let endpoint = url(&config)?;
        if instruction.trim().is_empty()
            || instruction.chars().count() > 1000
            || instruction.chars().any(char::is_control)
        {
            return Err("pointer needs 1 to 1000 printable characters".into());
        }
        let latest = Arc::new(Mutex::new(frame));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, updates) = mpsc::sync_channel(2);
        let current = latest.clone();
        let cancel = stop.clone();
        std::thread::Builder::new()
            .name("freefall-dexter".into())
            .spawn(move || {
                if let Err(error) = run(
                    config,
                    &endpoint,
                    &instruction,
                    current,
                    &cancel,
                    dry_run,
                    &tx,
                ) {
                    let _ = tx.try_send(Update::Error(error));
                }
            })
            .map_err(|e| format!("pointer worker: {e}"))?;
        Ok(Self {
            updates,
            latest,
            stop,
        })
    }
    pub fn frame(&self, frame: Frame) -> Result<(), String> {
        *self
            .latest
            .lock()
            .map_err(|_| "pointer frame lock failed")? = frame;
        Ok(())
    }
}

fn url(config: &Config) -> Result<reqwest::Url, String> {
    let spec = config.pointer.trim();
    let (vendor, rest) = spec.split_once(':').unwrap_or((spec, ""));
    if vendor != "dexter" {
        return Err("pointer must be dexter or dexter:ws://host:port/ws".into());
    }
    let raw = if !rest.is_empty() {
        rest.to_owned()
    } else {
        std::env::var("FREEFALL_DEXTER_URL")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                config
                    .extra
                    .get("dexter_url")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
            })
            .ok_or("pointer dexter needs FREEFALL_DEXTER_URL")?
    };
    let parsed = reqwest::Url::parse(&raw).map_err(|_| "invalid Dexter URL")?;
    if !matches!(parsed.scheme(), "ws" | "wss")
        || parsed.host_str().is_none()
        || parsed.path() != "/ws"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(
            "Dexter needs ws:// or wss://host:port/ws without credentials, query or fragment"
                .into(),
        );
    }
    let local = parsed.host_str().is_some_and(|h| {
        h.eq_ignore_ascii_case("localhost")
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    let clear = config
        .extra
        .get("dexter_allow_cleartext")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || std::env::var("FREEFALL_DEXTER_ALLOW_CLEARTEXT").is_ok_and(|v| v == "1");
    if parsed.scheme() == "ws" && !local && !clear {
        return Err("remote Dexter requires wss://; cleartext is allowed only by explicit dexter_allow_cleartext".into());
    }
    Ok(parsed)
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;
fn connect(
    endpoint: &reqwest::Url,
    config: &Config,
    cancel: &AtomicBool,
) -> Result<Socket, String> {
    let mut request = endpoint
        .as_str()
        .into_client_request()
        .map_err(|_| "invalid Dexter request")?;
    let key = std::env::var("FREEFALL_DEXTER_KEY")
        .ok()
        .filter(|s| !s.is_empty())
        .or(config.api_key("dexter")?);
    if let Some(key) = key {
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {key}")
                .parse()
                .map_err(|_| "invalid Dexter API key")?,
        );
    }
    let host = endpoint
        .host_str()
        .ok_or("Dexter URL needs a host")?
        .trim_matches(['[', ']']);
    let port = endpoint
        .port_or_known_default()
        .ok_or("Dexter URL needs a port")?;
    let mut socket = None;
    let until = Instant::now() + Duration::from_secs(10);
    for addr in (host, port)
        .to_socket_addrs()
        .map_err(|_| "cannot resolve Dexter host")?
    {
        if cancel.load(Ordering::Acquire) {
            return Err("pointer interrupted".into());
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&addr, left.min(Duration::from_secs(2))) {
            socket = Some(stream);
            break;
        }
    }
    let stream = socket.ok_or("cannot connect to Dexter server")?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|_| "cannot configure Dexter socket")?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|_| "cannot configure Dexter socket")?;
    let options = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(1_048_576))
        .max_frame_size(Some(1_048_576))
        .max_write_buffer_size(16 * 1024 * 1024);
    let (mut ws, _) = tungstenite::client_tls_with_config(request, stream, Some(options), None)
        .map_err(|_| "Dexter WebSocket handshake failed")?;
    let tcp = match ws.get_mut() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::Rustls(tls) => &mut tls.sock,
        _ => return Err("unsupported Dexter TLS connector".into()),
    };
    tcp.set_read_timeout(None)
        .and_then(|_| tcp.set_write_timeout(None))
        .and_then(|_| tcp.set_nonblocking(true))
        .map_err(|_| "cannot configure Dexter socket")?;
    Ok(ws)
}

struct Packet<'a> {
    value: Value,
    frame: Option<&'a [u8]>,
}
struct Bytes<'a>(&'a [u8]);
impl Serialize for Bytes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
    }
}
impl Serialize for Packet<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let fields = self
            .value
            .as_object()
            .ok_or_else(|| serde::ser::Error::custom("packet must be a map"))?;
        let mut map =
            serializer.serialize_map(Some(fields.len() + usize::from(self.frame.is_some())))?;
        for (key, value) in fields {
            map.serialize_entry(key, value)?;
        }
        if let Some(frame) = self.frame {
            map.serialize_entry("frame", &Bytes(frame))?;
        }
        map.end()
    }
}
fn send(ws: &mut Socket, value: Value, frame: Option<&[u8]>) -> Result<(), String> {
    let bytes = rmp_serde::to_vec_named(&Packet { value, frame })
        .map_err(|_| "cannot encode Dexter packet")?;
    if bytes.len() > 12 * 1024 * 1024 {
        return Err("Dexter outgoing packet exceeds 12 MiB".into());
    }
    match ws.send(Message::Binary(bytes.into())) {
        Ok(()) => Ok(()),
        Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => Ok(()),
        Err(_) => Err("Dexter send failed".into()),
    }
}
fn receive(ws: &mut Socket) -> Result<Option<Value>, String> {
    match ws.read() {
        Ok(Message::Binary(bytes)) => {
            let value: Value =
                rmp_serde::from_slice(&bytes).map_err(|_| "Dexter sent malformed MessagePack")?;
            if value["type"].as_str().is_none() {
                return Err("Dexter message has no type".into());
            }
            Ok(Some(value))
        }
        Ok(Message::Ping(_) | Message::Pong(_)) => Ok(None),
        Ok(Message::Close(_)) => Err("Dexter closed the connection".into()),
        Ok(_) => Err("Dexter protocol requires binary MessagePack maps".into()),
        Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => Ok(None),
        Err(_) => Err("Dexter receive failed".into()),
    }
}
fn flush(ws: &mut Socket) -> Result<(), String> {
    match ws.flush() {
        Ok(()) => Ok(()),
        Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => Ok(()),
        Err(_) => Err("Dexter flush failed".into()),
    }
}
fn expect(
    ws: &mut Socket,
    kinds: &[&str],
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("pointer interrupted".into());
        }
        if Instant::now() > deadline {
            return Err("Dexter handshake stage timed out".into());
        }
        flush(ws)?;
        if let Some(value) = receive(ws)? {
            let kind = value["type"].as_str().unwrap_or("");
            if kinds.contains(&kind) {
                return Ok(value);
            }
            if !["obs_ack", "keepalive", "actions"].contains(&kind) {
                return Err(format!("unexpected Dexter message {kind}"));
            }
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}
impl Rect {
    fn json(self) -> Value {
        json!({"x":self.x,"y":self.y,"w":self.w,"h":self.h})
    }
    fn read(value: &Value, width: u32, height: u32) -> Result<Self, String> {
        let n = |k: &str| {
            value[k]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("invalid Dexter capture rectangle")
        };
        let r = Self {
            x: n("x")?,
            y: n("y")?,
            w: n("w")?,
            h: n("h")?,
        };
        if r.w == 0
            || r.h == 0
            || r.x.checked_add(r.w).is_none_or(|n| n > width)
            || r.y.checked_add(r.h).is_none_or(|n| n > height)
        {
            return Err("Dexter capture rectangle is outside the shared frame".into());
        }
        Ok(r)
    }
}
fn number(v: &Value, low: f64, high: f64) -> Result<f64, String> {
    v.as_f64()
        .filter(|n| n.is_finite() && *n >= low && *n <= high)
        .ok_or_else(|| "Dexter sent an out-of-range numeric value".into())
}
fn integer(v: &Value, low: u64, high: u64) -> Result<u64, String> {
    v.as_u64()
        .filter(|n| (low..=high).contains(n))
        .ok_or_else(|| "Dexter sent an out-of-range integer".into())
}
struct Play {
    hz: u32,
    stride: u32,
    button: f64,
    scroll: f64,
    gain: f64,
}
impl Play {
    fn read(value: &Value) -> Result<Self, String> {
        if value["protocol_version"] != 106
            || value["combine"]["name"] != "play_steps"
            || value["image_schedule"]["image_on_every_capture"] != true
        {
            return Err(
                "Dexter requires protocol 106 and play_steps with images on every capture".into(),
            );
        }
        for k in ["images_per_request", "image_stride"] {
            integer(&value["image_schedule"][k], 1, 1000)?;
        }
        number(&value["play"]["cursor_deadzone"], 0.0, 1.0)?;
        Ok(Self {
            hz: integer(&value["control_hz"], 1, 240)? as u32,
            stride: integer(&value["image_schedule"]["request_stride"], 1, 1000)? as u32,
            button: number(&value["play"]["button_threshold"], 0.0, 1.0)?,
            scroll: number(&value["play"]["scroll_threshold"], 0.0, 1.0)?,
            gain: number(&value["play"]["scroll_gain"], 0.0, 100.0)?,
        })
    }
}

#[derive(Debug, PartialEq)]
struct Gesture {
    kind: &'static str,
    x: f64,
    y: f64,
    ticks: i32,
}
fn classify(rows: &[[f64; 5]], held: bool, play: &Play) -> Gesture {
    let last = rows.last().expect("rows validated");
    let mut g = Gesture {
        kind: "move",
        x: last[0],
        y: last[1],
        ticks: 0,
    };
    if rows.iter().any(|r| r[3] > play.button) {
        g.kind = "right";
        return g;
    }
    let scroll = rows
        .iter()
        .filter(|r| r[4].abs() >= play.scroll)
        .map(|r| r[4])
        .sum::<f64>()
        * play.gain;
    if scroll != 0.0 {
        g.kind = "scroll";
        g.ticks = (if scroll.abs() < 1.0 {
            scroll.signum()
        } else {
            scroll.trunc()
        })
        .clamp(-500.0, 500.0) as i32;
        return g;
    }
    let mut before = held;
    let mut presses = 0;
    for row in rows {
        let down = row[2] > play.button;
        if down && !before {
            presses += 1;
        }
        before = down;
    }
    g.kind = if presses >= 2 {
        "double"
    } else if rows.iter().all(|r| r[2] > play.button) {
        "hold"
    } else if held {
        "release"
    } else if rows[0][2] > play.button || presses > 0 {
        "click"
    } else {
        "move"
    };
    g
}
struct Lane {
    capture: Rect,
    cursor: (i64, i64),
    hold: Option<(i64, i64)>,
}
impl Lane {
    fn point(&self, x: f64, y: f64) -> (i64, i64) {
        let r = self.capture;
        (
            (f64::from(r.x) + x * f64::from(r.w))
                .round_ties_even()
                .min(f64::from(r.x + r.w - 1)) as i64,
            (f64::from(r.y) + y * f64::from(r.h))
                .round_ties_even()
                .min(f64::from(r.y + r.h - 1)) as i64,
        )
    }
    fn line(&mut self, g: &Gesture) -> Option<String> {
        let (mut x, mut y) = self.point(g.x, g.y);
        let mut line = None;
        match g.kind {
            "hold" => {
                self.hold.get_or_insert((x, y));
            }
            "release" => {
                let (sx, sy) = self.hold.take().unwrap_or((x, y));
                if (sx - x).abs() + (sy - y).abs() < 4 {
                    (x, y) = (sx, sy);
                    line = Some(format!("click {x} {y}"));
                } else {
                    line = Some(format!("drag {sx} {sy} {x} {y}"));
                }
            }
            _ => {
                self.hold = None;
                line = match g.kind {
                    "click" => Some(format!("click {x} {y}")),
                    "double" => Some(format!("double {x} {y}")),
                    "right" => Some(format!("click {x} {y} right")),
                    "scroll" => Some(format!("scroll {x} {y} 0 {}", -g.ticks * 40)),
                    "move" if (self.cursor.0 - x).abs() + (self.cursor.1 - y).abs() >= 3 => {
                        Some(format!("move {x} {y}"))
                    }
                    _ => None,
                };
            }
        }
        if line.is_some() {
            self.cursor = (x, y);
        }
        line
    }
}

fn decode(frame: &Frame, guard: Option<[u32; 4]>) -> Result<RgbImage, String> {
    let image = image::load_from_memory_with_format(&frame.jpeg, image::ImageFormat::Jpeg)
        .map_err(|_| "cannot decode pointer JPEG")?
        .to_rgb8();
    if image.dimensions() != (frame.width, frame.height) {
        return Err("pointer JPEG geometry changed".into());
    }
    if let Some([x0, y0, x1, y1]) = guard {
        for (x, y, p) in image.enumerate_pixels() {
            if (x < x0 || x >= x1 || y < y0 || y >= y1) && luma(p) > 24 {
                return Err(
                    "pointer privacy guard found lit pixels outside its allowed rectangle".into(),
                );
            }
        }
    }
    Ok(image)
}
fn luma(p: &Rgb<u8>) -> u32 {
    (299 * u32::from(p[0]) + 587 * u32::from(p[1]) + 114 * u32::from(p[2]) + 500) / 1000
}
fn lit(image: &RgbImage) -> Rect {
    let (w, h) = image.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in image.enumerate_pixels() {
        if luma(p) > 24 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    if x1 > x0 && y1 > y0 {
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    } else {
        Rect { x: 0, y: 0, w, h }
    }
}
fn encode(image: &RgbImage, capture: Rect, cursor: (i64, i64)) -> Result<Vec<u8>, String> {
    let mut crop =
        image::imageops::crop_imm(image, capture.x, capture.y, capture.w, capture.h).to_image();
    const POLY: [(i64, i64); 7] = [
        (0, 0),
        (0, 17),
        (4, 13),
        (7, 20),
        (10, 19),
        (7, 12),
        (12, 12),
    ];
    let inside = |x: i64, y: i64| {
        let mut hit = false;
        let mut prev = POLY[6];
        for now in POLY {
            if (now.1 > y) != (prev.1 > y)
                && x < (prev.0 - now.0) * (y - now.1) / (prev.1 - now.1) + now.0
            {
                hit = !hit;
            }
            prev = now;
        }
        hit
    };
    let (cx, cy) = (
        cursor.0 - i64::from(capture.x),
        cursor.1 - i64::from(capture.y),
    );
    for y in 0..=20 {
        for x in 0..=12 {
            let (px, py) = (cx + x, cy + y);
            if inside(x, y)
                && px >= 0
                && py >= 0
                && px < i64::from(crop.width())
                && py < i64::from(crop.height())
            {
                let border = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .any(|&(dx, dy)| !inside(x + dx, y + dy));
                crop.put_pixel(
                    px as u32,
                    py as u32,
                    Rgb(if border { [0; 3] } else { [255; 3] }),
                );
            }
        }
    }
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 50)
        .encode_image(&crop)
        .map_err(|_| "cannot encode pointer JPEG")?;
    Ok(bytes)
}
fn extra(config: &Config, name: &str, default: f64, low: f64, high: f64) -> Result<f64, String> {
    let value = config
        .extra
        .get(name)
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)))
        .unwrap_or(default);
    if !value.is_finite() || value < low || value > high {
        return Err(format!("{name} must be between {low} and {high}"));
    }
    Ok(value)
}
fn guard(config: &Config) -> Result<Option<[u32; 4]>, String> {
    let Some(text) = config
        .extra
        .get("pointer_guard_box")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let values = text
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<u32>()
                .map_err(|_| "pointer_guard_box needs x0,y0,x1,y1")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let values: [u32; 4] = values
        .try_into()
        .map_err(|_| "pointer_guard_box needs four values")?;
    if values[2] <= values[0] || values[3] <= values[1] {
        return Err("pointer_guard_box must have positive dimensions".into());
    }
    Ok(Some(values))
}

fn run(
    config: Config,
    endpoint: &reqwest::Url,
    instruction: &str,
    latest: Arc<Mutex<Frame>>,
    cancel: &AtomicBool,
    dry_run: bool,
    tx: &SyncSender<Update>,
) -> Result<(), String> {
    let initial = latest
        .lock()
        .map_err(|_| "pointer frame lock failed")?
        .clone();
    let guard = guard(&config)?;
    let mut image = decode(&initial, guard)?;
    let max_seconds = extra(&config, "pointer_max_seconds", 20.0, 1.0, 120.0)?;
    let max_presses = extra(&config, "pointer_max_presses", 2.0, 1.0, 20.0)? as u32;
    let mut ws = connect(endpoint, &config, cancel)?;
    send(
        &mut ws,
        json!({"type":"config","protocol_version":106,"package_version":"freefall-rust-0.4.0","platform":"windows","features":[]}),
        None,
    )?;
    let play = Play::read(&expect(
        &mut ws,
        &["server_config"],
        Duration::from_secs(10),
        cancel,
    )?)?;
    let display = Rect {
        x: 0,
        y: 0,
        w: initial.width,
        h: initial.height,
    };
    let wanted = lit(&image);
    send(
        &mut ws,
        json!({"type":"view","display":display.json(),"wanted":wanted.json()}),
        None,
    )?;
    let mut view = expect(
        &mut ws,
        &["view_set", "view_refused"],
        Duration::from_secs(10),
        cancel,
    )?;
    if view["type"] == "view_refused" && wanted != display {
        send(
            &mut ws,
            json!({"type":"view","display":display.json(),"wanted":display.json()}),
            None,
        )?;
        view = expect(
            &mut ws,
            &["view_set", "view_refused"],
            Duration::from_secs(10),
            cancel,
        )?;
    }
    if view["type"] == "view_refused" {
        return Err("Dexter refused the current shared view".into());
    }
    let capture = Rect::read(&view["capture"], initial.width, initial.height)?;
    let mut lane = Lane {
        capture,
        cursor: (
            i64::from(capture.x + capture.w / 2),
            i64::from(capture.y + capture.h / 2),
        ),
        hold: None,
    };
    let warmup = encode(&image, capture, lane.cursor)?;
    send(&mut ws, json!({"type":"warmup"}), Some(&warmup))?;
    expect(&mut ws, &["warmup_done"], Duration::from_secs(240), cancel)?;
    let sid = format!("ff_{}", &owner::random_hex()?[..20]);
    send(
        &mut ws,
        json!({"type":"session_begin","session_id":sid}),
        None,
    )?;
    if expect(&mut ws, &["session_ready"], Duration::from_secs(10), cancel)?["session_id"] != sid {
        return Err("Dexter acknowledged another session".into());
    }
    send(
        &mut ws,
        json!({"type":"instruction","session_id":sid,"text":instruction,"frame_id":0}),
        None,
    )?;
    let started = Instant::now();
    let mut source = initial;
    let mut fid = 0u64;
    let mut next = Instant::now();
    let mut last_request = None::<u64>;
    let mut requests = BTreeMap::<u64, Frame>::new();
    let mut pending = None::<(Receiver<bool>, bool)>;
    let mut awaiting = false;
    let mut steps = 0;
    let mut presses = 0;
    let mut scrolls = 0;
    let mut lines = Vec::new();
    let mut state = [0.5, 0.5, 0.0, 0.0, 0.0];
    let mut jpeg = warmup;
    let mut cache = (source.seq, lane.cursor);
    let mut ending = None::<&str>;
    let mut rows = VecDeque::<[f64; 5]>::new();
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            break "stopped";
        }
        if started.elapsed().as_secs_f64() > max_seconds {
            break "timeout";
        }
        if let Some((receiver, press)) = &pending {
            match receiver.try_recv() {
                Ok(true) => {
                    let stop = dry_run && *press;
                    pending = None;
                    if stop {
                        break "pressed";
                    }
                }
                Ok(false) | Err(mpsc::TryRecvError::Disconnected) => break "stopped",
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if pending.is_none() {
            if let Some(status) = ending {
                break status;
            }
        }
        let current = latest
            .lock()
            .map_err(|_| "pointer frame lock failed")?
            .clone();
        if current.seq != source.seq {
            if current.width != source.width
                || current.height != source.height
                || current.display != source.display
                || current.scale != source.scale
                || current.region != source.region
            {
                return Err("pointer frame mapping changed; queued gestures were cancelled".into());
            }
            image = decode(&current, guard)?;
            source = current;
        }
        for _ in 0..16 {
            let Some(value) = receive(&mut ws)? else {
                break;
            };
            match value["type"].as_str().unwrap_or("") {
                "obs_ack" | "keepalive" => {}
                "actions" => {
                    if value["session_id"] != sid {
                        return Err("Dexter actions target another session".into());
                    }
                    let read = integer(&value["read_frame_id"], 0, (1u64 << 53) - 1)?;
                    let first = integer(&value["first_frame_id"], 1, (1u64 << 53) - 1)?;
                    if first <= read {
                        return Err("Dexter actions precede the observation".into());
                    }
                    number(&value["inference_ms"], 0.0, 1_000_000.0)?;
                    let basis = requests
                        .remove(&read)
                        .ok_or("Dexter actions reference an unknown observation")?;
                    awaiting = false;
                    steps += 1;
                    let values = value["rows"]
                        .as_array()
                        .filter(|r| !r.is_empty() && r.len() <= 64)
                        .ok_or("Dexter actions need 1 to 64 rows")?;
                    let mut parsed = Vec::new();
                    for row in values {
                        let row = row
                            .as_array()
                            .filter(|r| r.len() == 5)
                            .ok_or("Dexter action row needs five values")?;
                        let mut fields = [0.0; 5];
                        for (i, item) in row.iter().enumerate() {
                            fields[i] = number(item, if i == 4 { -1.0 } else { 0.0 }, 1.0)?;
                        }
                        parsed.push(fields);
                    }
                    match value["step_status"].as_str() {
                        Some("complete") => ending = Some("done"),
                        Some("impossible") => ending = Some("impossible"),
                        Some("none") | None
                            if value["step_status"].is_null()
                                || value["step_status"].is_string() => {}
                        _ => return Err("Dexter returned an unknown step status".into()),
                    }
                    if ending.is_some() {
                        continue;
                    }
                    let gesture = classify(&parsed, lane.hold.is_some(), &play);
                    rows.extend(parsed);
                    if let Some(line) = lane.line(&gesture) {
                        if pending.is_some() {
                            return Err("Dexter sent another action before the current gesture was acknowledged".into());
                        }
                        let press = matches!(
                            gesture.kind,
                            "click" | "double" | "right" | "release" | "scroll"
                        );
                        if gesture.kind == "scroll" {
                            scrolls += 1;
                        } else if press {
                            presses += 1;
                        }
                        if presses > max_presses || scrolls > 10 {
                            break;
                        }
                        let (reply, receiver) = mpsc::sync_channel(1);
                        tx.send(Update::Command {
                            line: line.clone(),
                            frame: basis,
                            reply,
                        })
                        .map_err(|_| "pointer session closed")?;
                        lines.push(line);
                        pending = Some((receiver, press));
                    }
                }
                _ => return Err("unexpected Dexter message during pointer playback".into()),
            }
        }
        if presses > max_presses || scrolls > 10 {
            break "stopped";
        }
        if Instant::now() >= next {
            if let Some(row) = rows.pop_front() {
                state = [
                    row[0],
                    row[1],
                    f64::from(row[2] > play.button),
                    f64::from(row[3] > play.button),
                    if row[4].abs() >= play.scroll {
                        row[4]
                    } else {
                        0.0
                    },
                ];
            }
            let request = !awaiting
                && pending.is_none()
                && ending.is_none()
                && last_request
                    .is_none_or(|last| fid.saturating_sub(last) >= u64::from(play.stride));
            if request {
                requests.insert(fid, source.clone());
                while requests.len() > 8 {
                    requests.pop_first();
                }
                last_request = Some(fid);
                awaiting = true;
            }
            let cursor = lane.point(state[0], state[1]);
            if cache != (source.seq, cursor) {
                jpeg = encode(&image, capture, cursor)?;
                cache = (source.seq, cursor);
            }
            send(
                &mut ws,
                json!({"type":"obs","session_id":sid,"state":state,"frame_id":fid,"t":fid as f64/f64::from(play.hz),"request":request}),
                Some(&jpeg),
            )?;
            state[4] = 0.0;
            fid += 1;
            next = Instant::now() + Duration::from_secs_f64(1.0 / f64::from(play.hz));
        }
        flush(&mut ws)?;
        std::thread::sleep(Duration::from_millis(3));
    };
    let _ = send(
        &mut ws,
        json!({"type":"session_end","session_id":sid}),
        None,
    );
    let _ = ws.close(None);
    let _=tx.send(Update::Done(json!({"ok":matches!(status,"done"|"pressed"),"status":status,"steps":steps,"lines":lines,"dry_run":dry_run,"elapsed_ms":started.elapsed().as_millis()})));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn play() -> Play {
        Play {
            hz: 30,
            stride: 3,
            button: 0.5,
            scroll: 0.5,
            gain: 1.0,
        }
    }
    #[test]
    fn held_gestures_never_leave_a_mouse_button_down() {
        let mut lane = Lane {
            capture: Rect {
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
            cursor: (50, 50),
            hold: None,
        };
        assert!(
            lane.line(&Gesture {
                kind: "hold",
                x: 0.2,
                y: 0.3,
                ticks: 0
            })
            .is_none()
        );
        assert_eq!(
            lane.line(&Gesture {
                kind: "release",
                x: 0.7,
                y: 0.8,
                ticks: 0
            })
            .unwrap(),
            "drag 20 30 70 80"
        );
        assert!(lane.hold.is_none());
    }
    #[test]
    fn strict_gestures_and_scroll_bounds() {
        assert_eq!(
            classify(
                &[[0.1, 0.2, 1.0, 0.0, 0.0], [0.1, 0.2, 0.0, 0.0, 0.0]],
                false,
                &play()
            )
            .kind,
            "click"
        );
        assert_eq!(
            classify(
                &[[0.1, 0.2, 0.0, 0.0, 1.0]; 64],
                false,
                &Play {
                    gain: 100.0,
                    ..play()
                }
            )
            .ticks,
            500
        );
        assert!(Rect::read(&json!({"x":99,"y":0,"w":2,"h":1}), 100, 100).is_err());
    }
    #[test]
    fn pointer_endpoints_never_smuggle_credentials_or_remote_cleartext() {
        let mut config = Config::default();
        for invalid in [
            "dexter:ws://a:b@localhost:8770/ws",
            "dexter:ws://example.com/ws",
            "dexter:ws://127.0.0.1/ws?key=x",
        ] {
            config.pointer = invalid.into();
            assert!(url(&config).is_err());
        }
        config.pointer = "dexter:ws://127.0.0.1:8770/ws".into();
        assert!(url(&config).is_ok());
    }
}
