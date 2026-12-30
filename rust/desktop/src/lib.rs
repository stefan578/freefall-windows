//! Desktop UI to the native Windows client. The worker owns every COM,
//! capture and input object; the UI exchanges commands and protocol events.
//! Call start only after the UI has disclosed and accepted screen sharing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use freefall_client_core::backend::Backends;
use freefall_client_core::fakes;
use freefall_client_core::privacy::{CaptureScope, TargetBinding, private_display};
pub use freefall_client_core::protocol::Mode;
use freefall_client_core::session::UserMonitor;
use freefall_client_core::transport::{Transport, WsTransport, loopback_addrs};
use freefall_client_core::{Client, ClientConfig};
use serde_json::{Value, json};

mod overlay;

const FRAME_INTERVAL: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const FAKE_TARGET: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const AUDIO_RATE: u32 = 24_000;
const MAX_AUDIO_BYTES: usize = 1024 * 1024;

struct DeadlineInterrupt {
    stop: Arc<(Mutex<bool>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl DeadlineInterrupt {
    fn start(timeout: Duration, interrupt: Arc<AtomicBool>) -> Result<Self, String> {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = Arc::clone(&stop);
        let worker = std::thread::Builder::new()
            .name("freefall-session-deadline".into())
            .spawn(move || {
                let (lock, wake) = &*signal;
                let Ok(stopped) = lock.lock() else {
                    interrupt.store(true, Ordering::SeqCst);
                    return;
                };
                match wake.wait_timeout_while(stopped, timeout, |stopped| !*stopped) {
                    Ok((stopped, elapsed)) if !*stopped && elapsed.timed_out() => {
                        interrupt.store(true, Ordering::SeqCst);
                    }
                    Err(_) => interrupt.store(true, Ordering::SeqCst),
                    _ => {}
                }
            })
            .map_err(|error| format!("session deadline worker: {error}"))?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for DeadlineInterrupt {
    fn drop(&mut self) {
        let (lock, wake) = &*self.stop;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
            wake.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaptureOptions {
    pub jpeg_quality: u8,
    pub max_frames_in_memory: usize,
    pub hidden_apps: Vec<String>,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            jpeg_quality: 80,
            max_frames_in_memory: 3,
            hidden_apps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub brain_url: String,
    pub owner_token: Option<String>,
    pub mode: Mode,
    pub target_app: Option<String>,
    pub fake: bool,
    pub drive_consent: bool,
    pub capture: CaptureOptions,
    pub dry_run: bool,
    pub timeout_seconds: u64,
}

#[derive(Debug, Clone)]
pub enum DesktopCommand {
    Stop,
    Pause,
    Resume,
    Text(String),
    Confirm {
        id: String,
        approved: bool,
    },
    /// PCM16 little endian, mono. Other supported sample rates are converted
    /// to the wire protocol's 24 kHz before sending.
    Audio {
        pcm: Vec<u8>,
        sample_rate: u32,
    },
    EndAudio,
    /// Draw acknowledgements, task controls, memory, routines and Live.
    /// The core checks the event kind and its shared protocol schema.
    Event {
        kind: String,
        data: Value,
    },
}

#[derive(Debug, Clone)]
pub enum DesktopEvent {
    Status(String),
    Event(Value),
    Finished(Result<(), String>),
}

pub struct DesktopSession {
    pub commands: Sender<DesktopCommand>,
    pub events: Receiver<DesktopEvent>,
    interrupt: Arc<AtomicBool>,
    dispatcher: Option<JoinHandle<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for DesktopSession {
    fn drop(&mut self) {
        self.interrupt.store(true, Ordering::SeqCst);
        let _ = self.commands.send(DesktopCommand::Stop);
        if let Some(dispatcher) = self.dispatcher.take() {
            let _ = dispatcher.join();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn start(options: SessionOptions) -> Result<DesktopSession, String> {
    start_with_capabilities(
        options,
        &["say.stream", "activity.log", "voice.out", "live"],
    )
}

/// Advertise only features the embedding UI implements. Drawing is installed
/// by the worker before it advertises its own capability.
pub fn start_with_capabilities(
    mut options: SessionOptions,
    capabilities: &[&str],
) -> Result<DesktopSession, String> {
    if options.dry_run {
        options.mode = Mode::DryRun;
    }
    validate(&options)?;
    let mut capability_check = ClientConfig::new(freefall_windows::CLIENT_NAME);
    capability_check.mode = options.mode;
    let mut check = Client::new(
        capability_check,
        freefall_client_core::transport::mem_pair().0,
        fakes::backends(None).0,
    );
    for &capability in capabilities {
        check.add_capability(capability)?;
    }
    let capabilities: Vec<String> = capabilities.iter().map(|c| (*c).to_owned()).collect();
    let (commands, command_rx) = mpsc::channel();
    let (worker_tx, worker_rx) = mpsc::channel();
    let (events_tx, events) = mpsc::channel();
    let interrupt = Arc::new(AtomicBool::new(false));
    let worker_interrupt = Arc::clone(&interrupt);
    let worker = std::thread::Builder::new()
        .name("freefall-desktop-session".into())
        .spawn(move || {
            let outcome = run(
                options,
                capabilities,
                worker_rx,
                &events_tx,
                worker_interrupt,
            );
            let _ = events_tx.send(DesktopEvent::Finished(outcome));
        })
        .map_err(|e| format!("cannot start desktop worker: {e}"))?;
    let dispatcher_interrupt = Arc::clone(&interrupt);
    let dispatcher = match std::thread::Builder::new()
        .name("freefall-desktop-controls".into())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                let stop = matches!(command, DesktopCommand::Stop);
                if matches!(command, DesktopCommand::Stop | DesktopCommand::Pause) {
                    dispatcher_interrupt.store(true, Ordering::SeqCst);
                }
                if worker_tx.send(command).is_err() || stop {
                    break;
                }
            }
            dispatcher_interrupt.store(true, Ordering::SeqCst);
        }) {
        Ok(dispatcher) => dispatcher,
        Err(error) => {
            interrupt.store(true, Ordering::SeqCst);
            // Dropping the dispatcher's captured sender closes the worker's
            // input; it releases input and exits at its next poll.
            let _ = worker.join();
            return Err(format!("cannot start desktop controls: {error}"));
        }
    };
    Ok(DesktopSession {
        commands,
        events,
        interrupt,
        dispatcher: Some(dispatcher),
        worker: Some(worker),
    })
}

fn validate(options: &SessionOptions) -> Result<(), String> {
    loopback_addrs(&options.brain_url)?;
    if !(1..=86400).contains(&options.timeout_seconds) {
        return Err("session timeout must be 1..86400 seconds".into());
    }
    if !(1..=100).contains(&options.capture.jpeg_quality)
        || !(1..=64).contains(&options.capture.max_frames_in_memory)
    {
        return Err("capture quality must be 1..100 and retained frames 1..64".into());
    }
    if options.capture.hidden_apps.len() > 128
        || options.capture.hidden_apps.iter().any(|pattern| {
            pattern.trim().is_empty()
                || pattern.chars().count() > 256
                || pattern.chars().any(char::is_control)
        })
    {
        return Err(
            "hidden apps must contain at most 128 nonblank patterns of 1..256 characters".into(),
        );
    }
    if options.mode == Mode::Drive && !options.drive_consent {
        return Err("Drive requires explicit consent in the desktop window".into());
    }
    if options.mode == Mode::Background && options.target_app.is_none() {
        return Err("Background requires a target application".into());
    }
    if options
        .target_app
        .as_ref()
        .is_some_and(|name| name.trim().is_empty())
    {
        return Err("target application is empty".into());
    }
    if options
        .owner_token
        .as_ref()
        .is_some_and(|token| token.is_empty())
    {
        return Err("owner token is empty".into());
    }
    Ok(())
}

struct DesktopBackends {
    backends: Backends,
    target: Option<TargetBinding>,
    monitor: UserMonitor,
}

fn make_backends(
    options: &SessionOptions,
    interrupt: &Arc<AtomicBool>,
    events: &Sender<DesktopEvent>,
) -> Result<DesktopBackends, String> {
    if options.fake {
        let target = options.target_app.as_ref().map(|_| FAKE_TARGET);
        return Ok(DesktopBackends {
            backends: fakes::backends(target).0,
            target,
            monitor: Box::new(Vec::new),
        });
    }
    real_backends(options, interrupt, events)
}

#[cfg(windows)]
fn real_backends(
    options: &SessionOptions,
    interrupt: &Arc<AtomicBool>,
    events: &Sender<DesktopEvent>,
) -> Result<DesktopBackends, String> {
    use freefall_windows::{launch, win};
    win::init()?;
    let windows_dir = launch::windows_dir(std::env::var_os("SystemRoot"));
    let target = match options.target_app.as_deref() {
        Some(name) => Some(launch::find_or_open(
            name,
            options.mode,
            &windows_dir,
            &mut win::find_target,
            &mut win::find_folder_target,
            &mut |app| launch::start(app, &windows_dir, win::spawn_alone),
            launch::OPEN_WAIT,
            launch::OPEN_POLL,
            &mut |note| {
                let _ = events.send(DesktopEvent::Status(note));
            },
        )?),
        None => None,
    };
    let mut backends = win::backends_with_capture(
        target,
        options.mode == Mode::Background,
        options.capture.jpeg_quality,
        options.capture.hidden_apps.clone(),
    )?;
    backends.input = Box::new(win::input::WinInput::with_interrupt(Arc::clone(interrupt)));
    let monitor = win::monitor::Monitor::start()?;
    Ok(DesktopBackends {
        backends,
        target,
        monitor: Box::new(move || monitor.drain()),
    })
}

#[cfg(not(windows))]
fn real_backends(
    _: &SessionOptions,
    _: &Arc<AtomicBool>,
    _: &Sender<DesktopEvent>,
) -> Result<DesktopBackends, String> {
    Err("native desktop control is available on Windows; use simulated mode on this OS".into())
}

fn target_alive(target: Option<TargetBinding>, fake: bool) -> bool {
    if fake {
        return true;
    }
    #[cfg(windows)]
    {
        target.is_none_or(|binding| {
            freefall_windows::win::probe::start_time(binding.pid) == Some(binding.start_time)
        })
    }
    #[cfg(not(windows))]
    {
        target.is_none()
    }
}

fn run(
    options: SessionOptions,
    capabilities: Vec<String>,
    commands: Receiver<DesktopCommand>,
    events: &Sender<DesktopEvent>,
    interrupt: Arc<AtomicBool>,
) -> Result<(), String> {
    let _ = events.send(DesktopEvent::Status("Connecting to the Rust brain".into()));
    if interrupt.load(Ordering::SeqCst) {
        return Ok(());
    }
    let DesktopBackends {
        backends,
        target,
        monitor,
    } = make_backends(&options, &interrupt, events)?;
    if interrupt.load(Ordering::SeqCst) {
        return Ok(());
    }
    let mut cfg = ClientConfig::new(freefall_windows::CLIENT_NAME);
    cfg.mode = options.mode;
    cfg.drive_consent = options.mode == Mode::Drive && options.drive_consent;
    cfg.owner_token = options.owner_token.clone();
    cfg.max_frames_in_memory = options.capture.max_frames_in_memory;
    if let (Some(name), Some(binding)) = (&options.target_app, target) {
        let displays = backends.capture.displays();
        let display = match displays.as_slice() {
            [] => return Err("no display is available".into()),
            [only] => only.id,
            displays => private_display(binding, displays, &backends.capture.windows())
                .ok_or("target application has no visible window on a display")?,
        };
        cfg.scope = CaptureScope::Private {
            display,
            binding,
            name: name.clone(),
        };
    }
    let transport = WsTransport::connect(&options.brain_url, Duration::from_secs(5))?;
    let mut client = Client::new(cfg, transport, backends);
    client.set_manual_confirmations();
    client.set_user_monitor(monitor);
    for capability in capabilities {
        if capability != "draw" {
            client.add_capability(&capability)?;
        }
    }
    match overlay::Overlay::new(options.fake) {
        Ok(surface) => client.set_drawing(Box::new(surface))?,
        Err(error) => {
            let _ = events.send(DesktopEvent::Status(format!(
                "Drawing is unavailable: {error}"
            )));
        }
    }
    client.start(Duration::from_secs(5))?;
    if options.owner_token.is_some() {
        let _ = events.send(DesktopEvent::Status("Brain identity verified".into()));
    } else {
        let _ = events.send(DesktopEvent::Status(
            "Connected to a brain this window did not start".into(),
        ));
    }
    let mut next_frame = Instant::now();
    let deadline = Instant::now() + Duration::from_secs(options.timeout_seconds);
    let _deadline_interrupt = DeadlineInterrupt::start(
        deadline.saturating_duration_since(Instant::now()),
        Arc::clone(&interrupt),
    )?;
    loop {
        if Instant::now() >= deadline {
            interrupt.store(true, Ordering::SeqCst);
            let _ = client.stop();
            flush_events(&mut client, events);
            return Err("Configured session timeout reached; input and capture stopped.".into());
        }
        for _ in 0..64 {
            let command = match commands.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = client.stop();
                    return Ok(());
                }
            };
            let resume = matches!(command, DesktopCommand::Resume);
            match apply_command(&mut client, command, &interrupt) {
                Ok(true) => {
                    flush_events(&mut client, events);
                    return Ok(());
                }
                Ok(false) => {}
                Err(error) => {
                    let _ = events.send(DesktopEvent::Status(error));
                }
            }
            if resume {
                next_frame = Instant::now();
            }
        }
        if client.stopped() {
            flush_events(&mut client, events);
            let _ = events.send(DesktopEvent::Status("Stopped".into()));
            return Ok(());
        }
        if !target_alive(target, options.fake) {
            let _ = client.stop();
            return Err("target application closed; the session was stopped".into());
        }
        client.poll_user()?;
        if !client.paused() && !interrupt.load(Ordering::SeqCst) && Instant::now() >= next_frame {
            let sent = client.capture_once()?;
            if !sent {
                let _ = events.send(DesktopEvent::Status(
                    "Capture is held until the target is visible".into(),
                ));
            }
            next_frame = Instant::now() + FRAME_INTERVAL;
        }
        client.pump(POLL_INTERVAL)?;
        if !flush_events(&mut client, events) {
            let _ = client.stop();
            return Ok(());
        }
    }
}

fn apply_command<T: Transport>(
    client: &mut Client<T>,
    command: DesktopCommand,
    interrupt: &AtomicBool,
) -> Result<bool, String> {
    match command {
        DesktopCommand::Stop => {
            client.stop()?;
            return Ok(true);
        }
        DesktopCommand::Pause => client.pause()?,
        DesktopCommand::Resume => {
            client.resume()?;
            interrupt.store(false, Ordering::SeqCst);
        }
        DesktopCommand::Text(text) => client.send_text(&text)?,
        DesktopCommand::Confirm { id, approved } => client.reply_confirmation(&id, approved)?,
        DesktopCommand::Audio { pcm, sample_rate } => {
            client.send_audio(&resample_pcm16(&pcm, sample_rate)?)?;
        }
        DesktopCommand::EndAudio => client.end_audio()?,
        DesktopCommand::Event { kind, data } => client.send_desktop_event(&kind, data)?,
    }
    Ok(false)
}

fn flush_events<T: Transport>(client: &mut Client<T>, events: &Sender<DesktopEvent>) -> bool {
    for event in client.take_wire_events() {
        if events.send(DesktopEvent::Event(event)).is_err() {
            return false;
        }
    }
    for pcm in client.take_voice_frames() {
        if events
            .send(DesktopEvent::Event(
                json!({"type":"voice.output","data":{"pcm":pcm,"sample_rate":AUDIO_RATE}}),
            ))
            .is_err()
        {
            return false;
        }
    }
    if !client.results.is_empty() {
        let results = std::mem::take(&mut client.results);
        if events
            .send(DesktopEvent::Event(
                json!({"type":"computer.command.results","data":{"results":results}}),
            ))
            .is_err()
        {
            return false;
        }
    }
    for line in client.log.drain(..) {
        if events.send(DesktopEvent::Status(line)).is_err() {
            return false;
        }
    }
    client.said.clear();
    client.labels.clear();
    true
}

/// Bounded PCM conversion. The caller supplies mono PCM16, with no WAV header.
pub fn resample_pcm16(pcm: &[u8], sample_rate: u32) -> Result<Vec<u8>, String> {
    if !(8_000..=192_000).contains(&sample_rate)
        || pcm.is_empty()
        || !pcm.len().is_multiple_of(2)
        || pcm.len() > MAX_AUDIO_BYTES
    {
        return Err("audio must be PCM16 mono, 8000 to 192000 Hz, at most 1 MiB per chunk".into());
    }
    if sample_rate == AUDIO_RATE {
        return Ok(pcm.to_vec());
    }
    let samples: Vec<i16> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let count =
        ((samples.len() as u64 * u64::from(AUDIO_RATE)) / u64::from(sample_rate)).max(1) as usize;
    if count > MAX_AUDIO_BYTES / 2 {
        return Err("resampled audio exceeds 1 MiB".into());
    }
    let mut out = Vec::with_capacity(count * 2);
    for n in 0..count {
        let at = n as f64 * f64::from(sample_rate) / f64::from(AUDIO_RATE);
        let i = (at.floor() as usize).min(samples.len() - 1);
        let j = (i + 1).min(samples.len() - 1);
        let fraction = at - i as f64;
        let sample = (f64::from(samples[i]) * (1.0 - fraction) + f64::from(samples[j]) * fraction)
            .round() as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::protocol::ev;
    use freefall_client_core::transport::{Incoming, mem_pair};

    #[test]
    fn deadline_interrupt_runs_independently_and_cancels_on_session_end() {
        let interrupt = Arc::new(AtomicBool::new(false));
        let timer =
            DeadlineInterrupt::start(Duration::from_millis(10), Arc::clone(&interrupt)).unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        while !interrupt.load(Ordering::SeqCst) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(interrupt.load(Ordering::SeqCst));
        drop(timer);
        interrupt.store(false, Ordering::SeqCst);
        let before = Instant::now();
        drop(DeadlineInterrupt::start(Duration::from_secs(60), Arc::clone(&interrupt)).unwrap());
        assert!(before.elapsed() < Duration::from_secs(1));
        assert!(!interrupt.load(Ordering::SeqCst));
    }

    fn options() -> SessionOptions {
        SessionOptions {
            brain_url: "ws://127.0.0.1:8765/v1/session".into(),
            owner_token: None,
            mode: Mode::DryRun,
            target_app: None,
            fake: true,
            drive_consent: false,
            capture: CaptureOptions::default(),
            dry_run: false,
            timeout_seconds: 180,
        }
    }

    #[test]
    fn capture_defaults_and_session_limits_are_validated_before_start() {
        let mut opts = options();
        assert_eq!(opts.capture.max_frames_in_memory, 3);
        opts.capture.max_frames_in_memory = 0;
        assert!(validate(&opts).unwrap_err().contains("retained frames"));
        opts.capture.max_frames_in_memory = 3;
        opts.timeout_seconds = 0;
        assert!(validate(&opts).unwrap_err().contains("timeout"));
        opts.timeout_seconds = 120;
        opts.capture.hidden_apps = vec![" ".into()];
        assert!(validate(&opts).unwrap_err().contains("hidden apps"));
        opts.capture.hidden_apps = vec!["KeePassXC".into()];
        assert!(validate(&opts).is_ok());
    }

    #[test]
    fn consent_target_and_loopback_are_checked_before_a_thread_starts() {
        let mut opts = options();
        opts.mode = Mode::Drive;
        assert!(validate(&opts).unwrap_err().contains("consent"));
        opts.drive_consent = true;
        assert!(validate(&opts).is_ok());
        opts.mode = Mode::Background;
        assert!(validate(&opts).unwrap_err().contains("target"));
        opts.target_app = Some("notepad".into());
        assert!(validate(&opts).is_ok());
        opts.brain_url = "ws://192.0.2.1:8765/v1/session".into();
        assert!(validate(&opts).is_err());
    }

    #[test]
    fn audio_conversion_keeps_duration_and_rejects_bad_buffers() {
        let source: Vec<u8> = (0..480i16).flat_map(i16::to_le_bytes).collect();
        let out = resample_pcm16(&source, 48_000).unwrap();
        assert_eq!(out.len(), 240 * 2);
        assert_eq!(i16::from_le_bytes([out[2], out[3]]), 2);
        assert_eq!(resample_pcm16(&source, AUDIO_RATE).unwrap(), source);
        assert!(resample_pcm16(&[], AUDIO_RATE).is_err());
        assert!(resample_pcm16(&[1], AUDIO_RATE).is_err());
        assert!(resample_pcm16(&[0, 0], 0).is_err());
    }

    #[test]
    fn commands_pause_resume_confirm_and_stop_a_fake_session() {
        let (wire, mut brain) = mem_pair();
        let mut client = Client::new(
            ClientConfig::new(freefall_windows::CLIENT_NAME),
            wire,
            fakes::backends(None).0,
        );
        client.set_manual_confirmations();
        brain
            .send_text(
                json!({"type":ev::SESSION_CREATED,"data":{"session":"fake","brain":"fake"}})
                    .to_string(),
            )
            .unwrap();
        client.start(Duration::from_secs(1)).unwrap();
        brain.recv(Duration::from_millis(1)).unwrap();
        let interrupt = AtomicBool::new(true);
        apply_command(&mut client, DesktopCommand::Pause, &interrupt).unwrap();
        assert!(client.paused());
        assert!(!client.capture_once().unwrap());
        apply_command(&mut client, DesktopCommand::Resume, &interrupt).unwrap();
        assert!(!interrupt.load(Ordering::SeqCst));
        apply_command(&mut client, DesktopCommand::Text("test".into()), &interrupt).unwrap();
        let mut kinds = Vec::new();
        while let Some(Incoming::Text(text)) = brain.recv(Duration::from_millis(1)).unwrap() {
            kinds.push(
                serde_json::from_str::<Value>(&text).unwrap()["type"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        assert!(kinds.iter().any(|kind| kind == ev::INPUT_TEXT_APPEND));
        assert!(
            apply_command(
                &mut client,
                DesktopCommand::Confirm {
                    id: "absent".into(),
                    approved: true
                },
                &interrupt
            )
            .is_err()
        );
        assert!(apply_command(&mut client, DesktopCommand::Stop, &interrupt).unwrap());
        assert!(client.stopped());
    }
}
