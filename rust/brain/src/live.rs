use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use freefall_runtime::Config;
use freefall_runtime::realtime::{Event, RealtimeSession, Tool};
use serde_json::Value;

pub(crate) enum Input {
    Audio(Vec<u8>),
    AudioEnd,
    Text(String),
    Result {
        id: String,
        name: String,
        value: Value,
    },
    Interrupt,
}

pub(crate) enum Update {
    Ready,
    Event(Event),
    Error(String),
}

pub(crate) struct Bridge {
    sender: SyncSender<Input>,
    pub updates: Receiver<Update>,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
}

impl Bridge {
    pub fn spawn(
        config: Config,
        spec: String,
        system: String,
        tools: Vec<Tool>,
        speak: bool,
    ) -> Result<Self, String> {
        let (sender, receiver) = mpsc::sync_channel(32);
        let (events, updates) = mpsc::sync_channel(32);
        let latest = Arc::new(Mutex::new(None::<Vec<u8>>));
        let frame = latest.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        thread::Builder::new()
            .name("freefall-live".into())
            .spawn(move || {
                let run = || -> Result<(), String> {
                    let mut live = RealtimeSession::connect(
                        &config, &spec, &system, &tools, speak, &cancelled,
                    )?;
                    if events.send(Update::Ready).is_err() {
                        return Ok(());
                    }
                    while !cancelled.load(Ordering::Acquire) {
                        for _ in 0..32 {
                            match receiver.try_recv() {
                                Ok(Input::Audio(pcm)) => live.send_audio(&pcm, 24000)?,
                                Ok(Input::AudioEnd) => live.end_audio()?,
                                Ok(Input::Text(text)) => live.send_text(&text)?,
                                Ok(Input::Result { id, name, value }) => {
                                    live.send_tool_result(&id, &name, value)?
                                }
                                Ok(Input::Interrupt) => live.interrupt()?,
                                Err(mpsc::TryRecvError::Empty) => break,
                                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                            }
                        }
                        let jpeg = frame.lock().map_err(|_| "live frame lock failed")?.take();
                        if let Some(jpeg) = jpeg {
                            live.send_frame(&jpeg)?;
                        }
                        if let Some(event) = live.recv(Duration::from_millis(10), &cancelled)? {
                            let closed = matches!(event, Event::Closed);
                            if events.send(Update::Event(event)).is_err() || closed {
                                return Ok(());
                            }
                        }
                    }
                    Ok(())
                };
                if let Err(error) = run() {
                    if !cancelled.load(Ordering::Acquire) {
                        let _ = events.send(Update::Error(error));
                    }
                }
            })
            .map_err(|e| format!("live thread: {e}"))?;
        Ok(Self {
            sender,
            updates,
            latest,
            stop,
        })
    }

    pub fn send(&self, input: Input) -> Result<(), String> {
        self.sender.try_send(input).map_err(|e| match e {
            mpsc::TrySendError::Full(_) => "Live input queue is full; stop and reconnect".into(),
            mpsc::TrySendError::Disconnected(_) => "Live provider connection is closed".into(),
        })
    }

    pub fn frame(&self, jpeg: Vec<u8>) -> Result<(), String> {
        *self.latest.lock().map_err(|_| "live frame lock failed")? = Some(jpeg);
        Ok(())
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
