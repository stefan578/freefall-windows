//! Native WebSocket voice sessions. A single worker owns each socket;
//! bounded channels carry PCM, screen updates, and provider events.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
};
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, client::IntoClientRequest, stream::MaybeTlsStream};

use crate::{
    Config,
    providers::{checked, image_url, mime},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TranscriptIn {
        text: String,
        final_: bool,
    },
    TranscriptOut(String),
    AudioOut {
        pcm: Vec<u8>,
        rate: u32,
    },
    ToolCall {
        id: String,
        name: String,
        args: Value,
    },
    ToolCancel(Vec<String>),
    Activity(bool),
    Interrupted,
    TurnDone,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    OpenAI,
    Gemini,
    Interactions,
    Qwen,
}

enum Command {
    Send(Value),
    Close,
}

pub struct RealtimeSession {
    family: Family,
    sender: SyncSender<Command>,
    receiver: Receiver<Result<Value, String>>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    queued: VecDeque<Event>,
    transcript: String,
    images: VecDeque<String>,
    sequence: u64,
    last_frame: Option<Instant>,
    sent_audio: bool,
    text_turns: bool,
    transcript_sources: BTreeMap<String, String>,
    transcript_parts: BTreeMap<String, String>,
    tool_ids: BTreeSet<String>,
}

pub fn resample_pcm16(pcm: &[u8], from: u32, to: u32) -> Result<Vec<u8>, String> {
    if !(8000..=192000).contains(&from)
        || !(8000..=192000).contains(&to)
        || !pcm.len().is_multiple_of(2)
        || pcm.len() > 16 * 1024 * 1024
    {
        return Err("invalid PCM16 audio format or size".into());
    }
    if from == to {
        return Ok(pcm.to_vec());
    }
    let samples = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| i16::from_le_bytes([p[0], p[1]]))
        .collect::<Vec<_>>();
    let length = samples
        .len()
        .checked_mul(to as usize)
        .ok_or("audio size overflow")?
        / from as usize;
    let mut out = Vec::with_capacity(length * 2);
    for index in 0..length {
        let position = index as f64 * f64::from(from) / f64::from(to);
        let at = position.floor() as usize;
        let fraction = position - at as f64;
        let a = f64::from(samples.get(at).copied().unwrap_or(0));
        let b = f64::from(samples.get(at + 1).copied().unwrap_or(a as i16));
        let sample =
            (a + (b - a) * fraction).clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

fn session_setup(
    family: Family,
    model: &str,
    system: &str,
    tools: &[Tool],
    speak: bool,
    speech_pause_ms: u64,
) -> Value {
    let functions=tools.iter().map(|t|json!({"type":"function","name":t.name,"description":t.description,"parameters":t.parameters})).collect::<Vec<_>>();
    match family {
        Family::OpenAI => {
            json!({"type":"session.update","session":{"type":"realtime","instructions":system,"output_modalities":if speak{vec!["audio"]}else{vec!["text"]},"audio":{"input":{"format":{"type":"audio/pcm","rate":24000},"turn_detection":{"type":"server_vad","silence_duration_ms":speech_pause_ms,"create_response":true,"interrupt_response":true},"transcription":{"model":"gpt-4o-mini-transcribe"}}},"tools":functions,"tool_choice":"auto"}})
        }
        Family::Qwen => {
            json!({"type":"session.update","session":{"modalities":if speak{vec!["text","audio"]}else{vec!["text"]},"instructions":system,"input_audio_format":"pcm16","turn_detection":{"type":"server_vad","silence_duration_ms":speech_pause_ms},"input_audio_transcription":{"model":"gummy-realtime-v1"},"tools":functions}})
        }
        Family::Gemini => {
            let declarations=tools.iter().map(|t|json!({"name":t.name,"description":t.description,"parameters":t.parameters})).collect::<Vec<_>>();
            json!({"setup":{"model":format!("models/{}",model.trim_start_matches("models/")),"generationConfig":{"responseModalities":["AUDIO"],"mediaResolution":"MEDIA_RESOLUTION_LOW"},"systemInstruction":{"parts":[{"text":system}]},"tools":[{"functionDeclarations":declarations}],"inputAudioTranscription":{},"outputAudioTranscription":{},"realtimeInputConfig":{"activityHandling":"START_OF_ACTIVITY_INTERRUPTS","automaticActivityDetection":{"silenceDurationMs":speech_pause_ms}},"contextWindowCompression":{"slidingWindow":{}},"sessionResumption":{}}})
        }
        Family::Interactions => {
            json!({"event_type":"interaction.create","model":model.trim_start_matches("models/"),"store":false,"system_instruction":system,"tools":functions,"generation_config":{"audio_config":{"input_stream":"audio/pcm;rate=16000"},"thinking_level":"low"}})
        }
    }
}

fn connection(
    config: &Config,
    spec: &str,
) -> Result<(WebSocket<MaybeTlsStream<TcpStream>>, Family), String> {
    let (vendor, model) = spec
        .split_once(':')
        .ok_or("live provider must name vendor:model")?;
    if model.is_empty() {
        return Err("live provider needs a model".into());
    }
    let (family, key_vendor) = match vendor {
        "openai" | "openai-realtime" | "realtime" => (Family::OpenAI, "openai"),
        "gemini" | "gemini-live" => (Family::Gemini, "gemini"),
        "gemini-duplex" => (Family::Interactions, "gemini"),
        "qwen" | "qwen-omni" | "dashscope" => (Family::Qwen, "dashscope"),
        _ => return Err("unknown realtime provider".into()),
    };
    let key = config
        .api_key(key_vendor)?
        .ok_or_else(|| format!("no API key for realtime {key_vendor}"))?;
    let base = config.base_url(key_vendor)?;
    let mut url = reqwest::Url::parse(&base).map_err(|_| "invalid realtime base URL")?;
    let scheme = if url.scheme() == "http" { "ws" } else { "wss" };
    url.set_scheme(scheme)
        .map_err(|_| "invalid realtime URL scheme")?;
    if matches!(family, Family::Gemini | Family::Interactions) {
        let version = url
            .path_segments()
            .and_then(|mut p| p.find(|s| s.starts_with('v')))
            .unwrap_or("v1beta")
            .to_owned();
        url.set_path(&if family == Family::Interactions {
            format!("/{version}/interactions/live")
        } else {
            format!(
                "/ws/google.ai.generativelanguage.{version}.GenerativeService.BidiGenerateContent"
            )
        });
    } else {
        url.set_path(&format!("{}/realtime", url.path().trim_end_matches('/')));
        url.query_pairs_mut().append_pair("model", model);
    }
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| "invalid realtime WebSocket request")?;
    if matches!(family, Family::Gemini | Family::Interactions) {
        request.headers_mut().insert(
            "x-goog-api-key",
            key.parse().map_err(|_| "invalid Gemini API key")?,
        );
    } else {
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {key}")
                .parse()
                .map_err(|_| "invalid realtime API key")?,
        );
    }
    let host = url
        .host_str()
        .ok_or("realtime URL needs a host")?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or("realtime URL needs a port")?;
    let deadline = Instant::now() + Duration::from_secs(config.request_timeout_seconds.min(20));
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| "cannot resolve realtime host")?
        .collect::<Vec<_>>();
    let mut socket = None;
    for address in addresses {
        let time = deadline.saturating_duration_since(Instant::now());
        if time.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&address, time) {
            socket = Some(stream);
            break;
        }
    }
    let stream = socket.ok_or("cannot connect to realtime provider")?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .map_err(|_| "cannot configure realtime socket")?;
    stream
        .set_write_timeout(Some(Duration::from_secs(20)))
        .map_err(|_| "cannot configure realtime socket")?;
    let options = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(16 * 1024 * 1024))
        .max_frame_size(Some(16 * 1024 * 1024));
    let (mut ws, _) = tungstenite::client_tls_with_config(request, stream, Some(options), None)
        .map_err(|_| "realtime handshake failed; check the model and API key")?;
    let tcp = match ws.get_mut() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::Rustls(tls) => &mut tls.sock,
        _ => return Err("unsupported realtime TLS connector".into()),
    };
    tcp.set_read_timeout(None)
        .map_err(|_| "cannot configure realtime socket")?;
    tcp.set_write_timeout(None)
        .map_err(|_| "cannot configure realtime socket")?;
    tcp.set_nonblocking(true)
        .map_err(|_| "cannot configure realtime socket")?;
    Ok((ws, family))
}

fn emit(
    tx: &SyncSender<Result<Value, String>>,
    mut event: Result<Value, String>,
    stop: &AtomicBool,
) -> bool {
    loop {
        match tx.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(value)) => event = value,
        }
        if stop.load(Ordering::Acquire) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    mut ws: WebSocket<MaybeTlsStream<TcpStream>>,
    family: Family,
    setup: Value,
    config: Config,
    spec: String,
    commands: Receiver<Command>,
    events: SyncSender<Result<Value, String>>,
    stopped: Arc<AtomicBool>,
) {
    let mut pending = VecDeque::from([setup.clone()]);
    let mut setup_sent = false;
    let mut ready = false;
    let mut setup_deadline = Instant::now() + Duration::from_secs(30);
    let mut handle: Option<(String, Instant)> = None;
    let mut reconnect = false;
    let mut reconnects = 0u32;
    let mut last_audio = Instant::now();
    while !stopped.load(Ordering::Acquire) {
        if reconnect {
            let Some((resume, at)) = handle
                .as_ref()
                .filter(|(_, at)| at.elapsed() < Duration::from_secs(7200))
            else {
                emit(
                    &events,
                    Err("realtime session ended without a current resumption handle".into()),
                    &stopped,
                );
                return;
            };
            let _ = at;
            if reconnects >= 128 {
                emit(
                    &events,
                    Err("realtime resumption limit reached".into()),
                    &stopped,
                );
                return;
            }
            let mut resumed_setup = setup.clone();
            if family == Family::Interactions {
                resumed_setup = json!({"event_type":"interaction.connect","id":resume});
            } else {
                resumed_setup["setup"]["sessionResumption"] = json!({"handle":resume});
            }
            let _ = ws.close(None);
            match connection(&config, &spec) {
                Ok((socket, _)) => ws = socket,
                Err(error) => {
                    emit(
                        &events,
                        Err(format!("realtime resumption failed: {error}")),
                        &stopped,
                    );
                    return;
                }
            }
            pending.push_front(resumed_setup);
            setup_sent = false;
            ready = false;
            reconnect = false;
            reconnects += 1;
            setup_deadline = Instant::now() + Duration::from_secs(30);
        }
        if !ready && Instant::now() > setup_deadline {
            emit(
                &events,
                Err("realtime provider did not acknowledge setup".into()),
                &stopped,
            );
            return;
        }
        while pending.len() < 64 {
            match commands.try_recv() {
                Ok(Command::Send(value)) => pending.push_back(value),
                Ok(Command::Close) | Err(TryRecvError::Disconnected) => {
                    if family == Family::Interactions {
                        let _ = ws.send(Message::Text(
                            json!({"event_type":"interaction.complete"})
                                .to_string()
                                .into(),
                        ));
                    }
                    let _ = ws.close(None);
                    return;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if family == Family::Interactions
            && ready
            && last_audio.elapsed() >= Duration::from_millis(100)
            && pending.len() < 64
        {
            pending.push_back(json!({"event_type":"input.audio.append","data":base64::engine::general_purpose::STANDARD.encode([0u8;3200])}));
        }
        while ready || !setup_sent {
            let Some(value) = pending.pop_front() else {
                break;
            };
            setup_sent = true;
            if value["event_type"] == "input.audio.append" {
                last_audio = Instant::now();
            }
            match ws.send(Message::Text(value.to_string().into())) {
                Ok(()) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    emit(&events, Err("realtime send failed".into()), &stopped);
                    return;
                }
            }
        }
        if let Err(error) = ws.flush()
            && !matches!(error,tungstenite::Error::Io(ref e)if e.kind()==ErrorKind::WouldBlock)
        {
            emit(&events, Err("realtime flush failed".into()), &stopped);
            return;
        }
        let mut received = false;
        for _ in 0..32 {
            let value = match ws.read() {
                Ok(Message::Text(text)) => serde_json::from_str::<Value>(&text)
                    .map_err(|_| "realtime provider sent invalid JSON".to_owned()),
                Ok(Message::Binary(bytes)) => serde_json::from_slice::<Value>(&bytes)
                    .map_err(|_| "realtime provider sent invalid JSON".to_owned()),
                Ok(Message::Close(_))
                | Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    if matches!(family, Family::Gemini | Family::Interactions) && handle.is_some() {
                        reconnect = true;
                        break;
                    }
                    emit(&events, Ok(json!({"_closed":true})), &stopped);
                    return;
                }
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    if matches!(family, Family::Gemini | Family::Interactions) && handle.is_some() {
                        reconnect = true;
                        break;
                    }
                    emit(&events, Err("realtime connection failed".into()), &stopped);
                    return;
                }
            };
            received = true;
            let value = match value {
                Ok(value) => value,
                Err(error) => {
                    emit(&events, Err(error), &stopped);
                    return;
                }
            };
            let batch = value
                .get("events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![value]);
            if batch.len() > 1024 {
                emit(
                    &events,
                    Err("realtime event batch exceeds limit".into()),
                    &stopped,
                );
                return;
            }
            for value in batch {
                ready |= value.get("setupComplete").is_some()
                    || value.get("setup_complete").is_some()
                    || value["type"] == "session.updated"
                    || matches!(
                        value["event_type"].as_str(),
                        Some("interaction.created" | "interaction.connected")
                    );
                if family == Family::Interactions {
                    if let Some(id) = value["interaction_id"]
                        .as_str()
                        .filter(|id| !id.is_empty() && id.len() <= 8192)
                    {
                        handle = Some((id.to_owned(), Instant::now()));
                    }
                    if value["event_type"] == "interaction.requires_reconnection" {
                        reconnect = true;
                        continue;
                    }
                    if matches!(
                        value["event_type"].as_str(),
                        Some(
                            "interaction.completed"
                                | "interaction.cancelled"
                                | "interaction.canceled"
                        )
                    ) {
                        handle = None;
                    }
                }
                if family == Family::Gemini {
                    if let Some(resumption) = value
                        .get("sessionResumptionUpdate")
                        .or_else(|| value.get("session_resumption_update"))
                    {
                        if resumption["resumable"] == false {
                            handle = None;
                        } else if let Some(id) = resumption["newHandle"]
                            .as_str()
                            .or_else(|| resumption["new_handle"].as_str())
                            .filter(|s| !s.is_empty() && s.len() <= 8192)
                        {
                            handle = Some((id.to_owned(), Instant::now()));
                        }
                    }
                    if value
                        .get("goAway")
                        .or_else(|| value.get("go_away"))
                        .is_some()
                    {
                        reconnect = true;
                        continue;
                    }
                }
                if !emit(&events, Ok(value), &stopped) {
                    return;
                }
            }
            if reconnect {
                break;
            }
        }
        if !received && !reconnect {
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    if family == Family::Interactions {
        let _ = ws.send(Message::Text(
            json!({"event_type":"interaction.complete"})
                .to_string()
                .into(),
        ));
    }
    let _ = ws.close(None);
}

impl RealtimeSession {
    pub fn connect(
        config: &Config,
        spec: &str,
        system: &str,
        tools: &[Tool],
        speak: bool,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        checked(cancel)?;
        let (ws, family) = connection(config, spec)?;
        checked(cancel)?;
        let model = spec.split_once(':').map(|(_, m)| m).unwrap_or("");
        let mut setup = session_setup(
            family,
            model,
            system,
            tools,
            speak,
            config.end_of_speech_pause_ms,
        );
        if family == Family::Interactions && !config.reasoning_effort.is_empty() {
            setup["generation_config"]["thinking_level"] = json!(config.reasoning_effort);
        }
        let worker_config = config.clone();
        let worker_spec = spec.to_owned();
        let (sender, commands) = mpsc::sync_channel(64);
        let (events, receiver) = mpsc::sync_channel(64);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let worker = std::thread::Builder::new()
            .name("realtime-provider".into())
            .spawn(move || {
                worker_loop(
                    ws,
                    family,
                    setup,
                    worker_config,
                    worker_spec,
                    commands,
                    events,
                    stopped,
                )
            })
            .map_err(|_| "cannot start realtime worker")?;
        Ok(Self {
            family,
            sender,
            receiver,
            stop,
            worker: Some(worker),
            queued: VecDeque::new(),
            transcript: String::new(),
            images: VecDeque::new(),
            sequence: 0,
            last_frame: None,
            sent_audio: false,
            text_turns: family != Family::Interactions || model.starts_with("gemini-live-1"),
            transcript_sources: BTreeMap::new(),
            transcript_parts: BTreeMap::new(),
            tool_ids: BTreeSet::new(),
        })
    }
    fn send(&self, value: Value) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("realtime session is closed".into());
        }
        match self.sender.try_send(Command::Send(value)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                Err("realtime input queue is full; session is backpressured".into())
            }
            Err(TrySendError::Disconnected(_)) => Err("realtime session stopped".into()),
        }
    }
    pub fn send_audio(&mut self, pcm: &[u8], rate: u32) -> Result<(), String> {
        if pcm.is_empty() {
            return Ok(());
        }
        if pcm.len() > rate as usize * 2 {
            return Err("send realtime audio in chunks of at most one second".into());
        }
        let rate_out = if self.family == Family::OpenAI {
            24000
        } else {
            16000
        };
        let audio = resample_pcm16(pcm, rate, rate_out)?;
        self.sent_audio = true;
        let data = base64::engine::general_purpose::STANDARD.encode(audio);
        self.send(match self.family{Family::Gemini=>json!({"realtimeInput":{"audio":{"mimeType":format!("audio/pcm;rate={rate_out}"),"data":data}}}),Family::Interactions=>json!({"event_type":"input.audio.append","data":data}),_=>json!({"type":"input_audio_buffer.append","audio":data})})
    }
    pub fn send_frame(&mut self, jpeg: &[u8]) -> Result<(), String> {
        if jpeg.len() > 8 * 1024 * 1024 {
            return Err("realtime frame exceeds 8 MiB".into());
        }
        let interval = if self.family == Family::OpenAI {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(1)
        };
        if self.last_frame.is_some_and(|at| at.elapsed() < interval) {
            return Ok(());
        }
        self.last_frame = Some(Instant::now());
        match self.family{
            Family::Interactions=>{let jpeg=crate::frames::fit(jpeg,1280)?;self.send(json!({"event_type":"input.video.append","stream_id":"screen","mime_type":mime(&jpeg),"data":base64::engine::general_purpose::STANDARD.encode(&jpeg)}))},
            Family::Gemini=>self.send(json!({"realtimeInput":{"video":{"mimeType":mime(jpeg),"data":base64::engine::general_purpose::STANDARD.encode(jpeg)}}})),
            Family::Qwen=>{if !self.sent_audio{return Ok(());}self.send(json!({"type":"input_image_buffer.append","image":base64::engine::general_purpose::STANDARD.encode(jpeg)}))},
            Family::OpenAI=>{
                self.sequence+=1;let id=format!("img_{:08}",self.sequence);
                self.send(json!({"type":"conversation.item.create","item":{"id":id,"type":"message","role":"user","content":[{"type":"input_image","image_url":image_url(jpeg)}]}}))?;
                self.images.push_back(id);while self.images.len()>2{if let Some(id)=self.images.pop_front(){self.send(json!({"type":"conversation.item.delete","item_id":id}))?;}}Ok(())
            }
        }
    }
    pub fn end_audio(&mut self) -> Result<(), String> {
        if self.family == Family::Interactions {
            return self.send_audio(&[0; 3200], 16000);
        }
        if self.family == Family::Gemini {
            return self.send(json!({"realtimeInput":{"audioStreamEnd":true}}));
        }
        // Server VAD owns commit and response.create. Trailing silence ends
        // the utterance without double-committing an already empty buffer.
        let rate = if self.family == Family::OpenAI {
            24000
        } else {
            16000
        };
        self.send_audio(&vec![0; rate as usize], rate)
    }
    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        if text.len() > 65536 {
            return Err("realtime text exceeds 64 KiB".into());
        }
        if self.family == Family::Gemini {
            return self.send(json!({"realtimeInput":{"text":text}}));
        }
        if self.family == Family::Interactions {
            if !self.text_turns {
                return Err(
                    "Gemini duplex accepts continuous voice; this model has no text turns".into(),
                );
            }
            return self
                .send(json!({"event_type":"input","content":[{"type":"text","text":text}]}));
        }
        self.send(json!({"type":"conversation.item.create","item":{"type":"message","role":"user","content":[{"type":"input_text","text":text}]}}))?;
        self.send(json!({"type":"response.create"}))
    }
    pub fn send_tool_result(
        &mut self,
        call_id: &str,
        name: &str,
        result: Value,
    ) -> Result<(), String> {
        if self.family == Family::Gemini {
            return self.send(json!({"toolResponse":{"functionResponses":[{"id":call_id,"name":name,"response":result}]}}));
        }
        if self.family == Family::Interactions {
            return self.send(json!({"event_type":"function_result","call_id":call_id,"name":name,"result":result,"is_error":result["ok"]==false}));
        }
        let cancelled = result["cancelled"] == true;
        self.send(json!({"type":"conversation.item.create","item":{"type":"function_call_output","call_id":call_id,"output":result.to_string()}}))?;
        if !cancelled {
            self.send(json!({"type":"response.create"}))?;
        }
        Ok(())
    }
    pub fn interrupt(&mut self) -> Result<(), String> {
        self.queued.clear();
        self.transcript.clear();
        if self.family == Family::Interactions {
            return Ok(());
        }
        self.send(if self.family == Family::Gemini {
            json!({"clientContent":{"turns":[],"turnComplete":false}})
        } else {
            json!({"type":"response.cancel"})
        })
    }
    pub fn recv(
        &mut self,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<Option<Event>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            checked(cancel)?;
            if let Some(event) = self.queued.pop_front() {
                return Ok(Some(event));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            match self
                .receiver
                .recv_timeout(remaining.min(Duration::from_millis(40)))
            {
                Ok(value) => {
                    let value = value?;
                    self.decode(&value)?;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(Some(Event::Closed)),
            }
        }
    }
    fn decode(&mut self, value: &Value) -> Result<(), String> {
        if value["_closed"] == true {
            self.queued.push_back(Event::Closed);
            return Ok(());
        }
        if value.get("error").is_some() || value["type"] == "error" {
            return Err("realtime provider reported an error; check the model and API key".into());
        }
        if self.family == Family::Interactions {
            return self.decode_interactions(value);
        }
        if self.family == Family::Gemini {
            if value.get("goAway").is_some() {
                return Err("Gemini requested session rotation; reconnect the live session".into());
            }
            if let Some(calls) = value
                .pointer("/toolCall/functionCalls")
                .and_then(Value::as_array)
            {
                for call in calls {
                    self.tool_call(
                        call["id"].as_str().unwrap_or(""),
                        call["name"].as_str().unwrap_or(""),
                        call["args"].clone(),
                    )?;
                }
            }
            if let Some(ids) = value
                .pointer("/toolCallCancellation/ids")
                .and_then(Value::as_array)
            {
                self.queued.push_back(Event::ToolCancel(
                    ids.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                ));
            }
            if let Some(kind) = value.pointer("/voiceActivity/type").and_then(Value::as_str) {
                let active = kind == "ACTIVITY_START";
                if active {
                    self.transcript.clear();
                }
                self.queued.push_back(Event::Activity(active));
            }
            if let Some(content) = value.get("serverContent") {
                if let Some(tx) = content.get("inputTranscription") {
                    let text = tx["text"].as_str().unwrap_or("");
                    self.transcript.push_str(text);
                    if tx["finished"] == true {
                        self.queued.push_back(Event::TranscriptIn {
                            text: std::mem::take(&mut self.transcript),
                            final_: true,
                        });
                    } else if !text.is_empty() {
                        self.queued.push_back(Event::TranscriptIn {
                            text: text.into(),
                            final_: false,
                        });
                    }
                }
                let interrupted = content["interrupted"] == true;
                if interrupted {
                    self.queued.push_back(Event::Interrupted);
                }
                for part in content
                    .pointer("/modelTurn/parts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if part["thought"] == true {
                        continue;
                    }
                    if let Some(data) = part.pointer("/inlineData/data").and_then(Value::as_str) {
                        let pcm = base64::engine::general_purpose::STANDARD
                            .decode(data)
                            .map_err(|_| "invalid realtime audio base64")?;
                        self.queued.push_back(Event::AudioOut { pcm, rate: 24000 });
                    }
                    if !interrupted && let Some(text) = part["text"].as_str() {
                        self.queued.push_back(Event::TranscriptOut(text.into()));
                    }
                }
                if !interrupted
                    && let Some(text) = content
                        .pointer("/outputTranscription/text")
                        .and_then(Value::as_str)
                {
                    self.queued.push_back(Event::TranscriptOut(text.into()));
                }
                if content["turnComplete"] == true {
                    self.queued.push_back(Event::TurnDone);
                }
            }
        } else {
            match value["type"].as_str().unwrap_or("") {
                "response.output_text.delta" | "response.output_audio_transcript.delta" => {
                    if let Some(text) = value["delta"].as_str() {
                        self.queued.push_back(Event::TranscriptOut(text.into()));
                    }
                }
                "response.output_audio.delta" | "response.audio.delta" => {
                    let pcm = base64::engine::general_purpose::STANDARD
                        .decode(value["delta"].as_str().unwrap_or(""))
                        .map_err(|_| "invalid realtime audio base64")?;
                    self.queued.push_back(Event::AudioOut { pcm, rate: 24000 });
                }
                "conversation.item.input_audio_transcription.delta" => {
                    self.queued.push_back(Event::TranscriptIn {
                        text: value["delta"].as_str().unwrap_or("").into(),
                        final_: false,
                    })
                }
                "conversation.item.input_audio_transcription.completed" => {
                    self.queued.push_back(Event::TranscriptIn {
                        text: value["transcript"].as_str().unwrap_or("").into(),
                        final_: true,
                    })
                }
                "conversation.item.input_audio_transcription.failed" => return Err(
                    "realtime input transcription failed; no action can be attributed to speech"
                        .into(),
                ),
                "input_audio_buffer.speech_started" => self.queued.push_back(Event::Activity(true)),
                "input_audio_buffer.speech_stopped" => {
                    self.queued.push_back(Event::Activity(false))
                }
                "response.output_item.done" | "response.function_call_arguments.done" => {
                    let item = if value["type"] == "response.output_item.done" {
                        let item = &value["item"];
                        if item["type"] != "function_call" || item["status"] != "completed" {
                            return Ok(());
                        }
                        item
                    } else {
                        if self.family != Family::Qwen {
                            return Ok(());
                        }
                        value
                    };
                    let args = serde_json::from_str(item["arguments"].as_str().unwrap_or("{}"))
                        .map_err(|_| "invalid realtime tool arguments")?;
                    self.tool_call(
                        item["call_id"].as_str().unwrap_or(""),
                        item["name"].as_str().unwrap_or(""),
                        args,
                    )?;
                }
                "response.done" => {
                    if value["response"]["status"] == "cancelled" {
                        self.queued.push_back(Event::Interrupted);
                    }
                    self.queued.push_back(Event::TurnDone);
                }
                _ => {}
            }
        }
        if self.queued.len() > 1024 {
            return Err("realtime event queue exceeded its limit".into());
        }
        Ok(())
    }
    pub fn full_duplex(&self) -> bool {
        self.family == Family::Interactions && !self.text_turns
    }
    pub fn accepts_text(&self) -> bool {
        self.text_turns
    }
    fn tool_call(&mut self, id: &str, name: &str, args: Value) -> Result<(), String> {
        if id.is_empty()
            || id.len() > 8192
            || name.is_empty()
            || name.len() > 256
            || !args.is_object()
        {
            return Err("realtime provider sent an invalid tool call".into());
        }
        if self.tool_ids.contains(id) {
            return Ok(());
        }
        if self.tool_ids.len() >= 8192 {
            return Err("realtime tool ID limit reached".into());
        }
        self.tool_ids.insert(id.to_owned());
        self.queued.push_back(Event::ToolCall {
            id: id.into(),
            name: name.into(),
            args,
        });
        Ok(())
    }
    fn decode_interactions(&mut self, value: &Value) -> Result<(), String> {
        match value["event_type"].as_str().unwrap_or("") {
            "output.audio.append" => {
                if let Some(data) = value["data"].as_str() {
                    let pcm = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .map_err(|_| "invalid Interactions audio base64")?;
                    if !pcm.len().is_multiple_of(2) {
                        return Err("Interactions audio has a partial PCM16 sample".into());
                    }
                    self.queued.push_back(Event::AudioOut { pcm, rate: 24000 });
                }
            }
            "function_call" => {
                let args = if let Some(raw) = value["arguments"].as_str() {
                    serde_json::from_str(raw)
                        .map_err(|_| "invalid Interactions function arguments")?
                } else {
                    value.get("arguments").cloned().unwrap_or(json!({}))
                };
                self.tool_call(
                    value["call_id"]
                        .as_str()
                        .or_else(|| value["id"].as_str())
                        .unwrap_or(""),
                    value["name"].as_str().unwrap_or(""),
                    args,
                )?;
            }
            "step.start" => {
                let step = &value["step"];
                if step["type"] == "function_call" {
                    let args = if let Some(raw) = step["arguments"].as_str() {
                        serde_json::from_str(raw)
                            .map_err(|_| "invalid Interactions function arguments")?
                    } else {
                        step.get("arguments").cloned().unwrap_or(json!({}))
                    };
                    self.tool_call(
                        step["id"].as_str().unwrap_or(""),
                        step["name"].as_str().unwrap_or(""),
                        args,
                    )?;
                }
            }
            "output.transcript.start" => {
                if self.transcript_sources.len() >= 128 {
                    return Err("too many active Interactions transcripts".into());
                }
                let id = value["transcript_id"].as_str().unwrap_or("");
                let source = value["source"].as_str().unwrap_or("");
                self.transcript_sources.insert(id.into(), source.into());
                if source == "user" {
                    self.transcript_parts.insert(id.into(), String::new());
                    if self.full_duplex() {
                        self.queued.push_back(Event::Interrupted);
                    }
                    self.queued.push_back(Event::Activity(true));
                }
            }
            "output.transcript.delta" => {
                if value["transcription_type"] == "interim" {
                    return Ok(());
                }
                let id = value["transcript_id"].as_str().unwrap_or("");
                let source = value["source"]
                    .as_str()
                    .or_else(|| self.transcript_sources.get(id).map(String::as_str))
                    .unwrap_or("");
                let text = value["text"].as_str().unwrap_or("");
                if !text.is_empty() {
                    if source == "user" {
                        let previous = self.transcript_parts.entry(id.into()).or_default();
                        if previous.len() + text.len() > 1_048_576 {
                            return Err("Interactions transcript exceeds size limit".into());
                        }
                        previous.push_str(text);
                        self.queued.push_back(Event::TranscriptIn {
                            text: text.into(),
                            final_: false,
                        });
                    } else {
                        self.queued.push_back(Event::TranscriptOut(text.into()));
                    }
                }
            }
            "output.transcript.stop" => {
                let id = value["transcript_id"].as_str().unwrap_or("");
                let source = self
                    .transcript_sources
                    .remove(id)
                    .or_else(|| value["source"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                if source == "user" {
                    let text = self.transcript_parts.remove(id).unwrap_or_default();
                    if !text.is_empty() {
                        self.queued
                            .push_back(Event::TranscriptIn { text, final_: true });
                    }
                    self.queued.push_back(Event::Activity(false));
                } else {
                    self.queued.push_back(Event::TurnDone);
                }
            }
            "output.interrupted" => self.queued.push_back(Event::Interrupted),
            "interaction.completed" | "interaction.cancelled" | "interaction.canceled" => {
                self.queued.push_back(Event::Closed)
            }
            "error" => {
                return Err(
                    "Gemini Interactions reported an error; check model access and API key".into(),
                );
            }
            _ => {}
        }
        if self.queued.len() > 1024 {
            return Err("Interactions event queue exceeded its limit".into());
        }
        Ok(())
    }
    pub fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.sender.try_send(Command::Close);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for RealtimeSession {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn format_and_resampling_are_bounded() {
        assert_eq!(
            resample_pcm16(&[0, 0, 100, 0, 200, 0], 24000, 16000).unwrap(),
            [0, 0, 150, 0]
        );
        assert!(resample_pcm16(&[0], 24000, 16000).is_err());
        let setup = session_setup(Family::OpenAI, "fixture", "instructions", &[], false, 700);
        assert_eq!(setup["session"]["audio"]["input"]["format"]["rate"], 24000);
        assert_eq!(setup["session"]["output_modalities"], json!(["text"]));
        assert_eq!(
            setup["session"]["audio"]["input"]["turn_detection"]["silence_duration_ms"],
            700
        );
        let setup = session_setup(Family::Gemini, "fixture", "instructions", &[], false, 700);
        assert_eq!(setup["setup"]["model"], "models/fixture");
        assert_eq!(
            setup["setup"]["realtimeInputConfig"]["automaticActivityDetection"]["silenceDurationMs"],
            700
        );
        let setup = session_setup(Family::Qwen, "fixture", "instructions", &[], false, 900);
        assert_eq!(
            setup["session"]["turn_detection"]["silence_duration_ms"],
            900
        );
    }
}
