//! Streaming provider adapters. Network replies are data, never executable code.

use std::collections::BTreeMap;
use std::future::Future;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine;
use reqwest::blocking::Client as BlockingClient;
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use crate::Config;
use crate::config::{canonical_vendor, validate_url};

const MAX_RESPONSE: usize = 8 * 1024 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub role: String,
    pub text: String,
    pub images: Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Responses,
    Chat,
    Anthropic,
    Gemini,
    GeminiComputer,
}

struct Request {
    builder: RequestBuilder,
    protocol: Protocol,
    image_size: (u32, u32),
    secrets: Vec<String>,
}

pub(crate) fn http_client(config: &Config) -> Result<BlockingClient, String> {
    BlockingClient::builder()
        .timeout(Duration::from_secs(config.request_timeout_seconds))
        .connect_timeout(Duration::from_secs(config.request_timeout_seconds.min(20)))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Freefall/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "cannot initialize provider HTTP client".into())
}

pub(crate) fn async_http_client() -> Result<Client, String> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .connect_timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!("Freefall/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|_| "cannot initialize asynchronous provider HTTP client".to_owned())
        })
        .clone()
}

pub(crate) struct HttpTask(tokio::task::AbortHandle);

impl Drop for HttpTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn spawn_http(
    future: impl Future<Output = ()> + Send + 'static,
) -> Result<HttpTask, String> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    static SLOTS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    let runtime = RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|_| "cannot start provider HTTP runtime".to_owned())
        })
        .as_ref()
        .map_err(Clone::clone)?;
    let permit = SLOTS
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(8)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| "provider request limit reached".to_owned())?;
    let task = runtime.spawn(async move {
        let _permit = permit;
        future.await;
    });
    Ok(HttpTask(task.abort_handle()))
}

pub(crate) async fn async_bounded_bytes(
    mut response: reqwest::Response,
    maximum: usize,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|size| size > maximum as u64)
    {
        return Err("provider response exceeded its size limit".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "provider response read failed".to_owned())?
    {
        if bytes.len().saturating_add(chunk.len()) > maximum {
            return Err("provider response exceeded its size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn spec(config: &Config) -> Result<(&str, &str), String> {
    let (vendor, model) = config
        .provider
        .split_once(':')
        .unwrap_or((config.provider.as_str(), ""));
    if vendor.is_empty() || (model.is_empty() && !matches!(vendor, "fake" | "chatgpt" | "codex")) {
        return Err("provider must name vendor:model".into());
    }
    Ok((vendor, model))
}

pub fn provider_destination(config: &Config) -> Result<String, String> {
    let (vendor, _) = spec(config)?;
    if vendor == "fake" {
        return Ok("offline demo; no network".into());
    }
    if matches!(vendor, "chatgpt" | "codex") {
        return Ok("ChatGPT through your local Codex CLI".into());
    }
    let raw = config.base_url(vendor)?;
    let url = validate_url(&raw, config.allow_cleartext_base_url)?;
    Ok(url.origin().ascii_serialization())
}

pub fn complete(
    config: &Config,
    messages: &[Message],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<String, String> {
    config.validate()?;
    checked(cancel)?;
    if !config.planner_enabled {
        return Err("planner is disabled in configuration".into());
    }
    let (vendor, model) = spec(config)?;
    if vendor == "fake" {
        let result = match model {
            "demo" | "" => "say \"Freefall is running locally. This offline demo posts no input.\"\ndone \"Demo complete.\"\n".to_owned(),
            _ => return Err("unknown fake provider; use fake:demo".into()),
        };
        on_delta(&result);
        return Ok(result);
    }
    if matches!(vendor, "chatgpt" | "codex") {
        return crate::codex::complete(config, messages, cancel, on_delta);
    }
    if matches!(
        vendor,
        "openai-realtime"
            | "realtime"
            | "gemini-live"
            | "gemini-duplex"
            | "qwen"
            | "qwen-omni"
            | "dashscope"
    ) {
        return Err(format!(
            "{vendor} requires a realtime voice session; it cannot run as a text planner"
        ));
    }
    let mut low_reasoning = false;
    let mut drop_thinking = false;
    loop {
        checked(cancel)?;
        let request = build_request(config, messages, low_reasoning, drop_thinking)?;
        match stream_request(request, cancel, on_delta) {
            Err(StreamError {
                status: Some(400),
                reason,
                emitted: false,
            }) if vendor == "openrouter"
                && !low_reasoning
                && reason
                    .to_ascii_lowercase()
                    .contains("reasoning is mandatory") =>
            {
                low_reasoning = true;
            }
            Err(StreamError {
                status: Some(400),
                reason,
                emitted: false,
            }) if matches!(vendor, "gemini" | "google" | "gemini-computer-use")
                && !drop_thinking
                && (reason.to_ascii_lowercase().contains("think")
                    || reason
                        .to_ascii_lowercase()
                        .contains("request contains an invalid argument")) =>
            {
                drop_thinking = true;
            }
            result => return result.map_err(|e| e.reason),
        }
    }
}

/// Lists models advertised by the configured provider endpoint.
///
/// `codex` models come from the installed app-server (use `codex::diagnose`), not an HTTP
/// endpoint, so that vendor returns an explanatory error here.
pub fn list_models(config: &Config) -> Result<Vec<String>, String> {
    let vendor = canonical_vendor(
        config
            .provider
            .split(':')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(""),
    );
    if vendor.is_empty() {
        return Err("provider must name vendor:model".into());
    }
    if vendor == "fake" {
        return Ok(vec!["demo".into()]);
    }
    if vendor == "codex" {
        return Err(
            "Codex lists models through its installed app-server; use Check Codex instead.".into(),
        );
    }
    let settings = config.provider_settings(vendor)?;
    let base = config.base_url(vendor)?;
    let url = format!("{}/models", base.trim_end_matches('/'));
    let client = BlockingClient::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .user_agent(concat!("Freefall/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "cannot initialize provider HTTP client".to_owned())?;
    let mut request = client.get(url);
    if settings.require_key {
        let key = config
            .api_key(vendor)?
            .ok_or("model listing requires the configured provider credential")?;
        request = match vendor {
            "anthropic" => request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
            "gemini" => request.header("x-goog-api-key", key),
            _ => request.bearer_auth(key),
        };
    }
    let response = request
        .send()
        .map_err(|_| "model listing request failed".to_owned())?;
    if !response.status().is_success() {
        return Err(format!("model listing HTTP {}", response.status()));
    }
    let mut body = Vec::new();
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut body)
        .map_err(|_| "model listing read failed".to_owned())?;
    if body.len() > 16 * 1024 * 1024 {
        return Err("model listing exceeds 16 MiB".into());
    }
    let value: Value = serde_json::from_slice(&body).map_err(|_| "model listing was not JSON")?;
    let data = value["data"]
        .as_array()
        .or_else(|| value["models"].as_array())
        .ok_or("endpoint did not return a supported model list")?;
    let mut models = Vec::new();
    for model in data {
        let Some(raw) = model["id"].as_str().or_else(|| model["name"].as_str()) else {
            continue;
        };
        let id = raw.strip_prefix("models/").unwrap_or(raw);
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            continue;
        }
        models.push(format!("{vendor}:{id}"));
    }
    models.sort();
    models.dedup();
    Ok(models)
}

pub(crate) fn checked(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("request cancelled".into())
    } else {
        Ok(())
    }
}

pub(crate) fn mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

pub(crate) fn image_url(bytes: &[u8]) -> String {
    format!(
        "data:{};base64,{}",
        mime(bytes),
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

pub(crate) fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (w > 0 && h > 0 && w <= 65535 && h <= 65535).then_some((w, h));
    }
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut at = 2usize;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xff {
            return None;
        }
        while at < bytes.len() && bytes[at] == 0xff {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        if matches!(marker, 0xd8 | 0x01 | 0xd0..=0xd7) {
            continue;
        }
        if matches!(marker, 0xd9 | 0xda) {
            return None;
        }
        let length = u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize;
        if length < 2 || at.checked_add(length)? > bytes.len() {
            return None;
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) && length >= 7 {
            let h = u16::from_be_bytes(bytes[at + 3..at + 5].try_into().ok()?) as u32;
            let w = u16::from_be_bytes(bytes[at + 5..at + 7].try_into().ok()?) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
        at += length;
    }
    None
}

fn image_blocks(message: &Message, protocol: Protocol) -> Vec<Value> {
    message.images.iter().map(|image| {
        let data = base64::engine::general_purpose::STANDARD.encode(image);
        match protocol {
            Protocol::Responses => json!({"type":"input_image","image_url":image_url(image)}),
            Protocol::Anthropic => json!({"type":"image","source":{"type":"base64","media_type":mime(image),"data":data}}),
            Protocol::Gemini | Protocol::GeminiComputer => json!({"inlineData":{"mimeType":mime(image),"data":data}}),
            Protocol::Chat => json!({"type":"image_url","image_url":{"url":image_url(image)}}),
        }
    }).collect()
}

fn messages_for(messages: &[Message], protocol: Protocol) -> Vec<Value> {
    messages.iter().filter(|m| !matches!(protocol, Protocol::Anthropic | Protocol::Gemini | Protocol::GeminiComputer) || m.role != "system")
        .map(|m| {
            if matches!(protocol, Protocol::Gemini | Protocol::GeminiComputer) {
                let mut parts = image_blocks(m, protocol);
                if !m.text.is_empty() { parts.push(json!({"text":m.text})); }
                json!({"role": if m.role == "assistant" {"model"} else {"user"},"parts":parts})
            } else if protocol == Protocol::Anthropic {
                let mut blocks = image_blocks(m, protocol);
                if !m.text.is_empty() { blocks.push(json!({"type":"text","text":m.text})); }
                json!({"role":m.role,"content":blocks})
            } else if m.images.is_empty() {
                json!({"role":m.role,"content":m.text})
            } else {
                let mut blocks = image_blocks(m, protocol);
                if !m.text.is_empty() { blocks.push(json!({"type":if protocol == Protocol::Responses {"input_text"} else {"text"},"text":m.text})); }
                json!({"role":m.role,"content":blocks})
            }
        }).collect()
}

pub(crate) fn model_version(model: &str) -> (u32, u32) {
    let low = model.to_ascii_lowercase();
    let Some((_, name)) = low.split_once("gemini-") else {
        return (2, 0);
    };
    let first: String = name
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if first.is_empty() {
        return if name.chars().any(|c| c.is_ascii_digit()) {
            (2, 0)
        } else {
            (4, 0)
        };
    }
    let mut parts = first.split('.');
    (
        parts.next().and_then(|v| v.parse().ok()).unwrap_or(2),
        parts.next().and_then(|v| v.parse().ok()).unwrap_or(0),
    )
}

fn thinking(model: &str) -> Option<Value> {
    let low = model.to_ascii_lowercase();
    let (major, minor) = model_version(model);
    if major >= 4 {
        return if ["live", "image", "tts", "embedding", "decision"]
            .iter()
            .any(|s| low.contains(s))
        {
            None
        } else {
            Some(json!({"thinkingLevel":"low"}))
        };
    }
    if !low.contains("flash") {
        return None;
    }
    Some(if major < 3 {
        json!({"thinkingBudget":0})
    } else if minor >= 8 {
        json!({"thinkingLevel":"low"})
    } else {
        json!({"thinkingLevel":"minimal"})
    })
}

fn build_request(
    config: &Config,
    messages: &[Message],
    low_reasoning: bool,
    drop_thinking: bool,
) -> Result<Request, String> {
    let (vendor, model) = spec(config)?;
    let canonical = canonical_vendor(vendor);
    let protocol = match vendor {
        "openai" | "openai-responses" => Protocol::Responses,
        "anthropic" | "claude" => Protocol::Anthropic,
        "gemini" | "google" => Protocol::Gemini,
        "gemini-computer-use" => Protocol::GeminiComputer,
        _ => {
            config.provider_settings(canonical)?;
            Protocol::Chat
        }
    };
    let key = config.api_key(canonical)?;
    let base = config.base_url(canonical)?;
    let system = messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let image_size = messages
        .iter()
        .flat_map(|m| m.images.iter())
        .filter_map(|i| dimensions(i))
        .next_back()
        .unwrap_or((1000, 1000));
    let client = async_http_client()?;
    let (endpoint, payload) = match protocol {
        Protocol::Responses => (
            format!("{base}/responses"),
            json!({"model":model,"input":messages_for(messages,protocol),"stream":true,"store":false,"max_output_tokens":config.max_tokens,"temperature":config.temperature}),
        ),
        Protocol::Anthropic => {
            let mut payload = json!({"model":model,"max_tokens":config.max_tokens,"messages":messages_for(messages,protocol),"stream":true,"temperature":config.temperature});
            if !system.is_empty() {
                payload["system"] = json!(system);
            }
            (format!("{base}/messages"), payload)
        }
        Protocol::Gemini | Protocol::GeminiComputer => {
            let model = model.trim_start_matches("models/");
            if !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            {
                return Err("invalid Gemini model ID".into());
            }
            let think = if drop_thinking { None } else { thinking(model) };
            let mut generation = json!({"maxOutputTokens":config.max_tokens});
            let (major, minor) = model_version(model);
            if major < 4
                && !(major == 3 && minor >= 5 && model.to_ascii_lowercase().contains("flash"))
            {
                generation["temperature"] = json!(config.temperature);
            }
            if let Some(value) = think {
                generation["thinkingConfig"] = value;
            }
            let prepared = messages
                .iter()
                .map(|message| Message {
                    role: message.role.clone(),
                    text: message.text.clone(),
                    images: message
                        .images
                        .iter()
                        .map(|bytes| crate::frames::gemini(bytes, model).into_owned())
                        .collect(),
                })
                .collect::<Vec<_>>();
            let mut contents = messages_for(&prepared, protocol);
            if contents.is_empty() {
                contents.push(json!({"role":"user","parts":[{"text":"Inspect the screen and choose the next action."}]}));
            }
            let mut payload = json!({"contents":contents,"generationConfig":generation});
            if !system.is_empty() {
                payload["systemInstruction"] = json!({"parts":[{"text":system}]});
            }
            if protocol == Protocol::GeminiComputer {
                payload["tools"] = json!([{"computerUse":{"environment":"ENVIRONMENT_DESKTOP"}}]);
            }
            (
                format!("{base}/models/{model}:streamGenerateContent?alt=sse"),
                payload,
            )
        }
        Protocol::Chat => {
            let kimi = model
                .rsplit('/')
                .next()
                .unwrap_or(model)
                .to_ascii_lowercase()
                .starts_with("kimi-");
            let mut payload = json!({"model":model,"messages":messages_for(messages,protocol),"stream":true,"max_tokens":config.max_tokens,"temperature":if kimi {1.0} else {config.temperature},"stream_options":{"include_usage":true}});
            match vendor {
                "openrouter" => {
                    payload["reasoning"] = if low_reasoning {
                        json!({"effort":"low","exclude":true})
                    } else {
                        json!({"enabled":false})
                    };
                    payload["usage"] = json!({"include":true});
                }
                "deepseek" => payload["thinking"] = json!({"type":"disabled"}),
                "ollama" if !config.ollama_thinking => {
                    payload["reasoning_effort"] = json!("none");
                    payload["think"] = json!(false);
                }
                "openai-compatible" | "lmstudio" | "vllm"
                    if !config.reasoning_effort.is_empty() =>
                {
                    payload["reasoning_effort"] = json!(config.reasoning_effort)
                }
                _ => {}
            }
            (format!("{base}/chat/completions"), payload)
        }
    };
    let mut builder = client
        .post(endpoint)
        .timeout(Duration::from_secs(config.request_timeout_seconds))
        .json(&payload);
    let mut secrets = config.configured_secrets();
    if let Some(value) = &key {
        secrets.push(value.clone());
    }
    if let Some(key) = key {
        builder = match protocol {
            Protocol::Anthropic => builder.header("x-api-key", key),
            Protocol::Gemini | Protocol::GeminiComputer => builder.header("x-goog-api-key", key),
            _ => builder.bearer_auth(key),
        };
    }
    if protocol == Protocol::Anthropic {
        builder = builder.header("anthropic-version", "2023-06-01");
    }
    if vendor == "openrouter" {
        builder = builder.header("x-title", "Freefall");
    }
    Ok(Request {
        builder,
        protocol,
        image_size,
        secrets,
    })
}

struct StreamError {
    status: Option<u16>,
    reason: String,
    emitted: bool,
}

enum Packet {
    Data(String),
    End,
    Error(Option<u16>, String),
}

pub(crate) fn bounded_bytes(mut read: impl Read, max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    read.by_ref()
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| "provider response read failed".to_owned())?;
    if out.len() > max {
        return Err("provider response exceeded its size limit".into());
    }
    Ok(out)
}

async fn send_packet(tx: &SyncSender<Packet>, mut packet: Packet) -> bool {
    loop {
        match tx.try_send(packet) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(value)) => {
                packet = value;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }
}

async fn send_event(tx: &SyncSender<Packet>, event: &mut String) -> bool {
    if event.is_empty() {
        return true;
    }
    let packet = Packet::Data(std::mem::take(event));
    send_packet(tx, packet).await
}

fn sse_line(line: &[u8], event: &mut String) -> Result<bool, String> {
    let line = std::str::from_utf8(line)
        .map_err(|_| "provider sent invalid UTF-8".to_owned())?
        .trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return Ok(true);
    }
    if let Some(data) = line.strip_prefix("data:") {
        if !event.is_empty() {
            event.push('\n');
        }
        event.push_str(data.strip_prefix(' ').unwrap_or(data));
        if event.len() > MAX_RESPONSE {
            return Err("provider stream event exceeded its size limit".into());
        }
    }
    Ok(false)
}

async fn read_http(builder: RequestBuilder, tx: SyncSender<Packet>, secrets: Vec<String>) {
    let result: Result<(), (Option<u16>, String)> = async {
        let mut response = builder.send().await.map_err(|e| {
            (
                None,
                if e.is_timeout() {
                    "provider request timed out".into()
                } else if e.is_connect() {
                    "cannot connect to provider".into()
                } else {
                    "provider request failed".into()
                },
            )
        })?;
        let status = response.status();
        if !status.is_success() {
            let bytes = async_bounded_bytes(response, 64 * 1024)
                .await
                .unwrap_or_default();
            let mut detail = String::new();
            if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                && let Some(message) = value.pointer("/error/message").and_then(Value::as_str)
            {
                detail = message.into();
            }
            for key in &secrets {
                if !key.is_empty() {
                    detail = detail.replace(key, "[redacted]");
                }
            }
            detail = detail
                .chars()
                .filter(|c| !c.is_control())
                .take(240)
                .collect();
            return Err((
                Some(status.as_u16()),
                format!(
                    "HTTP {} from provider{}",
                    status.as_u16(),
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!(": {detail}")
                    }
                ),
            ));
        }
        let sse = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("text/event-stream"));
        if !sse {
            let body = async_bounded_bytes(response, MAX_RESPONSE)
                .await
                .map_err(|e| (None, e))?;
            let text = String::from_utf8(body)
                .map_err(|_| (None, "provider sent invalid UTF-8".into()))?;
            let _ = send_packet(&tx, Packet::Data(text)).await;
            return Ok(());
        }
        let mut line = Vec::new();
        let mut event = String::new();
        let mut total = 0usize;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| (None, "provider stream interrupted".to_owned()))?
        {
            total = total.saturating_add(chunk.len());
            if total > 64 * MAX_RESPONSE {
                return Err((None, "provider stream exceeded its size limit".into()));
            }
            for byte in chunk {
                line.push(byte);
                if line.len() > MAX_RESPONSE {
                    return Err((None, "provider stream line exceeded its size limit".into()));
                }
                if byte == b'\n' {
                    let flush = sse_line(&line, &mut event).map_err(|e| (None, e))?;
                    line.clear();
                    if flush && !send_event(&tx, &mut event).await {
                        return Ok(());
                    }
                }
            }
        }
        if !line.is_empty() {
            sse_line(&line, &mut event).map_err(|e| (None, e))?;
        }
        let _ = send_event(&tx, &mut event).await;
        Ok(())
    }
    .await;
    let packet = match result {
        Ok(()) => Packet::End,
        Err((status, reason)) => Packet::Error(status, reason),
    };
    let _ = send_packet(&tx, packet).await;
}

fn stream_request(
    request: Request,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<String, StreamError> {
    let (tx, rx) = mpsc::sync_channel(16);
    let protocol = request.protocol;
    let size = request.image_size;
    let _task = spawn_http(read_http(request.builder, tx, request.secrets)).map_err(|reason| {
        StreamError {
            status: None,
            reason,
            emitted: false,
        }
    })?;
    let mut output = String::new();
    let mut finished = false;
    let mut message: Option<Value> = None;
    let mut tool_calls: BTreeMap<u64, (String, String)> = BTreeMap::new();
    let fail = |reason: String, emitted: bool| StreamError {
        status: None,
        reason,
        emitted,
    };
    loop {
        checked(cancel).map_err(|e| fail(e, !output.is_empty()))?;
        let packet = match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(packet) => packet,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(fail(
                    "provider response worker stopped".into(),
                    !output.is_empty(),
                ));
            }
        };
        let raw = match packet {
            Packet::Error(status, reason) => {
                return Err(StreamError {
                    status,
                    reason,
                    emitted: !output.is_empty(),
                });
            }
            Packet::End => break,
            Packet::Data(raw) => raw,
        };
        if raw.trim() == "[DONE]" {
            finished = true;
            break;
        }
        let value: Value = serde_json::from_str(&raw)
            .map_err(|_| fail("provider sent invalid JSON".into(), !output.is_empty()))?;
        if value.get("error").is_some() {
            return Err(fail(
                "provider reported a stream error".into(),
                !output.is_empty(),
            ));
        }
        let mut deltas = Vec::new();
        match protocol {
            Protocol::Responses => match value["type"].as_str() {
                Some("response.output_text.delta") => {
                    let mut delta = value["delta"]
                        .as_str()
                        .ok_or_else(|| {
                            fail("provider text delta is not text".into(), !output.is_empty())
                        })?
                        .to_owned();
                    let part = value
                        .get("output_index")
                        .or_else(|| value.get("item_id"))
                        .cloned();
                    if !output.is_empty()
                        && !output.ends_with('\n')
                        && message.is_some()
                        && part.is_some()
                        && message != part
                    {
                        delta.insert(0, '\n');
                    }
                    message = part;
                    deltas.push(delta);
                }
                Some("response.completed") => {
                    if !value["response"].is_object() {
                        return Err(fail(
                            "provider completed event has no response".into(),
                            !output.is_empty(),
                        ));
                    }
                    finished = true;
                }
                Some(
                    "response.failed" | "response.incomplete" | "response.refusal.done" | "error",
                ) => {
                    return Err(fail(
                        "provider could not complete the response".into(),
                        !output.is_empty(),
                    ));
                }
                _ => {
                    if value["output"].is_array() {
                        for item in value["output"].as_array().into_iter().flatten() {
                            for content in item["content"].as_array().into_iter().flatten() {
                                if let Some(text) = content["text"].as_str() {
                                    deltas.push(text.into());
                                }
                            }
                        }
                        finished = value["status"] == "completed";
                    }
                }
            },
            Protocol::Anthropic => match value["type"].as_str() {
                Some("content_block_delta") if value["delta"]["type"] == "text_delta" => deltas
                    .push(
                        value["delta"]["text"]
                            .as_str()
                            .ok_or_else(|| {
                                fail(
                                    "Anthropic text delta is not text".into(),
                                    !output.is_empty(),
                                )
                            })?
                            .into(),
                    ),
                Some("message_stop") => finished = true,
                Some("message_delta") if value["delta"]["stop_reason"] == "max_tokens" => {
                    return Err(fail(
                        "Anthropic output reached max_tokens before completion".into(),
                        !output.is_empty(),
                    ));
                }
                _ => {
                    if let Some(content) = value["content"].as_array() {
                        for part in content {
                            if let Some(text) = part["text"].as_str() {
                                deltas.push(text.into());
                            }
                        }
                        finished = value["stop_reason"].is_string();
                    }
                }
            },
            Protocol::Chat => {
                for choice in value["choices"].as_array().into_iter().flatten() {
                    if let Some(text) = choice
                        .pointer("/delta/content")
                        .or_else(|| choice.pointer("/message/content"))
                        .and_then(Value::as_str)
                    {
                        deltas.push(text.into());
                    }
                    for call in choice
                        .pointer("/delta/tool_calls")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let slot = tool_calls
                            .entry(call["index"].as_u64().unwrap_or(0))
                            .or_default();
                        if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                            slot.0.push_str(name);
                        }
                        if let Some(args) =
                            call.pointer("/function/arguments").and_then(Value::as_str)
                        {
                            slot.1.push_str(args);
                        }
                    }
                    if choice["finish_reason"] == "length" {
                        return Err(fail(
                            "provider output reached max_tokens before completion".into(),
                            !output.is_empty(),
                        ));
                    }
                    if choice["finish_reason"].is_string() {
                        finished = true;
                    }
                }
            }
            Protocol::Gemini | Protocol::GeminiComputer => {
                for candidate in value["candidates"].as_array().into_iter().flatten() {
                    if candidate["finishReason"] == "MAX_TOKENS" {
                        return Err(fail(
                            "Gemini output reached its token limit".into(),
                            !output.is_empty(),
                        ));
                    }
                    for part in candidate
                        .pointer("/content/parts")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if part["thought"] == true {
                            continue;
                        }
                        if let Some(text) = part["text"].as_str() {
                            deltas.push(text.into());
                        }
                        if let Some(call) = part
                            .get("functionCall")
                            .or_else(|| part.get("function_call"))
                        {
                            if protocol != Protocol::GeminiComputer {
                                return Err(fail(
                                    "Gemini returned an unexpected function call".into(),
                                    !output.is_empty(),
                                ));
                            }
                            let name = call["name"].as_str().unwrap_or("");
                            let lines = crate::gemini_actions::to_lines(name, &call["args"], size)
                                .map_err(|e| fail(e, !output.is_empty()))?;
                            deltas.push(lines.join("\n") + "\n");
                        }
                    }
                    if candidate["finishReason"].is_string() {
                        finished = true;
                    }
                }
                if value["promptFeedback"]["blockReason"].is_string() {
                    return Err(fail(
                        "Gemini blocked the request".into(),
                        !output.is_empty(),
                    ));
                }
            }
        }
        for delta in deltas {
            if output.len().saturating_add(delta.len()) > MAX_OUTPUT {
                return Err(fail(
                    "provider output exceeded 4 MiB".into(),
                    !output.is_empty(),
                ));
            }
            checked(cancel).map_err(|e| fail(e, !output.is_empty()))?;
            output.push_str(&delta);
            on_delta(&delta);
        }
        if finished && matches!(protocol, Protocol::Responses | Protocol::Anthropic) {
            break;
        }
    }
    if !finished {
        return Err(fail(
            "provider stream ended before completion".into(),
            !output.is_empty(),
        ));
    }
    for (_, (name, args)) in tool_calls {
        let args: Value = serde_json::from_str(&args).map_err(|_| {
            fail(
                "tool call arguments are invalid JSON".into(),
                !output.is_empty(),
            )
        })?;
        let line = tool_line(&name, &args).map_err(|e| fail(e, !output.is_empty()))?;
        checked(cancel).map_err(|e| fail(e, !output.is_empty()))?;
        let delta = format!("\n{line}\n");
        output.push_str(&delta);
        on_delta(&delta);
    }
    if output.trim().is_empty() {
        return Err(fail(
            "provider completed without text commands".into(),
            false,
        ));
    }
    Ok(output)
}

fn tool_line(name: &str, args: &Value) -> Result<String, String> {
    let object = args.as_object().ok_or("tool arguments must be an object")?;
    if object.len() == 1
        && let Some(line) = object
            .get("line")
            .or_else(|| object.get("command"))
            .and_then(Value::as_str)
    {
        return Ok(line.trim().into());
    }
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return Err("invalid tool command name".into());
    }
    let order: &[&str] = match name {
        "click" | "double" | "move" => &["x", "y"],
        "drag" => &["x1", "y1", "x2", "y2"],
        "scroll" => &["x", "y", "dx", "dy"],
        "type" => &["text"],
        "press" => &["keys"],
        "wait" => &["ms"],
        "say" | "done" => &["text"],
        _ => return Err(format!("unsupported tool command {name}")),
    };
    let mut line = name.to_owned();
    for field in order {
        let value = object
            .get(*field)
            .ok_or_else(|| format!("tool {name} is missing {field}"))?;
        line.push(' ');
        if let Some(text) = value.as_str() {
            line.push_str(&serde_json::to_string(text).map_err(|_| "cannot quote tool text")?);
        } else if value.is_number() || value.is_boolean() {
            line.push_str(&value.to_string());
        } else {
            return Err("unsupported tool argument type".into());
        }
    }
    Ok(line)
}
