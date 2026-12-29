use std::collections::VecDeque;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};

const MAX_SECONDS: usize = 120;
pub const SPEECH_RATE: u32 = 16_000;

pub struct Recording {
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    error: Arc<Mutex<Option<String>>>,
    rate: u32,
}

impl Recording {
    pub fn start() -> Result<Self, String> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("no microphone is available")?;
        let supported = device
            .default_input_config()
            .map_err(|e| format!("cannot open microphone: {e}"))?;
        let rate = supported.sample_rate();
        let channels = supported.channels() as usize;
        if !(8_000..=384_000).contains(&rate) || channels == 0 || channels > 32 {
            return Err("microphone reported an invalid sample format".into());
        }
        let samples = Arc::new(Mutex::new(Vec::new()));
        let error = Arc::new(Mutex::new(None));
        let config: cpal::StreamConfig = supported.into();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => {
                build::<f32>(&device, config, channels, rate, &samples, &error)
            }
            cpal::SampleFormat::I16 => {
                build::<i16>(&device, config, channels, rate, &samples, &error)
            }
            cpal::SampleFormat::U16 => {
                build::<u16>(&device, config, channels, rate, &samples, &error)
            }
            cpal::SampleFormat::I32 => {
                build::<i32>(&device, config, channels, rate, &samples, &error)
            }
            cpal::SampleFormat::F64 => {
                build::<f64>(&device, config, channels, rate, &samples, &error)
            }
            format => return Err(format!("microphone format {format} is unsupported")),
        }?;
        stream
            .play()
            .map_err(|e| format!("cannot start microphone: {e}"))?;
        Ok(Self {
            stream,
            samples,
            error,
            rate,
        })
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        drop(self.stream);
        if let Some(error) = self
            .error
            .lock()
            .map_err(|_| "microphone state was poisoned")?
            .take()
        {
            return Err(error);
        }
        let data = self
            .samples
            .lock()
            .map_err(|_| "microphone data was poisoned")?;
        if data.is_empty() {
            return Err("microphone returned no audio".into());
        }
        Ok(resample_pcm16(&data, self.rate, SPEECH_RATE))
    }

    pub fn take_chunk(&mut self, rate: u32) -> Result<Vec<u8>, String> {
        if let Some(error) = self
            .error
            .lock()
            .map_err(|_| "microphone state was poisoned")?
            .take()
        {
            return Err(error);
        }
        let mut data = self
            .samples
            .lock()
            .map_err(|_| "microphone data was poisoned")?;
        if data.len() < self.rate as usize / 10 {
            return Ok(Vec::new());
        }
        let pcm = resample_pcm16(&data, self.rate, rate);
        data.clear();
        Ok(pcm)
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    rate: u32,
    samples: &Arc<Mutex<Vec<f32>>>,
    error: &Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + Copy,
    f32: FromSample<T>,
{
    let data = Arc::clone(samples);
    let fault = Arc::clone(error);
    let cap = rate as usize * MAX_SECONDS;
    device
        .build_input_stream(
            config,
            move |input: &[T], _: &cpal::InputCallbackInfo| {
                if let Ok(mut output) = data.try_lock() {
                    for frame in input.chunks_exact(channels) {
                        if output.len() >= cap {
                            break;
                        }
                        let sum: f32 = frame.iter().map(|s| s.to_sample::<f32>()).sum();
                        let sample = sum / channels as f32;
                        output.push(if sample.is_finite() {
                            sample.clamp(-1.0, 1.0)
                        } else {
                            0.0
                        });
                    }
                }
            },
            move |err| {
                if let Ok(mut slot) = fault.lock() {
                    *slot = Some(format!("microphone failed: {err}"));
                }
            },
            Some(std::time::Duration::from_secs(5)),
        )
        .map_err(|e| format!("cannot create microphone stream: {e}"))
}

pub fn resample_pcm16(samples: &[f32], source: u32, target: u32) -> Vec<u8> {
    if samples.is_empty() || source == 0 || target == 0 {
        return Vec::new();
    }
    let count = (samples.len() as u64 * u64::from(target) / u64::from(source)) as usize;
    let mut out = Vec::with_capacity(count * 2);
    for i in 0..count {
        let pos = i as f64 * f64::from(source) / f64::from(target);
        let a = (pos.floor() as usize).min(samples.len() - 1);
        let b = (a + 1).min(samples.len() - 1);
        let left = if samples[a].is_finite() {
            samples[a]
        } else {
            0.0
        };
        let right = if samples[b].is_finite() {
            samples[b]
        } else {
            0.0
        };
        let sample = left + (right - left) * (pos - a as f64) as f32;
        let sample = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        out.extend_from_slice(&((sample * 32767.0).round() as i16).to_le_bytes());
    }
    out
}

pub fn wav_pcm16(bytes: &[u8]) -> Result<(Vec<u8>, u32), String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("voice file must be a PCM16 WAV".into());
    }
    let mut offset = 12usize;
    let mut format = None;
    let mut pcm = None;
    while offset.checked_add(8).is_some_and(|n| n <= bytes.len()) {
        let size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| "bad WAV chunk")?,
        ) as usize;
        let start = offset + 8;
        let end = start.checked_add(size).ok_or("WAV chunk overflow")?;
        if end > bytes.len() {
            return Err("truncated WAV chunk".into());
        }
        match &bytes[offset..offset + 4] {
            b"fmt " if size >= 16 => {
                let code = u16::from_le_bytes([bytes[start], bytes[start + 1]]);
                let channels = u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]);
                let rate = u32::from_le_bytes(
                    bytes[start + 4..start + 8]
                        .try_into()
                        .map_err(|_| "bad WAV rate")?,
                );
                let bits = u16::from_le_bytes([bytes[start + 14], bytes[start + 15]]);
                if code != 1
                    || bits != 16
                    || channels == 0
                    || channels > 32
                    || !(8000..=384000).contains(&rate)
                {
                    return Err("WAV must contain PCM16 at 8–384 kHz".into());
                }
                format = Some((channels as usize, rate));
            }
            b"data" => pcm = Some(&bytes[start..end]),
            _ => {}
        }
        offset = end.checked_add(size % 2).ok_or("WAV chunk overflow")?;
    }
    let (channels, rate) = format.ok_or("WAV has no fmt chunk")?;
    let pcm = pcm.ok_or("WAV has no data chunk")?;
    if pcm.len() % (2 * channels) != 0 || pcm.len() / channels / 2 > rate as usize * MAX_SECONDS {
        return Err("WAV is misaligned or exceeds 120 seconds".into());
    }
    let samples: Vec<f32> = pcm
        .chunks_exact(channels * 2)
        .map(|frame| {
            frame
                .as_chunks::<2>()
                .0
                .iter()
                .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0)
                .sum::<f32>()
                / channels as f32
        })
        .collect();
    Ok((resample_pcm16(&samples, rate, SPEECH_RATE), SPEECH_RATE))
}

pub struct PcmPlayer {
    _stream: cpal::Stream,
    samples: Arc<Mutex<VecDeque<f32>>>,
    rate: u32,
    error: Arc<Mutex<Option<String>>>,
}
impl PcmPlayer {
    pub fn new() -> Result<Self, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no speaker is available")?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("cannot open speaker: {e}"))?;
        let rate = supported.sample_rate();
        let channels = supported.channels() as usize;
        if channels == 0 || channels > 32 || !(8000..=384000).contains(&rate) {
            return Err("speaker reported an invalid audio format".into());
        }
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let error = Arc::new(Mutex::new(None));
        let config = supported.into();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => output::<f32>(&device, config, channels, &queue, &error),
            cpal::SampleFormat::I16 => output::<i16>(&device, config, channels, &queue, &error),
            cpal::SampleFormat::U16 => output::<u16>(&device, config, channels, &queue, &error),
            format => return Err(format!("speaker sample format {format} is unsupported")),
        }?;
        stream
            .play()
            .map_err(|e| format!("cannot start speaker: {e}"))?;
        Ok(Self {
            _stream: stream,
            samples: queue,
            rate,
            error,
        })
    }
    pub fn enqueue(&self, pcm: &[u8], rate: u32) -> Result<(), String> {
        if let Some(error) = self
            .error
            .lock()
            .map_err(|_| "speaker error state was poisoned")?
            .as_ref()
        {
            return Err(error.clone());
        }
        if !pcm.len().is_multiple_of(2)
            || pcm.len() > 2 * 1024 * 1024
            || !(8000..=192000).contains(&rate)
        {
            return Err("invalid realtime voice audio".into());
        }
        let samples: Vec<f32> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0)
            .collect();
        let converted = resample_pcm16(&samples, rate, self.rate);
        let mut queue = self
            .samples
            .lock()
            .map_err(|_| "speaker state was poisoned")?;
        if queue.len() + converted.len() / 2 > self.rate as usize * 12 {
            queue.clear();
            return Err("voice playback fell more than 12 seconds behind".into());
        }
        queue.extend(
            converted
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0),
        );
        Ok(())
    }
    pub fn clear(&self) {
        if let Ok(mut queue) = self.samples.lock() {
            queue.clear();
        }
    }
}
fn output<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    queue: &Arc<Mutex<VecDeque<f32>>>,
    error: &Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let queue = Arc::clone(queue);
    let error = Arc::clone(error);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                if let Ok(mut queue) = queue.try_lock() {
                    for frame in data.chunks_mut(channels) {
                        let sample = queue.pop_front().unwrap_or(0.0);
                        for out in frame {
                            *out = T::from_sample(sample);
                        }
                    }
                } else {
                    for out in data {
                        *out = T::from_sample(0.0);
                    }
                }
            },
            move |fault| {
                if let Ok(mut error) = error.lock() {
                    *error = Some(format!("speaker failed: {fault}"));
                }
            },
            Some(std::time::Duration::from_secs(5)),
        )
        .map_err(|e| format!("cannot create speaker stream: {e}"))
}

enum SpeechCommand {
    Say(String),
    Stop,
    Exit,
}
pub struct Speaker {
    tx: Sender<SpeechCommand>,
    worker: Option<JoinHandle<()>>,
}
impl Speaker {
    #[cfg(test)]
    pub fn disconnected() -> Self {
        let (tx, _) = mpsc::channel();
        Self { tx, worker: None }
    }
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || speech_loop(rx));
        Self {
            tx,
            worker: Some(worker),
        }
    }
    pub fn say(&self, text: &str) {
        let _ = self
            .tx
            .send(SpeechCommand::Say(text.chars().take(4000).collect()));
    }
    pub fn stop(&self) {
        let _ = self.tx.send(SpeechCommand::Stop);
    }
}
impl Drop for Speaker {
    fn drop(&mut self) {
        let _ = self.tx.send(SpeechCommand::Exit);
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}

#[cfg(windows)]
fn speech_loop(rx: mpsc::Receiver<SpeechCommand>) {
    use windows::Win32::Media::Speech::{
        ISpVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SpVoice,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::core::HSTRING;
    // SAFETY: this worker owns its COM apartment and all created speech objects.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        let voice: Result<ISpVoice, _> = CoCreateInstance(&SpVoice, None, CLSCTX_ALL);
        if let Ok(voice) = voice {
            while let Ok(command) = rx.recv() {
                match command {
                    SpeechCommand::Say(text) => {
                        let _ = voice.Speak(
                            &HSTRING::from(text),
                            (SPF_ASYNC.0 | SPF_IS_NOT_XML.0 | SPF_PURGEBEFORESPEAK.0) as u32,
                            None,
                        );
                    }
                    SpeechCommand::Stop => {
                        let _ = voice.Speak(
                            &HSTRING::new(),
                            (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32,
                            None,
                        );
                    }
                    SpeechCommand::Exit => {
                        let _ = voice.Speak(
                            &HSTRING::new(),
                            (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32,
                            None,
                        );
                        break;
                    }
                }
            }
        }
        CoUninitialize();
    }
}
#[cfg(not(windows))]
fn speech_loop(rx: mpsc::Receiver<SpeechCommand>) {
    while let Ok(command) = rx.recv() {
        if matches!(command, SpeechCommand::Exit) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_handles_clipping_and_nonfinite_samples() {
        let pcm = resample_pcm16(&[-2.0, 0.0, 2.0, f32::NAN], 16000, 16000);
        let values: Vec<i16> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|s| i16::from_le_bytes([s[0], s[1]]))
            .collect();
        assert_eq!(values, vec![-32767, 0, 32767, 0]);
    }
    #[test]
    fn malformed_wav_is_rejected() {
        assert!(wav_pcm16(b"RIFF1234WAVEdata\xff\xff\xff\xff").is_err());
    }
}
