use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use freefall_brain::BrainHandle;
use freefall_desktop_core::{
    CaptureOptions, DesktopCommand, DesktopEvent, DesktopSession, Mode, SessionOptions,
};
use freefall_runtime::config::{ProviderConfig, canonical_vendor};
use freefall_runtime::{Config, credentials, default_config_path};
use serde_json::Value;

use crate::audio::{PcmPlayer, Recording, Speaker};
use crate::store::{self, HistoryItem, Routine, Saved};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Setup,
    Task,
    Voice,
    History,
    Saved,
    Notes,
    Settings,
}

struct Preset {
    vendor: &'static str,
    label: &'static str,
    blurb: &'static str,
    model: &'static str,
}

const PRESETS: &[Preset] = &[
    Preset {
        vendor: "codex",
        label: "Codex CLI (ChatGPT login)",
        blurb: "Uses the Codex app already signed in on this PC. No API key.",
        model: "default",
    },
    Preset {
        vendor: "nvidia",
        label: "NVIDIA",
        blurb: "Free prototyping tier. Needs an NVIDIA API key.",
        model: "nvidia/nemotron-3.5-super-vl-120b-a12b",
    },
    Preset {
        vendor: "openai",
        label: "OpenAI",
        blurb: "API key from platform.openai.com.",
        model: "",
    },
    Preset {
        vendor: "anthropic",
        label: "Anthropic",
        blurb: "API key from console.anthropic.com.",
        model: "",
    },
    Preset {
        vendor: "gemini",
        label: "Google Gemini",
        blurb: "API key from Google AI Studio.",
        model: "",
    },
    Preset {
        vendor: "openrouter",
        label: "OpenRouter",
        blurb: "One key for many hosted models.",
        model: "",
    },
    Preset {
        vendor: "deepseek",
        label: "DeepSeek",
        blurb: "API key from platform.deepseek.com.",
        model: "",
    },
    Preset {
        vendor: "ollama",
        label: "Ollama (local)",
        blurb: "Runs on this PC at localhost:11434. No key.",
        model: "",
    },
    Preset {
        vendor: "fake",
        label: "Offline demo",
        blurb: "No network and no key. Plans dry-run fixture steps.",
        model: "demo",
    },
];

#[allow(dead_code)]
fn preset(vendor: &str) -> &'static Preset {
    PRESETS
        .iter()
        .find(|preset| preset.vendor == vendor)
        .unwrap_or(&PRESETS[PRESETS.len() - 1])
}

#[allow(dead_code)]
fn preset_key_url(vendor: &str) -> Option<(&'static str, &'static str)> {
    match vendor {
        "nvidia" => Some(("Get an NVIDIA key", "https://build.nvidia.com")),
        "openai" => Some(("Get an OpenAI key", "https://platform.openai.com/api-keys")),
        "anthropic" => Some((
            "Get an Anthropic key",
            "https://console.anthropic.com/settings/keys",
        )),
        "gemini" => Some(("Get a Gemini key", "https://aistudio.google.com/apikey")),
        "openrouter" => Some(("Get an OpenRouter key", "https://openrouter.ai/keys")),
        "deepseek" => Some((
            "Get a DeepSeek key",
            "https://platform.deepseek.com/api_keys",
        )),
        _ => None,
    }
}

fn setup_ready(config: &Config) -> bool {
    let vendor = canonical_vendor(
        config
            .provider
            .split(':')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(""),
    );
    match vendor {
        "" => false,
        "fake" | "codex" => true,
        _ => {
            !config
                .provider_settings(vendor)
                .map(|settings| settings.require_key)
                .unwrap_or(true)
                || config.api_key(vendor).ok().flatten().is_some()
        }
    }
}

fn probe_connection(config: &Config) -> Result<String, String> {
    let vendor = canonical_vendor(
        config
            .provider
            .split(':')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(""),
    );
    match vendor {
        "fake" => Ok("Offline demo is ready; no network is used.".into()),
        "codex" => freefall_runtime::codex::diagnose(config),
        _ => {
            let messages = [freefall_runtime::providers::Message {
                role: "user".into(),
                text: "Reply with OK only.".into(),
                images: Vec::new(),
            }];
            let cancel = AtomicBool::new(false);
            let reply =
                freefall_runtime::providers::complete(config, &messages, &cancel, &mut |_| {})?;
            let brief: String = reply.trim().chars().take(80).collect();
            if brief.is_empty() {
                Ok(format!("{vendor} answered with an empty reply."))
            } else {
                Ok(format!("{vendor} answered: {brief}"))
            }
        }
    }
}

struct Confirmation {
    id: String,
    summary: String,
    expires: Instant,
}
enum JobEvent {
    Transcript {
        generation: u64,
        result: Result<String, String>,
    },
    Model {
        generation: u64,
        result: Result<(), String>,
    },
    Models {
        generation: u64,
        provider: String,
        result: Result<Vec<String>, String>,
    },
    Codex {
        generation: u64,
        result: Result<String, String>,
    },
    Connection {
        generation: u64,
        result: Result<String, String>,
    },
}

pub fn launch(config: Config, path: PathBuf) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([880.0, 620.0]),
        // Freefall owns Ctrl+C/X/V and Shift+Insert so paste works on every Windows
        // clipboard owner (see `clipboard.rs`).
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "Freefall",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(FreefallApp::new(config, path)))
        }),
    )
    .map_err(|e| format!("desktop window failed: {e}"))
}

struct FreefallApp {
    config: Config,
    secrets: Vec<String>,
    config_path: PathBuf,
    saved_path: PathBuf,
    saved: Saved,
    tab: Tab,
    brain: Option<BrainHandle>,
    session: Option<DesktopSession>,
    request: String,
    target: String,
    mode: Mode,
    fake: bool,
    share_accepted: bool,
    accepted_disclosure: Option<String>,
    allow_mcp: bool,
    drive_consent: bool,
    pending_request: Option<String>,
    lines: VecDeque<String>,
    answer: String,
    status: String,
    confirm: Option<Confirmation>,
    request_started: Option<(String, Option<String>, String)>,
    last_escape: Option<Instant>,
    paused: bool,
    recording: Option<Recording>,
    recording_since: Option<Instant>,
    speech_busy: bool,
    model_busy: bool,
    models: Vec<freefall_runtime::speech_models::ModelStatus>,
    live_pending: bool,
    session_live_spec: String,
    session_speak: bool,
    live_on: bool,
    job_tx: mpsc::Sender<JobEvent>,
    job_rx: mpsc::Receiver<JobEvent>,
    job_cancel: Arc<AtomicBool>,
    job_generation: u64,
    integration: crate::platform::DesktopIntegration,
    speaker: Speaker,
    player: Option<PcmPlayer>,
    key_vendor: String,
    key_value: String,
    endpoint_vendor: String,
    endpoint_value: String,
    endpoint_key_env: String,
    endpoint_require_key: bool,
    setup_vendor: String,
    setup_model: String,
    show_key: bool,
    model_list: Vec<String>,
    model_provider: String,
    models_busy: bool,
    models_error: Option<String>,
    codex_busy: bool,
    codex_status: Option<Result<String, String>>,
    connection_busy: bool,
    connection_result: Option<Result<String, String>>,
    probe_generation: u64,
    hidden_apps_text: String,
    routine_name: String,
    routine_json: String,
    routine_candidate: Option<freefall_protocol::brain::RoutinePlan>,
    routines_sent: bool,
    note_app: String,
    note_text: String,
    last_saved: String,
}

impl FreefallApp {
    fn new(config: Config, config_path: PathBuf) -> Self {
        Self::with_devices(
            config,
            config_path,
            crate::platform::DesktopIntegration::new(),
            Speaker::new(),
        )
    }
    fn with_devices(
        config: Config,
        config_path: PathBuf,
        integration: crate::platform::DesktopIntegration,
        speaker: Speaker,
    ) -> Self {
        let saved_path = store::data_dir().join("desktop.json");
        let loaded = Saved::load(&saved_path);
        let status = loaded
            .as_ref()
            .err()
            .cloned()
            .unwrap_or_else(|| "Ready. Nothing is being captured.".into());
        let saved = loaded.unwrap_or_default();
        let (job_tx, job_rx) = mpsc::channel();
        let secrets = store::configured_secrets(&config);
        let hidden_apps_text = config.hidden_apps.join("\n");
        let setup_vendor = canonical_vendor(
            config
                .provider
                .split(':')
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(""),
        )
        .to_owned();
        let setup_model = config
            .provider
            .split_once(':')
            .map(|(_, model)| model.to_owned())
            .unwrap_or_default();
        let settings = config.provider_settings(&setup_vendor).ok();
        let endpoint_value = settings
            .as_ref()
            .map(|s| s.base_url.clone())
            .unwrap_or_default();
        let endpoint_key_env = settings
            .as_ref()
            .map(|s| s.api_key_env.clone())
            .unwrap_or_default();
        let endpoint_require_key = settings.as_ref().map(|s| s.require_key).unwrap_or(true);
        let tab = if setup_ready(&config) {
            Tab::Task
        } else {
            Tab::Setup
        };
        Self {
            config,
            secrets,
            config_path,
            saved_path,
            saved,
            tab,
            brain: None,
            session: None,
            request: String::new(),
            target: String::new(),
            mode: Mode::DryRun,
            fake: true,
            share_accepted: false,
            accepted_disclosure: None,
            allow_mcp: false,
            drive_consent: false,
            pending_request: None,
            lines: VecDeque::new(),
            answer: String::new(),
            status,
            confirm: None,
            request_started: None,
            last_escape: None,
            paused: false,
            recording: None,
            recording_since: None,
            speech_busy: false,
            model_busy: false,
            models: freefall_runtime::speech_models::list_models().unwrap_or_default(),
            live_pending: false,
            session_live_spec: String::new(),
            session_speak: false,
            live_on: false,
            job_tx,
            job_rx,
            job_cancel: Arc::new(AtomicBool::new(false)),
            job_generation: 0,
            integration,
            speaker,
            player: None,
            key_vendor: setup_vendor.clone(),
            key_value: String::new(),
            endpoint_vendor: setup_vendor.clone(),
            endpoint_value,
            endpoint_key_env,
            endpoint_require_key,
            setup_vendor,
            setup_model: setup_model.clone(),
            show_key: false,
            model_list: Vec::new(),
            model_provider: setup_model,
            models_busy: false,
            models_error: None,
            codex_busy: false,
            codex_status: None,
            connection_busy: false,
            connection_result: None,
            probe_generation: 0,
            hidden_apps_text,
            routine_name: String::new(),
            routine_json: String::new(),
            routine_candidate: None,
            routines_sent: false,
            note_app: String::new(),
            note_text: String::new(),
            last_saved: String::new(),
        }
    }

    fn log(&mut self, text: impl Into<String>) {
        self.refresh_secrets();
        self.lines
            .push_back(store::scrub_secrets(&text.into(), &self.secrets));
        while self.lines.len() > 250 {
            self.lines.pop_front();
        }
    }

    fn refresh_secrets(&mut self) {
        self.secrets.extend(store::configured_secrets(&self.config));
        self.secrets.retain(|key| !key.is_empty());
        self.secrets
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.secrets.dedup();
    }

    fn persist(&mut self) {
        match self.saved.save(&self.saved_path) {
            Ok(()) => self.last_saved = "Saved".into(),
            Err(e) => self.status = e,
        }
    }

    fn stop(&mut self) {
        self.job_cancel.store(true, Ordering::Release);
        self.job_generation = self.job_generation.wrapping_add(1);
        self.probe_generation = self.probe_generation.wrapping_add(1);
        self.speech_busy = false;
        self.model_busy = false;
        self.models_busy = false;
        self.codex_busy = false;
        self.connection_busy = false;
        self.models_error = None;
        self.codex_status = None;
        self.connection_result = None;
        self.recording.take();
        self.recording_since = None;
        self.speaker.stop();
        self.player.take();
        self.live_pending = false;
        self.live_on = false;
        if let Some(session) = self.session.take() {
            let _ = session.commands.send(DesktopCommand::Stop);
            drop(session);
        }
        self.brain.take();
        self.pending_request = None;
        self.routines_sent = false;
        self.confirm = None;
        self.paused = false;
        self.finish_history("stopped");
        self.status = "Stopped. Screen sharing and input are off.".into();
    }

    fn finish_history(&mut self, state: &str) {
        if let Some((request, target, mode)) = self.request_started.take() {
            self.refresh_secrets();
            self.saved.record(HistoryItem {
                at: store::now(),
                request: store::scrub_secrets(&request, &self.secrets),
                target,
                mode,
                state: state.into(),
                summary: store::scrub_secrets(&self.answer, &self.secrets),
            });
            self.persist();
        }
    }

    fn start_request(&mut self) {
        self.start_session(true, false);
    }

    fn disclosure(&self) -> String {
        serde_json::json!({"config":self.config,"mode":self.mode,"fake":self.fake,"target":self.target,"mcp":self.allow_mcp,"destinations":sharing_destinations(&self.config)}).to_string()
    }

    fn start_session(&mut self, task: bool, live: bool) {
        if task && self.request.trim().is_empty() {
            self.status = "Type a request first.".into();
            return;
        }
        if !self.share_accepted || self.accepted_disclosure.as_ref() != Some(&self.disclosure()) {
            self.share_accepted = false;
            self.status = "Accept the sharing details before starting.".into();
            return;
        }
        let mode = crate::effective_mode(&self.config, self.mode);
        if mode == Mode::Drive && !self.drive_consent {
            self.status = "Drive needs its separate input-control approval.".into();
            return;
        }
        if mode == Mode::Background && self.target.trim().is_empty() {
            self.status = "Background needs one target app.".into();
            return;
        }
        self.stop();
        self.refresh_secrets();
        self.answer.clear();
        self.lines.clear();
        self.job_cancel = Arc::new(AtomicBool::new(false));
        let mut config = self.config.clone();
        config.dry_run |= mode == Mode::DryRun;
        let capture = CaptureOptions {
            jpeg_quality: config.jpeg_quality,
            max_frames_in_memory: config.max_frames_in_memory,
            hidden_apps: config.hidden_apps.clone(),
        };
        let dry_run = config.dry_run;
        let timeout_seconds = config.session_timeout_seconds;
        let mut brain = match freefall_brain::spawn(config) {
            Ok(b) => b,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        if self.allow_mcp
            && let Err(error) = brain.enable_control()
        {
            self.status = error;
            return;
        }
        let options = SessionOptions {
            brain_url: brain.url.clone(),
            owner_token: Some(brain.owner_token.clone()),
            mode,
            target_app: (!self.target.trim().is_empty()).then(|| self.target.trim().to_owned()),
            fake: self.fake,
            drive_consent: self.drive_consent,
            capture,
            dry_run,
            timeout_seconds,
        };
        match freefall_desktop_core::start(options) {
            Ok(session) => {
                self.pending_request = task.then(|| self.request.trim().to_owned());
                self.live_pending = live;
                self.session_live_spec = self.config.live_provider.clone();
                self.session_speak = self.saved.speak_answers;
                self.request_started = task.then(|| {
                    (
                        self.request.trim().to_owned(),
                        (!self.target.trim().is_empty()).then(|| self.target.trim().to_owned()),
                        mode_label(mode).into(),
                    )
                });
                self.session = Some(session);
                self.brain = Some(brain);
                self.status = "Connecting to the native Rust brain…".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn send(&mut self, command: DesktopCommand) {
        if let Some(session) = &self.session
            && session.commands.send(command).is_err()
        {
            self.status = "Desktop worker disconnected.".into();
        }
    }

    fn platform_events(&mut self, ctx: &egui::Context) {
        let events: Vec<_> = self.integration.events.try_iter().take(32).collect();
        for event in events {
            use crate::platform::Event;
            match event {
                Event::Show | Event::Settings => {
                    if matches!(event, Event::Settings) {
                        self.tab = Tab::Settings;
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Event::Record => {
                    if !self.saved.onboarding_complete {
                        self.status = "Complete the welcome screen before recording.".into();
                    } else if self.live_on {
                        self.stop();
                    } else if self.recording.is_some() {
                        self.end_recording();
                    } else if !self.speech_busy {
                        self.tab = Tab::Voice;
                        self.begin_recording();
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Event::Stop => self.stop(),
                Event::Quit => {
                    self.stop();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Event::Error(error) => self.log(error),
            }
        }
    }

    fn drain(&mut self) {
        let events: Vec<DesktopEvent> = self
            .session
            .as_ref()
            .map(|s| s.events.try_iter().take(128).collect())
            .unwrap_or_default();
        let mut finished = false;
        for event in events {
            match event {
                DesktopEvent::Status(status) => {
                    if status.to_ascii_lowercase().contains("connected") {
                        self.dispatch_request();
                    }
                    self.status = status.clone();
                    self.log(status);
                }
                DesktopEvent::Finished(outcome) => {
                    self.status = match outcome {
                        Ok(()) => "Session ended.".into(),
                        Err(e) => e,
                    };
                    self.log(self.status.clone());
                    finished = true;
                }
                DesktopEvent::Event(value) => self.event(value),
            }
        }
        if finished {
            self.recording.take();
            self.recording_since = None;
            self.player.take();
            self.speaker.stop();
            self.live_on = false;
            self.live_pending = false;
            self.session.take();
            self.brain.take();
            self.finish_history("ended");
        }
        let jobs: Vec<_> = self.job_rx.try_iter().collect();
        for job in jobs {
            match job {
                JobEvent::Transcript { generation, result } => {
                    if generation != self.job_generation {
                        continue;
                    }
                    self.speech_busy = false;
                    match result {
                        Ok(text) if !text.trim().is_empty() => {
                            self.request = text;
                            self.tab = Tab::Task;
                            self.status = "Transcript ready. Review it, then Run.".into();
                        }
                        Ok(_) => self.status = "No speech was recognized.".into(),
                        Err(e) => self.status = e,
                    }
                }
                JobEvent::Model { generation, result } => {
                    if generation != self.job_generation {
                        continue;
                    }
                    self.model_busy = false;
                    match result {
                        Ok(()) => self.status = "Speech model operation finished.".into(),
                        Err(error) => self.status = error,
                    }
                    match freefall_runtime::speech_models::list_models() {
                        Ok(models) => self.models = models,
                        Err(error) => self.status = error,
                    }
                }
                JobEvent::Models {
                    generation,
                    provider,
                    result,
                } => {
                    if generation != self.probe_generation {
                        continue;
                    }
                    self.models_busy = false;
                    match result {
                        Ok(models) => {
                            self.model_list = models;
                            self.models_error = None;
                        }
                        Err(error) => {
                            self.models_error = Some(format!("{provider}: {error}"));
                        }
                    }
                }
                JobEvent::Codex { generation, result } => {
                    if generation != self.probe_generation {
                        continue;
                    }
                    self.codex_busy = false;
                    self.codex_status = Some(result);
                }
                JobEvent::Connection { generation, result } => {
                    if generation != self.probe_generation {
                        continue;
                    }
                    self.connection_busy = false;
                    self.connection_result = Some(result);
                }
            }
        }
        if self
            .confirm
            .as_ref()
            .is_some_and(|c| Instant::now() >= c.expires)
            && let Some(c) = self.confirm.take()
        {
            self.send(DesktopCommand::Confirm {
                id: c.id,
                approved: false,
            });
        }
        if self.live_on {
            let chunk = self.recording.as_mut().map(|r| r.take_chunk(24_000));
            match chunk {
                Some(Ok(pcm)) if !pcm.is_empty() => self.send(DesktopCommand::Audio {
                    pcm,
                    sample_rate: 24_000,
                }),
                Some(Err(error)) => {
                    self.status = error;
                    self.send(DesktopCommand::Event {
                        kind: "live.stop".into(),
                        data: serde_json::json!({}),
                    });
                    self.live_on = false;
                    self.recording.take();
                }
                _ => {}
            }
        } else if self
            .recording_since
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(120))
        {
            self.end_recording();
        }
    }

    fn dispatch_request(&mut self) {
        if !self.routines_sent {
            self.routines_sent = true;
            let routines = self.saved.recorded_routines.clone();
            self.send(DesktopCommand::Event {
                kind: "routines.set".into(),
                data: serde_json::json!({"routines":routines}),
            });
        }
        if self.live_pending {
            self.live_pending = false;
            self.send(DesktopCommand::Event{kind:"live.start".into(),data:serde_json::json!({"provider":self.session_live_spec,"speak":self.session_speak})});
        }
        if let Some(text) = self.pending_request.take() {
            if !self.target.trim().is_empty()
                && let Some(notes) = self.saved.app_notes.get(&store::app_key(&self.target))
            {
                let text = notes.join("\n");
                self.send(DesktopCommand::Event {
                    kind: "memory.set".into(),
                    data: serde_json::json!({"text":text}),
                });
            }
            self.send(DesktopCommand::Text(text));
        }
    }

    fn event(&mut self, value: Value) {
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let data = &value["data"];
        match kind {
            "session.created" => {
                self.dispatch_request();
                self.status = "Running. Esc twice or Stop ends the session.".into();
            }
            "routine.candidate" | "routine.ready" => {
                if let Ok(plan) = serde_json::from_value::<freefall_protocol::brain::RoutinePlan>(
                    data.get("plan").cloned().unwrap_or_else(|| data.clone()),
                ) {
                    let candidate = freefall_protocol::brain::Routine {
                        name: "Candidate".into(),
                        plan: plan.clone(),
                    };
                    if freefall_brain::validate_routines(&[candidate], &self.secrets).is_ok() {
                        self.routine_candidate = Some(plan);
                    }
                }
            }
            "say" | "say.done" => {
                if let Some(text) = data["text"].as_str() {
                    self.answer = text.chars().take(64_000).collect();
                    self.log(format!("Freefall: {text}"));
                    if self.saved.speak_answers {
                        self.speaker.say(text);
                    }
                }
            }
            "say.delta" => {
                if let Some(text) = data["text"].as_str().or_else(|| data["delta"].as_str()) {
                    let remaining = 64_000usize.saturating_sub(self.answer.chars().count());
                    self.answer.extend(text.chars().take(remaining));
                }
            }
            "confirm.request" => {
                if let (Some(id), Some(summary)) =
                    (data["confirm_id"].as_str(), data["summary"].as_str())
                {
                    let seconds = data["countdown_s"]
                        .as_f64()
                        .filter(|s| s.is_finite())
                        .unwrap_or(30.0)
                        .clamp(1.0, 120.0);
                    self.confirm = Some(Confirmation {
                        id: id.into(),
                        summary: summary.into(),
                        expires: Instant::now() + Duration::from_secs_f64(seconds),
                    });
                }
            }
            "task.updated" => {
                if let Ok(plan) = serde_json::from_value::<freefall_protocol::brain::RoutinePlan>(
                    data["routine"].clone(),
                ) {
                    let candidate = freefall_protocol::brain::Routine {
                        name: "Candidate".into(),
                        plan: plan.clone(),
                    };
                    if freefall_brain::validate_routines(&[candidate], &self.secrets).is_ok() {
                        self.routine_candidate = Some(plan);
                    }
                }
                let state = data["state"].as_str().unwrap_or("");
                let title = data["title"].as_str().unwrap_or("");
                self.log(format!("{state}: {title}"));
                if ["done", "failed", "cancelled", "stopped", "paused"].contains(&state) {
                    self.status = format!("Task {state}. Stop ends screen sharing.");
                    if state != "paused" {
                        self.finish_history(state);
                    }
                }
            }
            "computer.commands" => {
                if let Some(cmds) = data["cmds"].as_array() {
                    for cmd in cmds {
                        if let Some(line) = cmd["line"].as_str() {
                            self.log(freefall_client_core::typed::without_typed_text(line));
                        }
                    }
                }
            }
            "error" => {
                if let Some(message) = data["message"].as_str() {
                    self.status = message.into();
                    self.log(message);
                }
            }
            "live.state" => {
                self.live_on = data["on"].as_bool() == Some(true);
                if self.live_on {
                    match Recording::start() {
                        Ok(r) => {
                            self.recording = Some(r);
                            self.recording_since = Some(Instant::now());
                            self.status =
                                "Live is listening. Stop ends the microphone and screen session."
                                    .into();
                        }
                        Err(error) => {
                            self.status = error;
                            self.live_on = false;
                            self.send(DesktopCommand::Event {
                                kind: "live.stop".into(),
                                data: serde_json::json!({}),
                            });
                        }
                    }
                } else {
                    self.recording.take();
                    self.recording_since = None;
                    if let Some(error) = data["error"].as_str() {
                        self.status = error.into();
                    }
                }
            }
            "live.transcript" => {
                if let Some(text) = data["text"].as_str() {
                    if data["role"] == "agent" {
                        self.answer = text.chars().take(64_000).collect();
                    } else if data["final"] == true {
                        self.log(format!("Voice: {text}"));
                    }
                }
            }
            "live.activity" => {
                if data["interrupted"] == true {
                    if let Some(player) = &self.player {
                        player.clear();
                    }
                    self.speaker.stop();
                }
            }
            "voice.output" if self.saved.speak_answers => {
                if let Some(pcm) = data["pcm"].as_array() {
                    let bytes: Option<Vec<u8>> = pcm
                        .iter()
                        .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                        .collect();
                    if let Some(bytes) = bytes {
                        let rate = data["sample_rate"]
                            .as_u64()
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(24_000);
                        if self.player.is_none() {
                            match PcmPlayer::new() {
                                Ok(p) => self.player = Some(p),
                                Err(e) => self.status = e,
                            }
                        }
                        if let Some(player) = &self.player
                            && let Err(e) = player.enqueue(&bytes, rate)
                        {
                            self.status = e;
                        }
                    }
                }
            }
            "transcript.final" | "transcript.partial" => {
                if let Some(text) = data["text"].as_str() {
                    self.log(format!("Voice: {text}"));
                }
            }
            "activity.log" | "activity" => {
                if let Some(message) = data["message"].as_str().or_else(|| data["text"].as_str()) {
                    self.log(message);
                }
            }
            _ => {}
        }
    }

    fn begin_recording(&mut self) {
        if self.speech_busy || self.model_busy || self.live_on || self.recording.is_some() {
            return;
        }
        self.speaker.stop();
        match Recording::start() {
            Ok(r) => {
                self.recording = Some(r);
                self.recording_since = Some(Instant::now());
                self.status = "Recording microphone. Press Finish recording when done.".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn end_recording(&mut self) {
        self.recording_since = None;
        let Some(recording) = self.recording.take() else {
            return;
        };
        let pcm = match recording.finish() {
            Ok(p) => p,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        self.speech_busy = true;
        self.status = "Transcribing with the configured speech provider…".into();
        self.job_cancel = Arc::new(AtomicBool::new(false));
        self.job_generation = self.job_generation.wrapping_add(1);
        let generation = self.job_generation;
        let config = self.config.clone();
        let cancel = Arc::clone(&self.job_cancel);
        let tx = self.job_tx.clone();
        std::thread::spawn(move || {
            let result = freefall_runtime::audio::transcribe(
                &config,
                &pcm,
                crate::audio::SPEECH_RATE,
                &cancel,
            );
            let _ = tx.send(JobEvent::Transcript { generation, result });
        });
    }

    fn task_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("What needs doing?");
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::multiline(&mut self.request)
                .desired_rows(3)
                .hint_text("Type a task, or record your voice in the Voice tab.")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(10.0);
        ui.add_enabled_ui(self.session.is_none(), |ui| {
            ui.horizontal(|ui| {
                ui.label("Mode");
                egui::ComboBox::from_id_salt("mode")
                    .selected_text(mode_label(self.mode))
                    .show_ui(ui, |ui| {
                        for mode in [Mode::DryRun, Mode::Guide, Mode::Background, Mode::Drive] {
                            if ui
                                .selectable_value(&mut self.mode, mode, mode_label(mode))
                                .changed()
                            {
                                self.share_accepted = false;
                                self.drive_consent = false;
                            }
                        }
                    });
                if ui.checkbox(&mut self.fake, "Simulated desktop").changed() {
                    self.share_accepted = false;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Private app");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.target)
                            .hint_text("Optional: notepad, calculator, or pid:N")
                            .desired_width(360.0),
                    )
                    .changed()
                {
                    self.share_accepted = false;
                }
            });
        });
        ui.label(
            RichText::new(match crate::effective_mode(&self.config, self.mode) {
                Mode::DryRun => "Plan and show commands. Input stays off.",
                Mode::Guide => "Explain the next steps. Input stays off.",
                Mode::Background => "Act inside one bound app with UI Automation.",
                Mode::Drive => "Control the pointer and keyboard. Your input takes over.",
            })
            .small()
            .color(Color32::GRAY),
        );
        if self.config.dry_run {
            ui.colored_label(
                Color32::LIGHT_BLUE,
                "Configuration forces Dry run. Mouse and keyboard input stay off.",
            );
        }
        ui.add_space(12.0);
        let destinations = sharing_destinations(&self.config);
        let mut live_config = self.config.clone();
        live_config.provider = self.config.live_provider.clone();
        let live_destination =
            freefall_runtime::providers::provider_destination(&live_config).unwrap_or_else(|e| e);
        let capture = if self.fake {
            "a fixture screenshot".to_string()
        } else if self.target.trim().is_empty() {
            "your screen".into()
        } else {
            format!("only the windows of {}", self.target.trim())
        };
        ui.group(|ui|{
            ui.label(format!("Shares {capture} and the task. {destinations} Live uses {live_destination}. Sharing continues until Stop or Esc twice."));
            if ui.checkbox(&mut self.share_accepted,"I accept this sharing for the next session").changed() {
                self.accepted_disclosure=self.share_accepted.then(||self.disclosure());
            }
            if self.mode==Mode::Drive{ui.checkbox(&mut self.drive_consent,"Allow Drive to control this computer for this session");}
            if ui.add_enabled(self.session.is_none(),egui::Checkbox::new(&mut self.allow_mcp,"Allow local MCP tools to use this shared session")).changed() { self.share_accepted=false; }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.session.is_none() && !self.request.trim().is_empty(),
                    egui::Button::new("▶  Run task").min_size(egui::vec2(130.0, 36.0)),
                )
                .clicked()
            {
                self.start_request();
            }
            if ui
                .add_enabled(self.session.is_none(), egui::Button::new("Start sharing"))
                .clicked()
            {
                self.start_session(false, false);
            }
            if self.session.is_some() {
                if ui
                    .button(if self.live_on {
                        "End Live sharing"
                    } else if self.paused {
                        "Resume"
                    } else {
                        "Pause"
                    })
                    .clicked()
                {
                    if self.live_on {
                        self.stop();
                    } else {
                        self.paused = !self.paused;
                        self.send(if self.paused {
                            DesktopCommand::Pause
                        } else {
                            DesktopCommand::Resume
                        });
                    }
                }
                if ui
                    .button(RichText::new("■  Stop").color(Color32::LIGHT_RED))
                    .clicked()
                {
                    self.stop();
                }
            }
        });
        if !self.answer.is_empty() {
            ui.add_space(12.0);
            ui.group(|ui| {
                ui.label(RichText::new(&self.answer).size(17.0));
            });
        }
        ui.add_space(12.0);
        ui.separator();
        ui.label("Activity");
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .max_height(230.0)
            .show(ui, |ui| {
                for line in &self.lines {
                    ui.monospace(line);
                }
            });
    }

    fn voice_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Voice");
        ui.label("Record a request, review the transcript, then run it from Task.");
        ui.small(
            "Ctrl+Space toggles recording while Freefall is running. The tray menu also has Stop.",
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label("Speech provider");
            ui.text_edit_singleline(&mut self.config.stt);
        });
        ui.horizontal(|ui| {
            ui.label("Language");
            ui.add(
                egui::TextEdit::singleline(&mut self.config.stt_language)
                    .hint_text("Auto, or an ISO code such as en")
                    .desired_width(200.0),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Local transcription URL");
            ui.text_edit_singleline(&mut self.config.stt_local_url);
        });
        ui.horizontal(|ui| {
            ui.label("Live end-of-speech pause, milliseconds");
            ui.add(egui::DragValue::new(&mut self.config.end_of_speech_pause_ms).range(100..=5000));
        });
        ui.label("Local parakeet, canary, and whisper models run on this computer. whisper-local uses a loopback server. Other speech providers receive microphone audio.");
        ui.add_space(15.0);
        if self.live_on {
            ui.colored_label(Color32::LIGHT_GREEN, "● Live microphone and screen session");
            if ui.button("Stop Live").clicked() {
                self.stop();
            }
        } else if self.recording.is_some() {
            let seconds = self.recording_since.map_or(0, |t| t.elapsed().as_secs());
            ui.colored_label(
                Color32::LIGHT_RED,
                format!("● Recording — {seconds}s / 120s"),
            );
            if ui.button("Finish recording").clicked() {
                self.end_recording();
            }
            if ui.button("Discard recording").clicked() {
                self.recording.take();
                self.recording_since = None;
                self.status = "Recording discarded.".into();
            }
        } else if ui
            .add_enabled(
                !self.speech_busy && !self.model_busy,
                egui::Button::new("● Record microphone"),
            )
            .clicked()
        {
            self.begin_recording();
        }
        if self.speech_busy {
            ui.spinner();
        }
        ui.add_space(15.0);
        ui.collapsing("On-device speech models", |ui| {
            ui.label("Download weights once, then select Use. Model downloads range from about 250 MB to 1.1 GB.");
            let rows: Vec<_> = self.models.iter().map(|model|(model.spec.clone(),model.label.clone(),model.installed,model.problem.clone())).collect();
            for (spec,label,installed,problem) in rows {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.small(&spec);
                    if installed {
                        if ui.button("Use").clicked() { self.config.stt=spec.clone(); self.status="Speech model selected. Save settings to keep it.".into(); }
                        if ui.add_enabled(!self.model_busy && !self.speech_busy && self.recording.is_none(),egui::Button::new("Remove")).clicked() { self.model_operation(spec.clone(),false); }
                    } else if ui.add_enabled(!self.model_busy && !self.speech_busy && self.recording.is_none(),egui::Button::new("Download")).clicked() { self.model_operation(spec.clone(),true); }
                });
                if let Some(problem) = problem { ui.small(problem); }
            }
            if self.model_busy { ui.spinner(); ui.label("Model operation running. Stop cancels a download."); }
        });
        ui.add_space(15.0);
        if ui
            .checkbox(
                &mut self.saved.speak_answers,
                "Read answers aloud with the Windows system voice",
            )
            .changed()
        {
            self.persist();
        }
        if ui.button("Stop speaking").clicked() {
            self.speaker.stop();
            if let Some(player) = &self.player {
                player.clear();
            }
        }
        ui.add_space(20.0);
        ui.separator();
        ui.heading("Live conversation");
        ui.horizontal(|ui| {
            ui.label("Realtime model");
            ui.text_edit_singleline(&mut self.config.live_provider);
        });
        ui.label("Uses the mode and sharing selection in Task. Accept its sharing details first. Live sends microphone chunks and screen updates until Stop.");
        if ui
            .add_enabled(
                !self.live_on
                    && self.session.is_none()
                    && !self.speech_busy
                    && !self.model_busy
                    && self.recording.is_none(),
                egui::Button::new("Start Live"),
            )
            .clicked()
        {
            self.start_session(false, true);
        }
    }

    fn model_operation(&mut self, spec: String, download: bool) {
        if self.model_busy || self.speech_busy || self.recording.is_some() {
            return;
        }
        self.model_busy = true;
        self.job_generation = self.job_generation.wrapping_add(1);
        let generation = self.job_generation;
        self.job_cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.job_cancel.clone();
        let config = self.config.clone();
        let tx = self.job_tx.clone();
        self.status = format!(
            "{} {spec}…",
            if download { "Downloading" } else { "Removing" }
        );
        std::thread::spawn(move || {
            let result = if download {
                freefall_runtime::speech_models::download_model(
                    &config,
                    &spec,
                    &cancel,
                    &mut |_, _| {},
                )
                .map(|_| ())
            } else {
                freefall_runtime::speech_models::remove_model(&spec)
            };
            let _ = tx.send(JobEvent::Model { generation, result });
        });
    }

    fn fetch_models(&mut self) {
        if self.models_busy {
            return;
        }
        let vendor = canonical_vendor(
            self.config
                .provider
                .split(':')
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(""),
        );
        if vendor == "codex" {
            self.models_error = Some(
                "Codex lists models through its installed app-server; use Check Codex instead."
                    .into(),
            );
            return;
        }
        self.models_busy = true;
        self.models_error = None;
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        let config = self.config.clone();
        let provider = vendor.to_owned();
        let tx = self.job_tx.clone();
        std::thread::spawn(move || {
            let result = freefall_runtime::providers::list_models(&config);
            let _ = tx.send(JobEvent::Models {
                generation,
                provider,
                result,
            });
        });
    }

    fn probe_codex(&mut self) {
        if self.codex_busy {
            return;
        }
        self.codex_busy = true;
        self.codex_status = None;
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        let config = self.config.clone();
        let tx = self.job_tx.clone();
        std::thread::spawn(move || {
            let result = freefall_runtime::codex::diagnose(&config);
            let _ = tx.send(JobEvent::Codex { generation, result });
        });
    }

    fn probe_connection(&mut self) {
        if self.connection_busy {
            return;
        }
        self.connection_busy = true;
        self.connection_result = None;
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        let config = self.config.clone();
        let tx = self.job_tx.clone();
        std::thread::spawn(move || {
            let result = probe_connection(&config);
            let _ = tx.send(JobEvent::Connection { generation, result });
        });
    }

    fn save_api_key(&mut self) {
        let vendor = self.key_vendor.trim().to_owned();
        if vendor.is_empty() {
            self.status = "Vendor is required.".into();
            return;
        }
        match credentials::write(&vendor, self.key_value.trim()) {
            Ok(()) => {
                self.secrets.push(self.key_value.trim().to_owned());
                self.refresh_secrets();
                self.key_value.clear();
                self.show_key = false;
                self.refresh_setup_readiness();
                self.status = format!("Key saved for {vendor} in Credential Manager.");
            }
            Err(e) => self.status = e,
        }
    }

    fn remove_api_key(&mut self) {
        match credentials::delete(self.key_vendor.trim()) {
            Ok(()) => {
                self.refresh_secrets();
                self.refresh_setup_readiness();
                self.status = "Saved key removed.".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn paste_api_key(&mut self) {
        match crate::clipboard::read_for_button() {
            Ok(Some(text)) => {
                self.key_value = text;
                self.show_key = true;
                self.status = "Pasted into the key field.".into();
            }
            Ok(None) => self.status = "Clipboard is empty.".into(),
            Err(e) => self.status = e,
        }
    }

    fn refresh_setup_readiness(&mut self) {
        if setup_ready(&self.config) {
            self.tab = Tab::Task;
        }
    }

    fn select_preset(&mut self, preset: &'static Preset) {
        let provider = if preset.model.is_empty() {
            format!("{}:", preset.vendor)
        } else {
            format!("{}:{}", preset.vendor, preset.model)
        };
        self.config.provider = provider;
        self.setup_vendor = preset.vendor.to_owned();
        self.setup_model = preset.model.to_owned();
        self.model_provider = preset.model.to_owned();
        let settings = self.config.provider_settings(preset.vendor).ok();
        self.endpoint_vendor = preset.vendor.to_owned();
        self.endpoint_value = settings
            .as_ref()
            .map(|s| s.base_url.clone())
            .unwrap_or_default();
        self.endpoint_key_env = settings
            .as_ref()
            .map(|s| s.api_key_env.clone())
            .unwrap_or_default();
        self.endpoint_require_key = settings.as_ref().map(|s| s.require_key).unwrap_or(true);
        self.share_accepted = false;
        self.refresh_setup_readiness();
        self.status = format!("{} ready. Add an API key if needed.", preset.label);
    }

    fn save_setup(&mut self) {
        let provider = if self.setup_model.is_empty() {
            format!("{}:", self.setup_vendor)
        } else {
            format!("{}:{}", self.setup_vendor, self.setup_model)
        };
        self.config.provider = provider;
        let settings = ProviderConfig {
            base_url: self.endpoint_value.trim().into(),
            api_key_env: self.endpoint_key_env.trim().into(),
            require_key: self.endpoint_require_key,
        };
        match self
            .config
            .set_provider_settings(&self.setup_vendor, settings)
        {
            Ok(()) => {
                self.share_accepted = false;
                self.refresh_setup_readiness();
                self.save_config();
                self.status = "Setup saved. Provider is ready.".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn save_config(&mut self) {
        match self.config.save(&self.config_path) {
            Ok(()) => self.status = "Settings saved.".into(),
            Err(e) => self.status = e,
        }
    }

    fn history_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("History");
        if ui
            .checkbox(
                &mut self.saved.remember_history,
                "Remember requests and summaries on this computer",
            )
            .changed()
        {
            self.persist();
        }
        ui.label("Screen frames and audio are not saved here. Known API keys are redacted from request text and summaries.");
        if ui.button("Clear history").clicked() {
            self.saved.history.clear();
            self.persist();
        }
        ui.separator();
        let items = self.saved.history.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for item in items {
                ui.group(|ui| {
                    ui.label(RichText::new(&item.request).strong());
                    ui.small(format!(
                        "{} · {} · {}",
                        item.state,
                        item.mode,
                        item.target.as_deref().unwrap_or("screen")
                    ));
                    if !item.summary.is_empty() {
                        ui.label(&item.summary);
                    }
                    if ui
                        .add_enabled(self.session.is_none(), egui::Button::new("Review request"))
                        .clicked()
                    {
                        self.request = item.request;
                        self.target = item.target.unwrap_or_default();
                        self.mode = Mode::DryRun;
                        self.share_accepted = false;
                        self.tab = Tab::Task;
                    }
                });
            }
        });
    }

    fn saved_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Recorded routines");
        ui.label("Portable element steps use fresh accessibility identities. Coordinates and arbitrary typed values are never saved.");
        if let Some(plan) = self.routine_candidate.clone() {
            ui.group(|ui| {
                ui.label(format!(
                    "Candidate: {} ({} steps)",
                    plan.request,
                    plan.steps.len()
                ));
                ui.text_edit_singleline(&mut self.routine_name);
                if ui
                    .add_enabled(self.session.is_none(), egui::Button::new("Save candidate"))
                    .clicked()
                {
                    let routine = freefall_protocol::brain::Routine {
                        name: self.routine_name.trim().into(),
                        plan,
                    };
                    self.save_recorded_routine(routine);
                }
                if ui.button("Discard candidate").clicked() {
                    self.routine_candidate = None;
                }
            });
        }
        let routines = self.saved.recorded_routines.clone();
        for (index, routine) in routines.iter().enumerate() {
            ui.group(|ui| {
                ui.label(RichText::new(&routine.name).strong());
                ui.small(format!(
                    "{} · {} steps",
                    routine.plan.target,
                    routine.plan.steps.len()
                ));
                ui.label(&routine.plan.request);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.session.is_none(), egui::Button::new("Review run"))
                        .clicked()
                    {
                        self.target = routine.plan.target.clone();
                        self.request = format!("run {}", routine.name);
                        self.share_accepted = false;
                        self.tab = Tab::Task;
                    }
                    if ui.button("Edit JSON").clicked() {
                        self.routine_json =
                            serde_json::to_string_pretty(routine).unwrap_or_default();
                    }
                    if ui
                        .add_enabled(self.session.is_none(), egui::Button::new("Delete routine"))
                        .clicked()
                    {
                        self.saved.recorded_routines.remove(index);
                        self.persist();
                    }
                });
            });
        }
        ui.collapsing("Routine plan editor",|ui|{
            ui.label("Paste or edit a named protocol routine: name and plan containing request, target and steps.");
            ui.add(egui::TextEdit::multiline(&mut self.routine_json).code_editor().desired_rows(8).desired_width(f32::INFINITY));
            if ui.add_enabled(self.session.is_none(),egui::Button::new("Validate and save routine")).clicked(){
                if self.routine_json.len()>128*1024{self.status="Routine JSON exceeds 128 KiB.".into();}
                else{match serde_json::from_str(&self.routine_json){Ok(routine)=>self.save_recorded_routine(routine),Err(error)=>self.status=format!("Invalid routine JSON: {error}")}}
            }
        });
        ui.separator();
        ui.heading("Saved requests");
        ui.label("Named requests rerun through the planner against a fresh screen.");
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut self.routine_name);
        });
        ui.label("The current Task request and Private app are saved together.");
        if ui.button("Save current request").clicked() {
            let routine = Routine {
                name: self.routine_name.trim().into(),
                target: self.target.trim().into(),
                request: self.request.trim().into(),
            };
            match self.saved.add_routine(routine) {
                Ok(()) => {
                    self.persist();
                    self.status = "Request saved.".into();
                }
                Err(e) => self.status = e,
            }
        }
        ui.separator();
        let routines = self.saved.routines.clone();
        let mut delete = None;
        for (index, routine) in routines.iter().enumerate() {
            ui.group(|ui| {
                ui.label(RichText::new(&routine.name).strong());
                ui.small(&routine.target);
                ui.label(&routine.request);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.session.is_none(), egui::Button::new("Review"))
                        .clicked()
                    {
                        self.request = routine.request.clone();
                        self.target = routine.target.clone();
                        self.share_accepted = false;
                        self.tab = Tab::Task;
                    }
                    if ui.button("Remove").clicked() {
                        delete = Some(index);
                    }
                });
            });
        }
        if let Some(index) = delete {
            self.saved.routines.remove(index);
            self.persist();
        }
    }

    fn save_recorded_routine(&mut self, routine: freefall_protocol::brain::Routine) {
        self.refresh_secrets();
        let mut rows = self.saved.recorded_routines.clone();
        let normalized = |text: &str| {
            text.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        if let Some(old) = rows
            .iter_mut()
            .find(|row| normalized(&row.name) == normalized(&routine.name))
        {
            *old = routine;
        } else {
            rows.push(routine);
        }
        match freefall_brain::validate_routines(&rows, &self.secrets) {
            Ok(()) => {
                self.saved.recorded_routines = rows;
                self.routine_candidate = None;
                self.persist();
                self.status =
                    "Routine saved. It will be sent when the next shared session starts.".into();
            }
            Err(error) => self.status = error,
        }
    }

    fn notes_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Per-app notes");
        ui.label(
            "Instructions attached to one named app. Five notes per app, 200 characters each.",
        );
        ui.horizontal(|ui| {
            ui.label("App");
            ui.text_edit_singleline(&mut self.note_app);
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.note_text)
                .hint_text("A short instruction")
                .desired_width(f32::INFINITY),
        );
        if ui.button("Add note").clicked() {
            match self.saved.add_note(&self.note_app, &self.note_text) {
                Ok(()) => {
                    self.note_text.clear();
                    self.persist();
                }
                Err(e) => self.status = e,
            }
        }
        ui.separator();
        let notes = self.saved.app_notes.clone();
        let mut remove = None;
        for (app, lines) in notes {
            ui.group(|ui| {
                ui.label(RichText::new(&app).strong());
                for line in lines {
                    ui.label(line);
                }
                if ui.button("Remove these notes").clicked() {
                    remove = Some(app);
                }
            });
        }
        if let Some(app) = remove {
            self.saved.app_notes.remove(&app);
            self.persist();
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings");
        ui.label("Changes apply to the next session. Keys live in Windows Credential Manager.");
        egui::Grid::new("settings")
            .num_columns(2)
            .spacing([20.0, 10.0])
            .show(ui, |ui| {
                ui.label("Planner");
                ui.text_edit_singleline(&mut self.config.provider);
                ui.end_row();
                ui.label("Decider");
                ui.text_edit_singleline(&mut self.config.decider);
                ui.end_row();
                ui.label("Use model decider");
                ui.checkbox(&mut self.config.decider_enabled, "Enabled");
                ui.end_row();
                ui.label("Rehearse every action");
                ui.checkbox(&mut self.config.dry_run, "Dry run: input disabled");
                ui.end_row();
                ui.label("Confirm sensitive actions");
                ui.checkbox(&mut self.config.confirmations, "Ask before acting");
                ui.end_row();
                ui.label("Planner temperature");
                ui.add(
                    egui::DragValue::new(&mut self.config.temperature)
                        .speed(0.05)
                        .range(0.0..=2.0),
                );
                ui.end_row();
                ui.label("Max turns");
                ui.add(egui::DragValue::new(&mut self.config.max_turns).range(1..=1000));
                ui.end_row();
                ui.label("Max response tokens");
                ui.add(egui::DragValue::new(&mut self.config.max_tokens).range(64..=32768));
                ui.end_row();
                ui.label("Request timeout, seconds");
                ui.add(
                    egui::DragValue::new(&mut self.config.request_timeout_seconds).range(5..=600),
                );
                ui.end_row();
                ui.label("Session timeout, seconds");
                ui.add(
                    egui::DragValue::new(&mut self.config.session_timeout_seconds).range(1..=3600),
                );
                ui.end_row();
                ui.label("JPEG quality");
                ui.add(egui::DragValue::new(&mut self.config.jpeg_quality).range(1..=100));
                ui.end_row();
                ui.label("Retained screen frames");
                ui.add(egui::DragValue::new(&mut self.config.max_frames_in_memory).range(1..=16));
                ui.end_row();
            });
        ui.small("Select provider:model. Registered custom providers use OpenAI-compatible routing; model names can contain more colons.");
        if ui.button("Use NVIDIA vision endpoint").clicked() {
            self.config.provider = "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b".into();
            self.config.decider = "local".into();
            self.share_accepted = false;
            self.status =
                "NVIDIA selected. Set NVIDIA_API_KEY or save the nvidia key below.".into();
        }
        ui.small("NVIDIA labels this endpoint available for free prototyping. An account/key and provider limits apply.");
        ui.collapsing("Hidden applications", |ui| {
            ui.label("One process name or window-title fragment per line. Matching windows are masked before transmission.");
            if ui.add(egui::TextEdit::multiline(&mut self.hidden_apps_text).desired_rows(3)).changed() {
                self.config.hidden_apps = self.hidden_apps_text.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
                self.share_accepted = false;
            }
        });
        ui.collapsing("Codex CLI",|ui|{
            ui.label("Use an installed Codex CLI with its existing login. Select codex:MODEL as the planner.");
            ui.label("Absolute path to codex.exe");
            ui.text_edit_singleline(&mut self.config.codex_bin);
            ui.label("Working folder (blank uses Freefall's separate Codex folder)");
            ui.text_edit_singleline(&mut self.config.codex_workdir);
        });
        ui.add_space(10.0);
        ui.group(|ui| {
            ui.label("API key");
            ui.horizontal(|ui| {
                ui.label("Vendor");
                ui.text_edit_singleline(&mut self.key_vendor);
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.key_value)
                    .password(true)
                    .hint_text("Paste a key; it is not written to config")
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                if ui.button("Save key").clicked() {
                    match credentials::write(self.key_vendor.trim(), self.key_value.trim()) {
                        Ok(()) => {
                            self.secrets.push(self.key_value.trim().to_owned());
                            self.refresh_secrets();
                            self.key_value.clear();
                            self.status = "Key saved in Windows Credential Manager.".into();
                        }
                        Err(e) => self.status = e,
                    }
                }
                if ui.button("Remove saved key").clicked() {
                    match credentials::delete(self.key_vendor.trim()) {
                        Ok(()) => {
                            self.refresh_secrets();
                            self.status = "Saved key removed.".into();
                        }
                        Err(e) => self.status = e,
                    }
                }
            });
        });
        ui.add_space(10.0);
        ui.group(|ui| {
            ui.label("Provider registry");
            ui.horizontal(|ui| {
                ui.label("Vendor");
                ui.text_edit_singleline(&mut self.endpoint_vendor);
            });
            ui.label("API base URL");
            ui.text_edit_singleline(&mut self.endpoint_value);
            ui.label("Key environment variable name");
            ui.text_edit_singleline(&mut self.endpoint_key_env);
            ui.checkbox(&mut self.endpoint_require_key, "Require an API key");
            ui.horizontal(|ui| {
                if ui.button("Load provider").clicked() {
                    match self.config.provider_settings(self.endpoint_vendor.trim()) {
                        Ok(settings) => {
                            self.endpoint_value = settings.base_url;
                            self.endpoint_key_env = settings.api_key_env;
                            self.endpoint_require_key = settings.require_key;
                            self.status = "Provider loaded.".into();
                        }
                        Err(error) => self.status = error,
                    }
                }
                if ui.button("Apply provider").clicked() {
                    let settings = ProviderConfig {
                        base_url: self.endpoint_value.trim().into(),
                        api_key_env: self.endpoint_key_env.trim().into(),
                        require_key: self.endpoint_require_key,
                    };
                    match self
                        .config
                        .set_provider_settings(self.endpoint_vendor.trim(), settings)
                    {
                        Ok(()) => {
                            self.share_accepted = false;
                            self.refresh_secrets();
                            self.status = "Provider changed. Save settings to keep it.".into();
                        }
                        Err(error) => self.status = error,
                    }
                }
            });
        });
        ui.collapsing("Pointer lane",|ui|{
            ui.label("Dexter is optional. Keep off unless a compatible pointer endpoint is configured. The lane requires a private target app and uses the same action approvals.");
            ui.text_edit_singleline(&mut self.config.pointer);
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("Save settings").clicked() {
                match self.config.save(&self.config_path) {
                    Ok(()) => {
                        self.share_accepted = false;
                        self.status = "Settings saved.".into();
                    }
                    Err(e) => self.status = e,
                }
            }
            if ui.button("Reload settings").clicked() {
                match Config::load(Some(&self.config_path)) {
                    Ok(c) => {
                        self.config = c;
                        self.hidden_apps_text = self.config.hidden_apps.join("\n");
                        self.refresh_secrets();
                        self.share_accepted = false;
                        self.status = "Settings reloaded.".into();
                    }
                    Err(e) => self.status = e,
                }
            }
        });
        ui.small(format!("Config: {}", self.config_path.display()));
        ui.small(format!("Desktop data: {}", self.saved_path.display()));
    }
}

impl FreefallApp {
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.style_of(egui::Theme::Dark).visuals.panel_fill != theme::BG {
            theme::apply(&ctx);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            let now = Instant::now();
            if self
                .last_escape
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(700))
            {
                self.stop();
                self.last_escape = None;
            } else {
                self.last_escape = Some(now);
            }
        }
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(214.0);
                theme::page_header(ui, "FREEFALL", "Windows · Rust");
                ui.add_space(8.0);
                let current = self.tab;
                let active = |tab: Tab| current == tab;
                if theme::nav_item(ui, active(Tab::Setup), "Setup", "Provider, keys, models") {
                    self.tab = Tab::Setup;
                }
                if theme::nav_item(ui, active(Tab::Task), "Task", "Requests, modes, run") {
                    self.tab = Tab::Task;
                }
                if theme::nav_item(ui, active(Tab::Voice), "Voice", "Microphone, live session") {
                    self.tab = Tab::Voice;
                }
                if theme::nav_item(ui, active(Tab::History), "History", "Past requests") {
                    self.tab = Tab::History;
                }
                if theme::nav_item(ui, active(Tab::Saved), "Saved", "Routines and requests") {
                    self.tab = Tab::Saved;
                }
                if theme::nav_item(ui, active(Tab::Notes), "App notes", "Per-app instructions") {
                    self.tab = Tab::Notes;
                }
                if theme::nav_item(ui, active(Tab::Settings), "Settings", "Planner and capture") {
                    self.tab = Tab::Settings;
                }
                ui.add_space(16.0);
                theme::section_title(ui, "Session");
                if self.session.is_some() {
                    theme::status_line(ui, "Session active", theme::GREEN);
                    if ui.add(theme::danger_button("Stop")).clicked() {
                        self.stop();
                    }
                } else if ui.add(theme::secondary_button("Start sharing")).clicked() {
                    self.start_session(false, false);
                }
                ui.add_space(12.0);
                theme::muted(
                    ui,
                    if self.tab == Tab::Setup {
                        "Configure a provider before running."
                    } else {
                        "Ready. Pick a provider in Setup."
                    },
                );
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                egui::ScrollArea::vertical()
                    .id_salt("page")
                    .show(ui, |ui| match self.tab {
                        Tab::Setup => self.setup_ui(ui),
                        Tab::Task => self.task_ui(ui),
                        Tab::Voice => self.voice_ui(ui),
                        Tab::History => self.history_ui(ui),
                        Tab::Saved => self.saved_ui(ui),
                        Tab::Notes => self.notes_ui(ui),
                        Tab::Settings => self.settings_ui(ui),
                    });
                ui.add_space(10.0);
                ui.separator();
                ui.label(&self.status);
            });
        });
        if !self.saved.onboarding_complete {
            egui::Window::new("Welcome to Freefall")
                .collapsible(false)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.heading("Your Windows desktop, one request at a time.");
                    ui.label("Start with the simulated desktop and fake:demo. No model key or screen access is needed.");
                    ui.label("Choose a real provider in Setup. Every real session shows what it shares before it starts.");
                    ui.label("Stop ends screen sharing. Esc twice also stops the session. Your input takes over from Drive.");
                    if ui.button("Start with the demo").clicked() {
                        self.saved.onboarding_complete = true;
                        self.request = "Show me a dry run".into();
                        self.persist();
                    }
                });
        }
        if let Some(c) = &self.confirm {
            let id = c.id.clone();
            let summary = c.summary.clone();
            let seconds = c
                .expires
                .saturating_duration_since(Instant::now())
                .as_secs();
            let mut answer = None;
            egui::Window::new("Approval needed")
                .collapsible(false)
                .resizable(false)
                .show(&ctx, |ui| {
                    ui.label(summary);
                    ui.small(format!("Declines automatically in {seconds}s"));
                    ui.horizontal(|ui| {
                        if ui.button("Decline").clicked() {
                            answer = Some(false);
                        }
                        if ui.button("Approve this action").clicked() {
                            answer = Some(true);
                        }
                    });
                });
            if let Some(approved) = answer {
                self.confirm = None;
                self.send(DesktopCommand::Confirm { id, approved });
            }
        }
    }

    fn setup_ui(&mut self, ui: &mut egui::Ui) {
        theme::page_header(
            ui,
            "Setup",
            "Choose a provider, add a key, fetch models, test the connection.",
        );
        ui.add_space(6.0);

        // Quick-setup banner: presets.
        theme::section_title(ui, "Quick setup");
        ui.add_space(4.0);
        egui::Grid::new("presets")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                for preset in PRESETS {
                    let ready = preset.vendor == "codex" || preset.vendor == "fake";
                    let label = if ready {
                        preset.label.to_owned()
                    } else {
                        format!("{} · key needed", preset.label)
                    };
                    if ui.add(theme::primary_button(label)).clicked() {
                        self.select_preset(preset);
                    }
                    ui.label(preset.blurb);
                    ui.end_row();
                }
            });
        ui.add_space(10.0);

        // Provider editor.
        theme::section_title(ui, "Provider");
        ui.add_space(4.0);
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.label("Vendor");
                ui.text_edit_singleline(&mut self.setup_vendor);
            });
            ui.end_row();
            ui.horizontal(|ui| {
                ui.label("Model (blank = default)");
                ui.text_edit_singleline(&mut self.setup_model);
            });
            ui.end_row();
            ui.horizontal(|ui| {
                ui.label("Base URL");
                ui.text_edit_singleline(&mut self.endpoint_value);
            });
            ui.end_row();
            ui.horizontal(|ui| {
                ui.label("Key env var");
                ui.text_edit_singleline(&mut self.endpoint_key_env);
                ui.checkbox(&mut self.endpoint_require_key, "Require key");
            });
            ui.end_row();
            if ui.button("Apply provider").clicked() {
                let settings = ProviderConfig {
                    base_url: self.endpoint_value.trim().into(),
                    api_key_env: self.endpoint_key_env.trim().into(),
                    require_key: self.endpoint_require_key,
                };
                match self
                    .config
                    .set_provider_settings(&self.setup_vendor, settings)
                {
                    Ok(()) => {
                        self.share_accepted = false;
                        self.refresh_setup_readiness();
                        self.status = "Provider applied.".into();
                    }
                    Err(e) => self.status = e,
                }
            }
        });
        ui.add_space(10.0);

        // API key entry.
        theme::section_title(ui, "API key");
        ui.add_space(4.0);
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.label("Vendor");
                ui.text_edit_singleline(&mut self.key_vendor);
            });
            ui.end_row();
            let key_edit = egui::TextEdit::singleline(&mut self.key_value)
                .id(egui::Id::unique("setup-api-key"))
                .password(!self.show_key)
                .hint_text(if self.show_key {
                    "Paste or type a key"
                } else {
                    "••••••••"
                })
                .desired_width(f32::INFINITY);
            ui.add(key_edit);
            ui.end_row();
            ui.horizontal(|ui| {
                if ui
                    .button(if self.show_key { "Hide" } else { "Show" })
                    .clicked()
                {
                    self.show_key = !self.show_key;
                }
                if ui.add(theme::secondary_button("Paste")).clicked() {
                    self.paste_api_key();
                }
                if ui.add(theme::primary_button("Save key")).clicked() {
                    self.save_api_key();
                }
                if ui.add(theme::danger_button("Remove saved key")).clicked() {
                    self.remove_api_key();
                }
            });
            ui.end_row();
        });
        ui.add_space(10.0);

        // Model fetch + Codex check + connection probe.
        theme::section_title(ui, "Test connection");
        ui.add_space(4.0);
        ui.group(|ui| {
            ui.horizontal(|ui| {
                if self.models_busy {
                    ui.spinner();
                }
                if ui.button("Fetch models").clicked() {
                    self.fetch_models();
                }
                if ui.button("Check Codex").clicked() {
                    self.probe_codex();
                }
                if ui.button("Probe connection").clicked() {
                    self.probe_connection();
                }
            });
            ui.end_row();
            if let Some(err) = &self.models_error {
                ui.colored_label(theme::RED, format!("Models: {err}"));
                ui.end_row();
            }
            if !self.model_list.is_empty() {
                ui.label("Models:");
                ui.end_row();
                for model in &self.model_list {
                    ui.small(model);
                    ui.end_row();
                }
            }
            if let Some(status) = &self.codex_status {
                let line = match status {
                    Ok(msg) => format!("Codex: {msg}"),
                    Err(err) => format!("Codex: {err}"),
                };
                let color = match status {
                    Ok(_) => theme::GREEN,
                    Err(_) => theme::RED,
                };
                theme::status_line(ui, &line, color);
                ui.end_row();
            }
            if let Some(result) = &self.connection_result {
                let line = match result {
                    Ok(msg) => format!("Connection: {msg}"),
                    Err(err) => format!("Connection: {err}"),
                };
                let color = match result {
                    Ok(_) => theme::GREEN,
                    Err(_) => theme::RED,
                };
                theme::status_line(ui, &line, color);
                ui.end_row();
            }
            if self.connection_busy || self.codex_busy {
                ui.spinner();
                ui.label("Probing…");
            }
        });
        ui.add_space(10.0);

        // Save.
        ui.horizontal(|ui| {
            if ui.add(theme::primary_button("Save setup")).clicked() {
                self.save_setup();
            }
            if ui.add(theme::secondary_button("Save settings")).clicked() {
                self.save_config();
            }
        });
        ui.small(format!("Config: {}", self.config_path.display()));
    }
}

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "Dry run",
        Mode::Guide => "Guide",
        Mode::Background => "Background",
        Mode::Drive => "Drive",
    }
}

pub(crate) fn sharing_destinations(config: &Config) -> String {
    let destination = |spec: &str| {
        let mut lane = config.clone();
        lane.provider = spec.to_owned();
        freefall_runtime::providers::provider_destination(&lane)
            .unwrap_or_else(|error| format!("unavailable ({error})"))
    };
    let decider = if !config.decider_enabled {
        "disabled; deterministic checks remain local".into()
    } else if config.decider.is_empty() || config.decider == "local" {
        "on-device checks; no network".into()
    } else {
        destination(&config.decider)
    };
    let pointer = match config.pointer.trim() {
        "" | "off" => "off".into(),
        spec => {
            let (vendor, rest) = spec.split_once(':').unwrap_or((spec, ""));
            let raw = if !rest.is_empty() {
                Some(rest.to_owned())
            } else {
                std::env::var("FREEFALL_DEXTER_URL")
                    .ok()
                    .filter(|url| !url.is_empty())
                    .or_else(|| {
                        config
                            .extra
                            .get("dexter_url")
                            .and_then(|url| url.as_str())
                            .map(str::to_owned)
                    })
            };
            raw.filter(|_| vendor == "dexter")
                .and_then(|url| reqwest::Url::parse(&url).ok())
                .filter(|url| {
                    matches!(url.scheme(), "ws" | "wss")
                        && url.host_str().is_some()
                        && url.path() == "/ws"
                        && url.query().is_none()
                        && url.fragment().is_none()
                        && url.username().is_empty()
                        && url.password().is_none()
                })
                .map(|url| url.origin().ascii_serialization())
                .unwrap_or_else(|| "unavailable (invalid or missing Dexter endpoint)".into())
        }
    };
    format!(
        "Planner: {}. Safety/completion decider: {decider}. Pointer: {pointer}.",
        destination(&config.provider)
    )
}

impl eframe::App for FreefallApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.platform_events(ctx);
        self.drain();
        match crate::clipboard::handle_shortcuts(ctx, &mut || crate::clipboard::read_text()) {
            crate::clipboard::ClipboardAction::Unavailable(error) => self.status = error,
            crate::clipboard::ClipboardAction::Empty if self.status.is_empty() => {
                self.status = "Clipboard is empty.".into();
            }
            crate::clipboard::ClipboardAction::Empty => {}
            _ => {}
        }
        ctx.request_repaint_after(Duration::from_millis(60));
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop();
        self.persist();
    }
}

pub fn default_path() -> PathBuf {
    default_config_path()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> FreefallApp {
        let mut app = FreefallApp::with_devices(
            Config::default(),
            std::env::temp_dir().join("freefall-headless-config.toml"),
            crate::platform::DesktopIntegration::disconnected(),
            Speaker::disconnected(),
        );
        app.saved = Saved::default();
        app.saved_path = std::env::temp_dir()
            .join(format!(
                "freefall-headless-{}",
                freefall_client_core::owner::random_hex().unwrap()
            ))
            .join("state.json");
        app
    }
    #[test]
    fn all_desktop_pages_and_confirmation_render_without_devices_or_capture() {
        let mut app = app();
        app.saved = Saved::default();
        app.confirm = Some(Confirmation {
            id: "fixture".into(),
            summary: "Approve fixture action".into(),
            expires: Instant::now() + Duration::from_secs(30),
        });
        let ctx = egui::Context::default();
        for tab in [
            Tab::Setup,
            Tab::Task,
            Tab::Voice,
            Tab::History,
            Tab::Saved,
            Tab::Notes,
            Tab::Settings,
        ] {
            app.tab = tab;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| app.draw(ui),
            );
            assert!(!output.shapes.is_empty());
            output.textures_delta.clear();
            assert!(app.session.is_none());
            assert!(app.brain.is_none());
            assert!(app.recording.is_none());
        }
    }
    #[test]
    fn disclosure_change_refuses_start_and_late_transcript_cannot_replace_request() {
        let mut app = app();
        app.saved = Saved::default();
        app.request = "original".into();
        app.share_accepted = true;
        app.accepted_disclosure = Some(app.disclosure());
        app.config.provider = "openai:test".into();
        app.start_request();
        assert!(app.session.is_none());
        assert!(!app.share_accepted);
        let generation = app.job_generation;
        app.stop();
        app.job_tx
            .send(JobEvent::Transcript {
                generation,
                result: Ok("late text".into()),
            })
            .unwrap();
        app.drain();
        assert_eq!(app.request, "original");
        assert!(!app.speech_busy);
    }

    #[test]
    fn starting_a_session_cannot_revive_a_cancelled_background_job() {
        let mut app = app();
        let old_job = app.job_cancel.clone();
        app.share_accepted = true;
        app.accepted_disclosure = Some(app.disclosure());
        app.start_session(false, false);
        assert!(app.session.is_some(), "{}", app.status);
        assert!(old_job.load(Ordering::Acquire));
        assert!(!Arc::ptr_eq(&old_job, &app.job_cancel));
        assert!(!app.job_cancel.load(Ordering::Acquire));
        app.stop();
        assert!(old_job.load(Ordering::Acquire));
    }

    #[test]
    fn sharing_notice_names_each_screen_recipient_without_url_credentials() {
        let mut config = Config {
            provider: "ollama:test".into(),
            decider: "gemini:test".into(),
            pointer: "dexter:wss://pointer.example:9443/ws".into(),
            ..Default::default()
        };
        let notice = sharing_destinations(&config);
        assert!(notice.contains("Planner: http://localhost:11434"));
        assert!(notice.contains("decider: https://generativelanguage.googleapis.com"));
        assert!(notice.contains("Pointer: wss://pointer.example:9443"));
        config.pointer = "dexter:wss://user:never-disclose-this@pointer.example/ws".into();
        let notice = sharing_destinations(&config);
        assert!(!notice.contains("never-disclose-this"));
        assert!(notice.contains("invalid or missing Dexter endpoint"));
    }

    #[test]
    fn fresh_and_removed_keys_stay_redacted_from_logs_and_history() {
        let mut app = app();
        let secret = "amberstationweather";
        app.config
            .keys
            .insert("fixture-vendor".into(), secret.into());
        for _ in 0..4 {
            app.log(format!("value {secret}"));
        }
        assert!(app.lines.iter().all(|line| !line.contains(secret)));
        assert_eq!(
            app.secrets
                .iter()
                .filter(|key| key.as_str() == secret)
                .count(),
            1
        );
        app.config.keys.remove("fixture-vendor");
        app.refresh_secrets();
        app.saved.remember_history = true;
        app.request_started = Some((format!("use {secret}"), None, "Dry run".into()));
        app.answer = format!("value {secret}");
        app.finish_history("done");
        let saved = std::fs::read_to_string(&app.saved_path).unwrap();
        assert!(!saved.contains(secret));
        std::fs::remove_file(&app.saved_path).unwrap();
        std::fs::remove_dir(app.saved_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn routine_editor_rechecks_newly_configured_keys_before_persisting() {
        let mut app = app();
        let secret = "amberstationweather";
        app.config
            .keys
            .insert("fixture-vendor".into(), secret.into());
        app.save_recorded_routine(freefall_protocol::brain::Routine {
            name: "Fixture".into(),
            plan: freefall_protocol::brain::RoutinePlan {
                request: "find notebooks".into(),
                target: "notepad".into(),
                steps: vec![freefall_protocol::brain::RoutineStep {
                    action: freefall_protocol::brain::RoutineAction::Press,
                    role: Some("button".into()),
                    label: Some(secret.into()),
                    word: None,
                }],
            },
        });
        assert!(app.saved.recorded_routines.is_empty());
        assert!(!app.saved_path.exists());
        assert!(app.status.contains("public label"));
    }

    #[test]
    fn configured_dry_run_overrides_drive_before_starting_a_session() {
        let mut app = app();
        app.mode = Mode::Drive;
        app.config.dry_run = true;
        app.drive_consent = false;
        app.share_accepted = true;
        app.accepted_disclosure = Some(app.disclosure());
        app.start_session(false, false);
        assert!(app.session.is_some(), "{}", app.status);
        assert_eq!(
            crate::effective_mode(&app.config, Mode::Drive),
            Mode::DryRun
        );
        app.stop();
    }

    #[test]
    fn disabled_decider_has_no_remote_sharing_destination() {
        let config = Config {
            decider: "gemini:test".into(),
            decider_enabled: false,
            ..Default::default()
        };
        let disclosure = sharing_destinations(&config);
        assert!(disclosure.contains("disabled; deterministic checks remain local"));
        assert!(!disclosure.contains("generativelanguage.googleapis.com"));
    }

    #[test]
    fn setup_page_renders_and_ctrl_v_pastes_into_api_key_field() {
        let mut app = app();
        app.tab = Tab::Setup;
        let ctx = egui::Context::default();
        let id = egui::Id::unique("setup-api-key");
        // Focus the field first.
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 720.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.ctx().memory_mut(|m| m.request_focus(id));
                app.draw(ui);
            },
        );
        output.textures_delta.clear();
        let payload = "sk-live-testpaste123\r\n";
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(960.0, 720.0),
            )),
            events: vec![egui::Event::Key {
                key: egui::Key::V,
                physical_key: Some(egui::Key::V),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let mut reader = || -> Result<Option<String>, String> {
                Ok(Some(crate::clipboard::normalize_text(payload)))
            };
            let _ = crate::clipboard::handle_shortcuts(ui.ctx(), &mut reader);
            app.draw(ui);
        });
        output.textures_delta.clear();
        // Single-line paste flattens the newline to a space.
        assert_eq!(app.key_value, "sk-live-testpaste123 ");
    }
}
