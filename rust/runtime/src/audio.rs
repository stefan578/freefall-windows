//! Bounded PCM16 mono transcription. Provider keys never enter files or logs.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use base64::Engine;
use reqwest::blocking::multipart::{Form, Part};
use serde_json::{Value, json};

use crate::Config;
use crate::providers::{bounded_bytes, checked, http_client};

pub fn pcm_to_wav(pcm: &[u8], rate: u32) -> Result<Vec<u8>, String> {
    if !(8000..=192000).contains(&rate)
        || !pcm.len().is_multiple_of(2)
        || pcm.len() > rate as usize * 2 * 120
    {
        return Err(
            "audio must be whole PCM16 samples, mono, 8..192 kHz, at most 120 seconds".into(),
        );
    }
    let size = u32::try_from(pcm.len()).map_err(|_| "audio is too large")?;
    let mut wav = Vec::with_capacity(pcm.len() + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(size + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(pcm);
    Ok(wav)
}

pub fn transcribe(
    config: &Config,
    pcm: &[u8],
    rate: u32,
    cancel: &AtomicBool,
) -> Result<String, String> {
    checked(cancel)?;
    let (vendor, model) = config
        .stt
        .split_once(':')
        .unwrap_or((config.stt.as_str(), ""));
    if vendor == "fake" {
        return Ok(model.into());
    }
    if matches!(vendor, "off" | "none") {
        return Err("speech-to-text is off; select a speech model in Settings".into());
    }
    if matches!(vendor, "parakeet" | "canary" | "whisper") {
        return crate::local_speech::transcribe(config, pcm, rate, cancel);
    }
    let wav = if vendor == "whisper-local" {
        pcm_to_wav(&crate::realtime::resample_pcm16(pcm, rate, 16000)?, 16000)?
    } else {
        pcm_to_wav(pcm, rate)?
    };
    if pcm.is_empty() {
        return Ok(String::new());
    }
    let base = if vendor == "whisper-local" && !config.stt_local_url.is_empty() {
        crate::config::validate_url(&config.stt_local_url, false)?
            .as_str()
            .trim_end_matches('/')
            .to_owned()
    } else {
        config.base_url(vendor)?
    };
    let key = if vendor == "whisper-local" {
        None
    } else {
        config.api_key(vendor)?
    };
    if vendor == "whisper-local" {
        let url = reqwest::Url::parse(&base).map_err(|_| "invalid local Whisper URL")?;
        let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
        if !host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
        {
            return Err("whisper-local must use a loopback server".into());
        }
    }
    let client = if vendor == "whisper-local" {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(config.request_timeout_seconds))
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| "cannot initialize local speech HTTP client")?
    } else {
        http_client(config)?
    };
    let mut request = match vendor {
        "gemini" | "google" => {
            let model = if model.is_empty() {
                "gemini-3.5-flash-lite"
            } else {
                model.trim_start_matches("models/")
            };
            if !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            {
                return Err("invalid Gemini STT model".into());
            }
            let mut prompt="Transcribe this audio verbatim. Return only the spoken words, or an empty string if there is no speech.".to_owned();
            if !config.stt_language.trim().is_empty() {
                prompt = format!("The speaker uses {}. {prompt}", config.stt_language);
            }
            client.post(format!("{base}/models/{model}:generateContent")).json(&json!({"contents":[{"role":"user","parts":[{"inlineData":{"mimeType":"audio/wav","data":base64::engine::general_purpose::STANDARD.encode(&wav)}},{"text":prompt}]}],"generationConfig":{"maxOutputTokens":2048}}))
        }
        "deepgram" => {
            let mut url = reqwest::Url::parse(&format!("{base}/listen"))
                .map_err(|_| "invalid Deepgram URL")?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("model", if model.is_empty() { "nova-3" } else { model });
                pairs.append_pair("smart_format", "true");
                if !config.stt_language.is_empty() {
                    pairs.append_pair("language", &config.stt_language);
                }
            }
            client
                .post(url)
                .header("content-type", "audio/wav")
                .body(wav)
        }
        "deepseek" => client
            .post(format!("{}/v1/tools/asr", base.trim_end_matches("/v1")))
            .multipart(
                Form::new().part(
                    "file",
                    Part::bytes(wav)
                        .file_name("audio.wav")
                        .mime_str("audio/wav")
                        .map_err(|_| "cannot encode WAV upload")?,
                ),
            ),
        "openai" | "groq" | "openai-compatible" | "whisper-local" => {
            let model = if model.is_empty() && vendor == "whisper-local" {
                "whisper-1"
            } else {
                model
            };
            if model.is_empty() {
                return Err("speech-to-text spec must name a model".into());
            }
            let mut form = Form::new()
                .text("model", model.to_owned())
                .text("response_format", "json")
                .part(
                    "file",
                    Part::bytes(wav)
                        .file_name("audio.wav")
                        .mime_str("audio/wav")
                        .map_err(|_| "cannot encode WAV upload")?,
                );
            if !config.stt_language.is_empty() {
                form = form.text("language", config.stt_language.clone());
            }
            client
                .post(format!("{base}/audio/transcriptions"))
                .multipart(form)
        }
        _ => return Err(format!("unknown speech-to-text vendor {vendor}")),
    };
    if let Some(key) = key {
        request = match vendor {
            "gemini" | "google" => request.header("x-goog-api-key", key),
            "deepgram" => request.header("authorization", format!("Token {key}")),
            _ => request.bearer_auth(key),
        };
    }
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("speech-http".into())
        .spawn(move || {
            let result = (|| {
                let response = request.send().map_err(|e| {
                    if e.is_timeout() {
                        "speech request timed out".to_owned()
                    } else {
                        "speech request failed".into()
                    }
                })?;
                if !response.status().is_success() {
                    return Err(format!("speech HTTP {}", response.status().as_u16()));
                }
                let data = bounded_bytes(response, 2 * 1024 * 1024)?;
                serde_json::from_slice::<Value>(&data)
                    .map_err(|_| "speech service returned invalid JSON".into())
            })();
            let _ = tx.send(result);
        })
        .map_err(|_| "cannot start speech request worker")?;
    let value = loop {
        checked(cancel)?;
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(result) => break result?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("speech worker stopped".into()),
        }
    };
    let text = match vendor {
        "gemini" | "google" => {
            let candidate = value["candidates"]
                .as_array()
                .and_then(|a| a.first())
                .ok_or("Gemini returned no transcript")?;
            if candidate["finishReason"] == "MAX_TOKENS" {
                return Err("Gemini transcript reached its output limit".into());
            }
            candidate
                .pointer("/content/parts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|p| p["thought"] != true)
                .filter_map(|p| p["text"].as_str())
                .collect::<String>()
        }
        "deepgram" => value
            .pointer("/results/channels/0/alternatives/0/transcript")
            .and_then(Value::as_str)
            .ok_or("Deepgram returned no transcript")?
            .into(),
        _ => value["text"]
            .as_str()
            .or_else(|| value["transcript"].as_str())
            .ok_or("speech service returned no transcript text")?
            .into(),
    };
    checked(cancel)?;
    Ok(text.trim().to_owned())
}
