//! Native CPU inference for the original Parakeet, Canary, and Whisper ONNX exports.
//! Decoder contracts follow onnx-asr 0.13.0; no Python runtime is involved.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::Duration;

use ort::environment::Environment;
use ort::logging::LogLevel;
use ort::session::{RunOptions, Session, SessionInputValue};
use ort::value::{DynValue, Tensor, ValueType};
use serde_json::Value;

use crate::Config;
use crate::providers::checked;

const NEMO128: &[u8] = include_bytes!("../assets/speech/nemo128.onnx");
const WHISPER80: &[u8] = include_bytes!("../assets/speech/whisper80.onnx");
const WHISPER128: &[u8] = include_bytes!("../assets/speech/whisper128.onnx");
static MODEL: OnceLock<Mutex<Option<Loaded>>> = OnceLock::new();

struct Loaded {
    spec: String,
    folder: PathBuf,
    _environment: Environment,
    preprocessor: Session,
    encoder: Session,
    decoder: Session,
    settings: Value,
    vocab: BTreeMap<i64, String>,
    tokens: BTreeMap<String, i64>,
}

fn ort_error(error: ort::Error) -> String {
    format!("on-device speech: {error}")
}
fn floats(shape: Vec<i64>, data: Vec<f32>) -> Result<DynValue, String> {
    Tensor::from_array((shape, data))
        .map(|v| v.into_dyn())
        .map_err(ort_error)
}
fn integers(shape: Vec<i64>, data: Vec<i64>) -> Result<DynValue, String> {
    Tensor::from_array((shape, data))
        .map(|v| v.into_dyn())
        .map_err(ort_error)
}
fn boolean(value: bool) -> Result<DynValue, String> {
    Tensor::from_array(([1], vec![value]))
        .map(|v| v.into_dyn())
        .map_err(ort_error)
}

fn run(
    session: &mut Session,
    input: Vec<(&str, SessionInputValue<'_>)>,
    options: &RunOptions,
) -> Result<BTreeMap<String, DynValue>, String> {
    session
        .run_with_options(input, options)
        .map(|outputs| {
            outputs
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect()
        })
        .map_err(ort_error)
}
fn output(outputs: &mut BTreeMap<String, DynValue>, name: &str) -> Result<DynValue, String> {
    outputs
        .remove(name)
        .ok_or_else(|| format!("speech model did not return {name}"))
}
fn float_data(value: &DynValue) -> Result<(Vec<i64>, &[f32]), String> {
    let (shape, data) = value.try_extract_tensor::<f32>().map_err(ort_error)?;
    if !data.iter().all(|f| f.is_finite()) {
        return Err("speech model returned non-finite values".into());
    }
    Ok((shape.to_vec(), data))
}
fn shape(value: &DynValue) -> Result<Vec<i64>, String> {
    match value.dtype() {
        ValueType::Tensor { shape, .. } => Ok(shape.to_vec()),
        _ => Err("speech model returned a non-tensor".into()),
    }
}
fn input_shape(session: &Session, name: &str) -> Result<Vec<i64>, String> {
    match session
        .inputs()
        .iter()
        .find(|i| i.name() == name)
        .map(|i| i.dtype())
    {
        Some(ValueType::Tensor { shape, .. }) => Ok(shape.to_vec()),
        _ => Err(format!("speech model has no tensor input {name}")),
    }
}
fn fixed_dimension(shape: &[i64], index: usize) -> Result<i64, String> {
    shape
        .get(index)
        .copied()
        .filter(|d| *d > 0 && *d <= 65536)
        .ok_or_else(|| "speech model has invalid static dimensions".into())
}
fn zero_float(shape: Vec<i64>) -> Result<DynValue, String> {
    let count = shape
        .iter()
        .try_fold(1usize, |n, &d| {
            usize::try_from(d).ok().and_then(|d| n.checked_mul(d))
        })
        .filter(|n| *n <= 64 * 1024 * 1024)
        .ok_or("speech state exceeds memory limit")?;
    floats(shape, vec![0.0; count])
}
fn argmax(values: &[f32]) -> Result<usize, String> {
    if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
        return Err("speech model returned invalid logits".into());
    }
    // NumPy argmax chooses the first equal maximum.
    Ok(values
        .iter()
        .enumerate()
        .fold(
            (0, values[0]),
            |best, (i, &v)| if v > best.1 { (i, v) } else { best },
        )
        .0)
}
fn next_token(logits: &DynValue) -> Result<i64, String> {
    let (shape, data) = float_data(logits)?;
    let width = *shape
        .last()
        .filter(|n| **n > 0)
        .ok_or("speech logits have invalid shape")? as usize;
    if data.len() < width {
        return Err("speech logits are truncated".into());
    }
    Ok(argmax(&data[data.len() - width..])? as i64)
}

fn session(env: &Environment, path: &Path) -> Result<Session, String> {
    Session::builder(env)
        .map_err(ort_error)?
        .with_intra_threads(std::thread::available_parallelism().map_or(1, |n| n.get().min(4)))
        .map_err(|e| ort_error(e.into()))?
        .with_log_level(LogLevel::Error)
        .map_err(|e| ort_error(e.into()))?
        .commit_from_file(path)
        .map_err(ort_error)
}
fn preprocessing_session(env: &Environment, bytes: &[u8]) -> Result<Session, String> {
    Session::builder(env)
        .map_err(ort_error)?
        .with_intra_threads(1)
        .map_err(|e| ort_error(e.into()))?
        .with_log_level(LogLevel::Error)
        .map_err(|e| ort_error(e.into()))?
        .commit_from_memory(bytes)
        .map_err(ort_error)
}

impl Loaded {
    fn load(spec: &str, cancel: &AtomicBool) -> Result<Self, String> {
        let folder = crate::speech_models::verify_model(spec, cancel)?;
        let settings: Value = serde_json::from_slice(
            &std::fs::read(folder.join("config.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("invalid speech-model configuration: {e}"))?;
        let whisper = spec.starts_with("whisper:");
        let mut tokens = BTreeMap::new();
        let mut vocab = BTreeMap::new();
        if whisper {
            for file in ["vocab.json", "added_tokens.json"] {
                let data: BTreeMap<String, i64> = serde_json::from_slice(
                    &std::fs::read(folder.join(file)).map_err(|e| e.to_string())?,
                )
                .map_err(|e| format!("invalid speech vocabulary: {e}"))?;
                tokens.extend(data);
            }
            vocab.extend(tokens.iter().map(|(token, id)| (*id, token.clone())));
        } else {
            let text =
                std::fs::read_to_string(folder.join("vocab.txt")).map_err(|e| e.to_string())?;
            vocab = nemo_vocab(&text)?;
            tokens.extend(vocab.iter().map(|(id, token)| (token.clone(), *id)));
        }
        if tokens.is_empty() || tokens.len() > 100000 || tokens.values().any(|id| *id < 0) {
            return Err("invalid speech vocabulary size or IDs".into());
        }
        let environment = ort::init()
            .with_name("Freefall speech")
            .with_telemetry(false)
            .build()
            .map_err(ort_error)?;
        let bins = settings[if whisper {
            "num_mel_bins"
        } else {
            "features_size"
        }]
        .as_u64()
        .unwrap_or(80);
        let preprocessor = preprocessing_session(
            &environment,
            match (whisper, bins) {
                (false, 128) => NEMO128,
                (true, 80) => WHISPER80,
                (true, 128) => WHISPER128,
                _ => return Err(format!("unsupported speech feature count {bins}")),
            },
        )?;
        checked(cancel)?;
        let (encoder, decoder) = match spec {
            "parakeet:v3" => (
                session(&environment, &folder.join("encoder-model.int8.onnx"))?,
                session(&environment, &folder.join("decoder_joint-model.int8.onnx"))?,
            ),
            "canary:180m-flash" => (
                session(&environment, &folder.join("encoder-model.mix.onnx"))?,
                session(&environment, &folder.join("decoder-model.mix.onnx"))?,
            ),
            "whisper:small" | "whisper:turbo" => (
                session(&environment, &folder.join("encoder_model_quantized.onnx"))?,
                session(
                    &environment,
                    &folder.join("decoder_model_merged_quantized.onnx"),
                )?,
            ),
            _ => return Err("unsupported native speech model".into()),
        };
        checked(cancel)?;
        Ok(Self {
            spec: spec.into(),
            folder,
            _environment: environment,
            preprocessor,
            encoder,
            decoder,
            settings,
            vocab,
            tokens,
        })
    }

    fn token(&self, text: &str) -> Result<i64, String> {
        self.tokens
            .get(text)
            .copied()
            .ok_or_else(|| format!("speech vocabulary is missing {text}"))
    }

    fn features(
        &mut self,
        wave: &[f32],
        options: &RunOptions,
    ) -> Result<(DynValue, DynValue), String> {
        let samples = floats(vec![1, wave.len() as i64], wave.to_vec())?;
        let lengths = integers(vec![1], vec![wave.len() as i64])?;
        let mut out = run(
            &mut self.preprocessor,
            vec![
                ("waveforms", samples.into()),
                ("waveforms_lens", lengths.into()),
            ],
            options,
        )?;
        Ok((
            output(&mut out, "features")?,
            output(&mut out, "features_lens")?,
        ))
    }

    fn recognize(
        &mut self,
        wave: &[f32],
        language: &str,
        cancel: &AtomicBool,
        options: &RunOptions,
    ) -> Result<String, String> {
        if self.spec.starts_with("whisper:") {
            let mut parts = Vec::new();
            for chunk in wave.chunks(16000 * 30) {
                checked(cancel)?;
                parts.push(self.whisper(chunk, language, cancel, options)?);
            }
            return Ok(parts
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" "));
        }
        let (features, length) = self.features(wave, options)?;
        checked(cancel)?;
        let mut enc = run(
            &mut self.encoder,
            vec![("audio_signal", features.into()), ("length", length.into())],
            options,
        )?;
        if self.spec.starts_with("parakeet:") {
            self.parakeet(&mut enc, cancel, options)
        } else {
            self.canary(&mut enc, language, cancel, options)
        }
    }

    fn parakeet(
        &mut self,
        enc: &mut BTreeMap<String, DynValue>,
        cancel: &AtomicBool,
        options: &RunOptions,
    ) -> Result<String, String> {
        let encoded = output(enc, "outputs")?;
        let (shape, features) = float_data(&encoded)?;
        if shape.len() != 3 || shape[0] != 1 || shape[1] <= 0 || shape[2] <= 0 {
            return Err("Parakeet encoder shape mismatch".into());
        }
        let width = shape[1] as usize;
        let frames = shape[2] as usize;
        let lengths = output(enc, "encoded_lengths")?;
        let (_, lengths) = lengths.try_extract_tensor::<i64>().map_err(ort_error)?;
        let length = usize::try_from(*lengths.first().ok_or("Parakeet omitted encoded length")?)
            .map_err(|_| "Parakeet encoded length is negative")?;
        if length > frames || frames > 50000 || features.len() != width * frames {
            return Err("Parakeet encoder length mismatch".into());
        }
        let one = input_shape(&self.decoder, "input_states_1")?;
        let two = input_shape(&self.decoder, "input_states_2")?;
        let mut state1 = zero_float(vec![
            fixed_dimension(&one, 0)?,
            1,
            fixed_dimension(&one, 2)?,
        ])?;
        let mut state2 = zero_float(vec![
            fixed_dimension(&two, 0)?,
            1,
            fixed_dimension(&two, 2)?,
        ])?;
        let blank = self.token("<blk>")?;
        let vocab_size = self.vocab.len();
        let per_step = self.settings["max_tokens_per_step"]
            .as_u64()
            .unwrap_or(10)
            .clamp(1, 100) as usize;
        let mut tokens = Vec::new();
        let mut frame = 0;
        let mut emitted = 0;
        while frame < length {
            checked(cancel)?;
            if tokens.len() > 16000 {
                return Err("Parakeet output exceeded token limit".into());
            }
            let slice = (0..width)
                .map(|channel| features[channel * frames + frame])
                .collect();
            let encoding = floats(vec![1, width as i64, 1], slice)?;
            let target = integers(vec![1, 1], vec![tokens.last().copied().unwrap_or(blank)])?;
            let target_length = integers(vec![1], vec![1])?;
            let mut result = run(
                &mut self.decoder,
                vec![
                    ("encoder_outputs", encoding.into()),
                    ("targets", target.into()),
                    ("target_length", target_length.into()),
                    ("input_states_1", (&state1).into()),
                    ("input_states_2", (&state2).into()),
                ],
                options,
            )?;
            let logits = output(&mut result, "outputs")?;
            let (_, logits) = float_data(&logits)?;
            if logits.len() <= vocab_size {
                return Err("Parakeet duration logits are missing".into());
            }
            let token = argmax(&logits[..vocab_size])? as i64;
            let step = argmax(&logits[vocab_size..])?;
            if token != blank {
                tokens.push(token);
                emitted += 1;
                state1 = output(&mut result, "output_states_1")?;
                state2 = output(&mut result, "output_states_2")?;
            }
            if step > 0 {
                frame += step;
                emitted = 0;
            } else if token == blank || emitted == per_step {
                frame += 1;
                emitted = 0;
            }
        }
        self.decode_nemo(&tokens, false)
    }

    fn canary(
        &mut self,
        enc: &mut BTreeMap<String, DynValue>,
        language: &str,
        cancel: &AtomicBool,
        options: &RunOptions,
    ) -> Result<String, String> {
        let embeddings = output(enc, "encoder_embeddings")?;
        let mask = output(enc, "encoder_mask")?;
        let language = canary_language(language);
        let language_token = self.token(&format!("<|{language}|>"))?;
        let mut tokens = vec![
            self.token(" ")?,
            self.token("<|startofcontext|>")?,
            self.token("<|startoftranscript|>")?,
            self.token("<|emo:undefined|>")?,
            language_token,
            language_token,
            self.token("<|pnc|>")?,
            self.token("<|noitn|>")?,
            self.token("<|notimestamp|>")?,
            self.token("<|nodiarize|>")?,
        ];
        let prefix = tokens.len();
        let eos = self.token("<|endoftext|>")?;
        let dims = input_shape(&self.decoder, "decoder_mems")?;
        let mut memory = zero_float(vec![
            fixed_dimension(&dims, 0)?,
            1,
            0,
            fixed_dimension(&dims, 3)?,
        ])?;
        let maximum = self.settings["max_sequence_length"]
            .as_u64()
            .unwrap_or(1024)
            .clamp(prefix as u64 + 1, 4096) as usize;
        while tokens.len() < maximum {
            checked(cancel)?;
            let ids = if tokens.len() == prefix {
                tokens.clone()
            } else {
                vec![*tokens.last().ok_or("empty Canary prompt")?]
            };
            let ids = integers(vec![1, ids.len() as i64], ids)?;
            let mut result = run(
                &mut self.decoder,
                vec![
                    ("input_ids", ids.into()),
                    ("encoder_embeddings", (&embeddings).into()),
                    ("encoder_mask", (&mask).into()),
                    ("decoder_mems", (&memory).into()),
                ],
                options,
            )?;
            let next = next_token(&output(&mut result, "logits")?)?;
            if next == eos {
                break;
            }
            tokens.push(next);
            memory = output(&mut result, "decoder_hidden_states")?;
        }
        self.decode_nemo(&tokens[prefix..], true)
    }

    fn decode_nemo(&self, tokens: &[i64], skip_special: bool) -> Result<String, String> {
        let mut text = String::new();
        for token in tokens {
            let piece = self
                .vocab
                .get(token)
                .ok_or("speech model emitted unknown token")?;
            if !skip_special || !piece.starts_with("<|") {
                text.push_str(piece);
            }
        }
        Ok(text.trim().to_owned())
    }

    fn whisper(
        &mut self,
        wave: &[f32],
        language: &str,
        cancel: &AtomicBool,
        options: &RunOptions,
    ) -> Result<String, String> {
        let (features, _) = self.features(wave, options)?;
        let mut encoded = run(
            &mut self.encoder,
            vec![("input_features", features.into())],
            options,
        )?;
        let encoded = output(&mut encoded, "last_hidden_state")?;
        let bos = self.token("<|startoftranscript|>")?;
        let normalized = normalize_language(language);
        let language_id = match self
            .tokens
            .get(&format!("<|{normalized}|>"))
            .copied()
            .filter(|_| (2..=3).contains(&normalized.len()))
        {
            Some(id) => id,
            None => {
                let detected = self.whisper_decoding(&encoded, vec![bos], 3, cancel, options)?;
                *detected
                    .get(1)
                    .ok_or("Whisper language detection returned no token")?
            }
        };
        let tokens = self.whisper_decoding(
            &encoded,
            vec![
                bos,
                language_id,
                self.token("<|transcribe|>")?,
                self.token("<|notimestamps|>")?,
            ],
            448,
            cancel,
            options,
        )?;
        decode_whisper_tokens(&tokens, &self.vocab)
    }

    fn whisper_decoding(
        &mut self,
        encoding: &DynValue,
        mut tokens: Vec<i64>,
        maximum: usize,
        cancel: &AtomicBool,
        options: &RunOptions,
    ) -> Result<Vec<i64>, String> {
        let mut cache = BTreeMap::<String, DynValue>::new();
        for input in self
            .decoder
            .inputs()
            .iter()
            .filter(|i| i.name().starts_with("past_key_values."))
        {
            let ValueType::Tensor { shape, .. } = input.dtype() else {
                return Err("Whisper cache is not a tensor".into());
            };
            cache.insert(
                input.name().to_owned(),
                zero_float(vec![
                    0,
                    fixed_dimension(shape, 1)?,
                    0,
                    fixed_dimension(shape, 3)?,
                ])?,
            );
        }
        let eos = self.token("<|endoftext|>")?;
        let mut use_cache = false;
        while tokens.len() < maximum {
            checked(cancel)?;
            let input_tokens = if use_cache {
                vec![*tokens.last().ok_or("empty Whisper prompt")?]
            } else {
                tokens.clone()
            };
            let ids = integers(vec![1, input_tokens.len() as i64], input_tokens)?;
            let branch = boolean(use_cache)?;
            let mut input = vec![
                ("input_ids", ids.into()),
                ("encoder_hidden_states", encoding.into()),
            ];
            if !cache.is_empty() {
                input.push(("use_cache_branch", branch.into()));
                for (name, value) in &cache {
                    input.push((name.as_str(), value.into()));
                }
            }
            let mut result = run(&mut self.decoder, input, options)?;
            let next = next_token(&output(&mut result, "logits")?)?;
            let mut updated = BTreeMap::new();
            for (name, previous) in cache {
                let next = output(
                    &mut result,
                    &name.replacen("past_key_values.", "present.", 1),
                )?;
                let active = shape(&next)?.first().copied().unwrap_or(0) > 0;
                updated.insert(name, if active { next } else { previous });
            }
            cache = updated;
            use_cache = !cache.is_empty();
            tokens.push(next);
            if next == eos {
                break;
            }
        }
        Ok(tokens)
    }
}

fn normalize_language(language: &str) -> String {
    language
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}
fn nemo_vocab(text: &str) -> Result<BTreeMap<i64, String>, String> {
    let mut vocab = BTreeMap::new();
    for line in text.lines() {
        let (token, id) = line
            .rsplit_once(' ')
            .ok_or("invalid NeMo vocabulary line")?;
        let id = id
            .parse::<i64>()
            .map_err(|_| "invalid NeMo vocabulary token ID")?;
        if id < 0 || vocab.insert(id, token.replace('▁', " ")).is_some() {
            return Err("duplicate or negative speech vocabulary ID".into());
        }
    }
    Ok(vocab)
}
fn canary_language(hint: &str) -> String {
    for language in std::iter::once(hint.to_owned()).chain(
        ["FREEFALL_SPEECH_LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok()),
    ) {
        let normalized = normalize_language(&language);
        if ["en", "de", "es", "fr"].contains(&normalized.as_str()) {
            return normalized;
        }
    }
    "en".into()
}

fn decode_whisper_tokens(tokens: &[i64], vocab: &BTreeMap<i64, String>) -> Result<String, String> {
    let mut decoder = BTreeMap::<char, u8>::new();
    let allowed: Vec<u8> = (b'!'..=b'~')
        .chain(0xa1..=0xac)
        .chain(0xae..=0xff)
        .collect();
    let mut extra = 256u32;
    for byte in 0..=255u8 {
        let code = if allowed.contains(&byte) {
            byte as u32
        } else {
            let code = extra;
            extra += 1;
            code
        };
        decoder.insert(
            char::from_u32(code).ok_or("invalid Whisper byte map")?,
            byte,
        );
    }
    let mut bytes = Vec::new();
    for id in tokens {
        let token = vocab.get(id).ok_or("Whisper emitted unknown token")?;
        if token.starts_with("<|") {
            continue;
        }
        for ch in token.chars() {
            bytes.push(
                *decoder
                    .get(&ch)
                    .ok_or("Whisper token contains an invalid encoded byte")?,
            );
        }
    }
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

struct SignalOnDrop<'a>(&'a AtomicBool);
impl Drop for SignalOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub fn transcribe(
    config: &Config,
    pcm: &[u8],
    rate: u32,
    cancel: &AtomicBool,
) -> Result<String, String> {
    checked(cancel)?;
    crate::audio::pcm_to_wav(pcm, rate)?;
    crate::speech_models::model(&config.stt)?;
    let samples: Vec<f32> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.0)
        .collect();
    let wave = if rate == 16000 {
        samples
    } else {
        let count = samples.len() * 16000 / rate as usize;
        (0..count)
            .map(|i| {
                let at = i as f64 * rate as f64 / 16000.0;
                let left = (at.floor() as usize).min(samples.len().saturating_sub(1));
                let right = (left + 1).min(samples.len().saturating_sub(1));
                samples[left] + (samples[right] - samples[left]) * (at - left as f64) as f32
            })
            .collect()
    };
    if wave.len() < 1600 {
        return Ok(String::new());
    }
    let mutex = MODEL.get_or_init(|| Mutex::new(None));
    let mut cached = loop {
        checked(cancel)?;
        match mutex.try_lock() {
            Ok(v) => break v,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
            Err(TryLockError::Poisoned(_)) => return Err("speech-model lock was poisoned".into()),
        }
    };
    let folder =
        crate::speech_models::models_root().join(crate::speech_models::model(&config.stt)?.folder);
    if cached
        .as_ref()
        .is_none_or(|m| m.spec != config.stt || m.folder != folder)
    {
        *cached = None;
        *cached = Some(Loaded::load(&config.stt, cancel)?);
    }
    let loaded = cached.as_mut().ok_or("speech model failed to load")?;
    let options = RunOptions::new().map_err(ort_error)?;
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::Acquire) {
                if cancel.load(Ordering::Acquire) {
                    let _ = options.terminate();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let _finished = SignalOnDrop(&finished);
        let result = loaded.recognize(&wave, &config.stt_language, cancel, &options);
        checked(cancel)?;
        result
    })
}

pub(crate) fn unload(spec: &str) -> Result<(), String> {
    let Some(cache) = MODEL.get() else {
        return Ok(());
    };
    let mut loaded = cache
        .try_lock()
        .map_err(|_| "speech model is currently transcribing")?;
    if loaded.as_ref().is_some_and(|m| m.spec == spec) {
        *loaded = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canary_vocabulary_preserves_same_text_under_distinct_ids() {
        let vocab = nemo_vocab("▁ 1\na 2\na 3\n").unwrap();
        assert_eq!(vocab.len(), 3);
        assert_eq!(vocab[&2], "a");
        assert_eq!(vocab[&3], "a");
        assert!(nemo_vocab("a 1\nb 1").is_err());
    }
    #[test]
    fn equal_logits_choose_first() {
        assert_eq!(argmax(&[1.0, 1.0, -1.0]).unwrap(), 0);
        assert!(argmax(&[f32::NAN]).is_err());
    }
    #[test]
    fn whisper_byte_decoder_preserves_utf8_and_skips_specials() {
        let vocab = BTreeMap::from([(1, "ĠcafÃ©".into()), (2, "<|endoftext|>".into())]);
        assert_eq!(decode_whisper_tokens(&[1, 2], &vocab).unwrap(), "café");
    }
    #[test]
    fn embedded_preprocessors_run_native_onnx() {
        let environment = ort::init().with_telemetry(false).build().unwrap();
        for (bytes, bins, frames) in [
            (NEMO128, 128, 101),
            (WHISPER80, 80, 3000),
            (WHISPER128, 128, 3000),
        ] {
            let mut prep = preprocessing_session(&environment, bytes).unwrap();
            let options = RunOptions::new().unwrap();
            let input = floats(vec![1, 16000], vec![0.0; 16000]).unwrap();
            let length = integers(vec![1], vec![16000]).unwrap();
            let mut result = run(
                &mut prep,
                vec![
                    ("waveforms", input.into()),
                    ("waveforms_lens", length.into()),
                ],
                &options,
            )
            .unwrap();
            let features = output(&mut result, "features").unwrap();
            let (shape, data) = float_data(&features).unwrap();
            assert_eq!(shape, vec![1, bins, frames]);
            assert_eq!(data.len(), (bins * frames) as usize);
        }
    }
}
