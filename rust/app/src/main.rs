mod audio;
mod mcp;
mod mcp_http;
mod platform;
mod store;
mod ui;

use std::io::{self, BufRead, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use freefall_desktop_core::{CaptureOptions, DesktopCommand, DesktopEvent, Mode, SessionOptions};
use freefall_runtime::{Config, providers};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    name = "freefall",
    version,
    about = "Freefall native Rust desktop and voice agent for Windows"
)]
struct Cli {
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[arg(long, global = true)]
    provider: Option<String>,
    #[arg(long, global = true)]
    decider: Option<String>,
    /// Force rehearsal mode regardless of the input mode selected for a task.
    #[arg(long, global = true)]
    dry_run: bool,
    #[arg(long, global = true)]
    stt: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the Windows desktop application.
    Gui,
    /// Run one request with the native brain and desktop client.
    Run {
        #[arg(long)]
        text: Option<String>,
        #[arg(long)]
        voice_file: Option<PathBuf>,
        #[arg(long, default_value = "dry-run")]
        mode: String,
        #[arg(long = "private")]
        target: Option<String>,
        #[arg(long)]
        fake: bool,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        drive_consent: bool,
        #[arg(long, default_value_t = 180)]
        seconds: u64,
    },
    /// Serve the native v1 brain on loopback.
    #[command(alias = "serve")]
    Brain {
        #[arg(long, default_value = "127.0.0.1:8765")]
        listen: SocketAddr,
    },
    /// Check configuration and optional model access without screen capture.
    Doctor {
        #[arg(long)]
        ping: bool,
    },
    /// List models from the configured endpoint.
    Models,
    /// List, download, or remove on-device ONNX speech models.
    SpeechModels {
        #[command(subcommand)]
        action: Option<SpeechModelCommand>,
    },
    /// Read a saved native event log.
    Replay { path: PathBuf },
    /// Manage per-app notes used by the native application.
    Notes {
        #[command(subcommand)]
        action: Option<NoteCommand>,
    },
    /// Expose native Freefall tools over JSON-RPC stdio.
    Mcp {
        #[arg(long)]
        http: Option<SocketAddr>,
    },
    /// Measure a text-only provider response without desktop capture.
    Bench {
        #[arg(long, default_value = "Reply with exactly OK.")]
        text: String,
    },
}

#[derive(Subcommand)]
enum NoteCommand {
    List,
    Add { app: String, text: String },
    Remove { app: String },
    Clear,
}

#[derive(Subcommand)]
enum SpeechModelCommand {
    List,
    Download { model: String },
    Remove { model: String },
}

fn main() {
    let cli = Cli::parse();
    let outcome = execute(cli);
    if let Err(error) = outcome {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn execute(cli: Cli) -> Result<(), String> {
    let mut config = Config::load(cli.config.as_deref())?;
    if let Some(provider) = cli.provider {
        config.provider = provider;
    }
    if let Some(decider) = cli.decider {
        config.decider = decider;
    }
    if let Some(stt) = cli.stt {
        config.stt = stt;
    }
    config.dry_run |= cli.dry_run;
    config.validate()?;
    match cli.command.unwrap_or(Command::Gui) {
        Command::Gui => ui::launch(config, cli.config.unwrap_or_else(ui::default_path)),
        Command::Brain { listen } => {
            let stop = stop_flag()?;
            let token = std::env::var(freefall_client_core::owner::TOKEN_ENV).ok();
            println!("brain listening at ws://{listen}/v1/session (native Rust)");
            freefall_brain::serve(config, listen, token, stop)
        }
        Command::Run {
            text,
            voice_file,
            mode,
            target,
            fake,
            yes,
            drive_consent,
            seconds,
        } => {
            if !(1..=3600).contains(&seconds) {
                return Err("seconds must be between 1 and 3600".into());
            }
            let mode =
                Mode::parse(&mode).ok_or("mode must be dry-run, guide, background or drive")?;
            let stop = stop_flag()?;
            let text = match (text, voice_file) {
                (Some(_), Some(_)) => return Err("choose --text or --voice-file".into()),
                (Some(text), None) => text,
                (None, Some(path)) => {
                    let metadata =
                        std::fs::metadata(&path).map_err(|e| format!("voice file: {e}"))?;
                    if !metadata.is_file() || metadata.len() > 100 * 1024 * 1024 {
                        return Err("voice WAV must be a regular file under 100 MiB".into());
                    }
                    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                    let (pcm, rate) = audio::wav_pcm16(&bytes)?;
                    freefall_runtime::audio::transcribe(&config, &pcm, rate, &stop)?
                }
                (None, None) => return Err("run needs --text or --voice-file".into()),
            };
            run_task(
                config,
                text,
                mode,
                target,
                fake,
                yes,
                drive_consent,
                seconds,
                stop,
                |v| {
                    println!("{v}");
                },
            )
        }
        Command::Doctor { ping } => doctor(&config, ping),
        Command::Models => models(&config),
        Command::SpeechModels { action } => match action.unwrap_or(SpeechModelCommand::List) {
            SpeechModelCommand::List => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&freefall_runtime::speech_models::list_models()?)
                        .map_err(|e| e.to_string())?
                );
                Ok(())
            }
            SpeechModelCommand::Download { model } => {
                let cancel = stop_flag()?;
                let mut last = Instant::now() - Duration::from_secs(2);
                let path = freefall_runtime::speech_models::download_model(
                    &config,
                    &model,
                    &cancel,
                    &mut |done, total| {
                        if last.elapsed() >= Duration::from_secs(1) {
                            eprintln!("{done} / {total} bytes");
                            last = Instant::now();
                        }
                    },
                )?;
                println!("{}", path.display());
                Ok(())
            }
            SpeechModelCommand::Remove { model } => {
                freefall_runtime::speech_models::remove_model(&model)
            }
        },
        Command::Replay { path } => replay(path),
        Command::Notes { action } => notes(action.unwrap_or(NoteCommand::List)),
        Command::Mcp { http } => match http {
            Some(address) => mcp_http::run(address, stop_flag()?),
            None => mcp::run(),
        },
        Command::Bench { text } => {
            let start = Instant::now();
            let cancel = AtomicBool::new(false);
            let answer = providers::complete(
                &config,
                &[providers::Message {
                    role: "user".into(),
                    text,
                    images: Vec::new(),
                }],
                &cancel,
                &mut |_| {},
            )?;
            println!(
                "{}",
                json!({"provider":config.provider,"elapsed_ms":start.elapsed().as_secs_f64()*1000.0,"text":answer})
            );
            Ok(())
        }
    }
}

fn stop_flag() -> Result<Arc<AtomicBool>, String> {
    let flag = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&flag);
    ctrlc::set_handler(move || signal.store(true, Ordering::Release))
        .map_err(|e| format!("cannot register Ctrl+C: {e}"))?;
    Ok(flag)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one explicit CLI run configuration"
)]
fn run_task(
    config: Config,
    text: String,
    mode: Mode,
    target: Option<String>,
    fake: bool,
    yes: bool,
    drive_consent: bool,
    seconds: u64,
    stop: Arc<AtomicBool>,
    mut output: impl FnMut(Value),
) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("request cannot be empty".into());
    }
    let mode = effective_mode(&config, mode);
    let timeout_seconds = seconds.min(config.session_timeout_seconds);
    let dry_run = config.dry_run;
    let capture = CaptureOptions {
        jpeg_quality: config.jpeg_quality,
        max_frames_in_memory: config.max_frames_in_memory,
        hidden_apps: config.hidden_apps.clone(),
    };
    if !fake && !yes {
        eprintln!(
            "Shares {} until this task ends. {} Esc twice or Ctrl+C stops it.",
            target.as_ref().map_or("your screen", String::as_str),
            ui::sharing_destinations(&config)
        );
        eprint!("Type yes to begin: ");
        io::stderr().flush().map_err(|e| e.to_string())?;
        let mut answer = String::new();
        io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if answer.trim() != "yes" {
            return Err("sharing was declined".into());
        }
    }
    let brain = freefall_brain::spawn(config)?;
    let session = freefall_desktop_core::start(SessionOptions {
        brain_url: brain.url.clone(),
        owner_token: Some(brain.owner_token.clone()),
        mode,
        target_app: target,
        fake,
        drive_consent,
        capture,
        dry_run,
        timeout_seconds,
    })?;
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    let mut request = Some(text);
    let mut task_id: Option<Value> = None;
    let mut outcome = Err("timed out before the task ended".into());
    while Instant::now() < deadline && !stop.load(Ordering::Acquire) {
        match session.events.recv_timeout(Duration::from_millis(100)) {
            Ok(DesktopEvent::Status(status)) => {
                if status.to_ascii_lowercase().contains("connected")
                    && let Some(text) = request.take()
                {
                    session
                        .commands
                        .send(DesktopCommand::Text(text))
                        .map_err(|_| "desktop worker stopped")?;
                }
                output(json!({"type":"client.status","data":{"message":status}}));
            }
            Ok(DesktopEvent::Event(value)) => {
                if value["type"] == "session.created"
                    && let Some(text) = request.take()
                {
                    session
                        .commands
                        .send(DesktopCommand::Text(text))
                        .map_err(|_| "desktop worker stopped")?;
                }
                if value["type"] == "confirm.request"
                    && let Some(id) = value["data"]["confirm_id"].as_str()
                {
                    let _ = session.commands.send(DesktopCommand::Confirm {
                        id: id.into(),
                        approved: false,
                    });
                }
                let state = value["data"]["state"].as_str().map(str::to_owned);
                let task_event = value["type"] == "task.updated";
                if task_event
                    && task_id.is_none()
                    && state
                        .as_deref()
                        .is_some_and(|s| ["active", "queued"].contains(&s))
                {
                    task_id = value["data"].get("task_id").cloned();
                }
                let tracked_task = task_id
                    .as_ref()
                    .is_some_and(|id| value["data"].get("task_id") == Some(id));
                let is_error = value["type"] == "error";
                let error = value["data"]["message"].as_str().map(str::to_owned);
                output(value);
                if task_event && tracked_task && state.as_deref() == Some("done") {
                    outcome = Ok(());
                    break;
                }
                if task_event
                    && tracked_task
                    && state
                        .as_deref()
                        .is_some_and(|s| ["stopped", "cancelled", "failed"].contains(&s))
                {
                    outcome = Err("task stopped before completion".into());
                    break;
                }
                if is_error {
                    outcome = Err(error.unwrap_or_else(|| "brain error".into()));
                }
            }
            Ok(DesktopEvent::Finished(result)) => {
                outcome = result.and(Err("desktop session ended before the task completed".into()));
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => {
                outcome = Err("desktop worker disconnected".into());
                break;
            }
        }
    }
    if stop.load(Ordering::Acquire) {
        outcome = Err("stopped by user".into());
    }
    let _ = session.commands.send(DesktopCommand::Stop);
    drop(session);
    drop(brain);
    outcome
}

pub(crate) fn effective_mode(config: &Config, requested: Mode) -> Mode {
    if config.dry_run {
        Mode::DryRun
    } else {
        requested
    }
}

fn doctor(config: &Config, ping: bool) -> Result<(), String> {
    println!(
        "Freefall {} · native Rust · {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("Planner: {}", config.provider);
    println!(
        "Decider: {}{}",
        config.decider,
        if config.decider_enabled {
            ""
        } else {
            " (disabled; deterministic checks remain)"
        }
    );
    println!("Speech: {}", config.stt);
    println!(
        "Screen destination: {}",
        providers::provider_destination(config)?
    );
    let vendor = config.provider.split(':').next().unwrap_or("");
    let keyless = matches!(vendor, "fake" | "codex" | "chatgpt")
        || !config.provider_settings(vendor)?.require_key;
    println!(
        "Planner credential: {}",
        if keyless {
            "not required by this provider"
        } else if config.api_key(vendor)?.is_some() {
            "present"
        } else {
            "missing"
        }
    );
    println!("Python runtime: not used");
    println!("Dry run: {}", config.dry_run);
    println!(
        "Session limits: {} turns / {} seconds",
        config.max_turns, config.session_timeout_seconds
    );
    println!(
        "Capture: JPEG {}%, at most {} retained frames; {} hidden-app rules",
        config.jpeg_quality,
        config.max_frames_in_memory,
        config.hidden_apps.len()
    );
    println!("Desktop permissions: checked when a real session starts");
    if ping {
        let result = providers::complete(
            config,
            &[providers::Message {
                role: "user".into(),
                text: "Reply with OK".into(),
                images: Vec::new(),
            }],
            &AtomicBool::new(false),
            &mut |_| {},
        )?;
        println!(
            "Provider replied: {}",
            store::scrub_secrets(&result, &config.configured_secrets())
        );
    }
    Ok(())
}

fn models(config: &Config) -> Result<(), String> {
    use std::io::Read;
    let vendor =
        freefall_runtime::config::canonical_vendor(config.provider.split(':').next().unwrap_or(""));
    if vendor == "fake" {
        println!("fake:demo");
        return Ok(());
    }
    if vendor == "codex" {
        return Err("Codex selects models through its installed app-server; use the Codex model selector, then set provider = codex:MODEL.".into());
    }
    let url = format!("{}/models", config.base_url(vendor)?.trim_end_matches('/'));
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())?;
    let mut request = client.get(url);
    let settings = config.provider_settings(vendor)?;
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
    let response = request.send().map_err(|_| "model listing request failed")?;
    if !response.status().is_success() {
        return Err(format!("model listing HTTP {}", response.status()));
    }
    let mut body = Vec::new();
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut body)
        .map_err(|_| "model listing read failed")?;
    if body.len() > 16 * 1024 * 1024 {
        return Err("model listing exceeds 16 MiB".into());
    }
    let value: Value = serde_json::from_slice(&body).map_err(|_| "model listing was not JSON")?;
    if let Some(data) = value["data"]
        .as_array()
        .or_else(|| value["models"].as_array())
    {
        for model in data {
            if let Some(id) = model["id"].as_str().or_else(|| model["name"].as_str()) {
                let id = id.strip_prefix("models/").unwrap_or(id);
                if id.len() > 256 || id.chars().any(char::is_control) {
                    continue;
                }
                println!("{vendor}:{id}");
            }
        }
    } else {
        return Err("endpoint did not return a supported model list".into());
    }
    Ok(())
}

fn replay(path: PathBuf) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("replay file: {e}"))?;
    use std::io::Read;
    if file.metadata().map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
        return Err("event log exceeds 32 MiB".into());
    }
    for line in io::BufReader::new(file.take(32 * 1024 * 1024)).lines() {
        let line = line.map_err(|e| e.to_string())?;
        let value: Value =
            serde_json::from_str(&line).map_err(|e| format!("invalid log record: {e}"))?;
        println!("{value}");
    }
    Ok(())
}

fn notes(action: NoteCommand) -> Result<(), String> {
    let path = store::data_dir().join("desktop.json");
    let mut saved = store::Saved::load(&path)?;
    match action {
        NoteCommand::List => {
            println!(
                "{}",
                serde_json::to_string_pretty(&saved.app_notes).map_err(|e| e.to_string())?
            );
            return Ok(());
        }
        NoteCommand::Add { app, text } => saved.add_note(&app, &text)?,
        NoteCommand::Remove { app } => {
            saved.app_notes.remove(&store::app_key(&app));
        }
        NoteCommand::Clear => saved.app_notes.clear(),
    }
    saved.save(&path)
}

#[cfg(test)]
mod config_integration_tests {
    use super::*;

    #[test]
    fn shipped_configuration_loads_nvidia_and_preserves_explicit_controls() {
        let loaded = Config::load(Some(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../config.toml"),
        ))
        .unwrap();
        assert_eq!(
            loaded.provider,
            "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b"
        );
        assert_eq!(loaded.max_turns, 25);
        assert_eq!(loaded.session_timeout_seconds, 120);
        assert_eq!(loaded.max_frames_in_memory, 3);
        assert_eq!(loaded.hidden_apps, ["1Password", "Bitwarden", "KeePassXC"]);
        assert!(!loaded.dry_run);
        assert_eq!(effective_mode(&loaded, Mode::Guide), Mode::Guide);
        let rehearsal = Config {
            dry_run: true,
            ..loaded
        };
        assert_eq!(effective_mode(&rehearsal, Mode::Drive), Mode::DryRun);
    }

    #[test]
    fn dry_run_cli_switch_accepts_a_global_config_path() {
        let cli = Cli::parse_from([
            "freefall",
            "--config",
            "fixture.toml",
            "--dry-run",
            "doctor",
        ]);
        assert!(cli.dry_run);
        assert_eq!(cli.config, Some(PathBuf::from("fixture.toml")));
    }
}
