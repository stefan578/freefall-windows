use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::credentials;

const MAX_CONFIG_BYTES: u64 = 1_048_576;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub provider: String,
    pub decider: String,
    pub stt: String,
    pub stt_language: String,
    pub max_turns: u32,
    pub max_tokens: u32,
    pub request_timeout_seconds: u64,
    pub base_urls: BTreeMap<String, String>,
    /// In-memory overrides only. Never serialized or read from a config file.
    #[serde(skip)]
    pub keys: BTreeMap<String, String>,
    pub key_envs: BTreeMap<String, Vec<String>>,
    pub fps: f64,
    pub risk_threshold: f64,
    pub jpeg_quality: u8,
    pub max_edge: u32,
    pub confirmations: bool,
    pub dry_run: bool,
    pub reasoning_effort: String,
    pub codex_bin: String,
    pub codex_workdir: String,
    pub live_provider: String,
    pub allow_cleartext_base_url: bool,
    pub ollama_thinking: bool,
    pub pointer: String,
    pub data_dir: String,
    pub runs_dir: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("provider", &self.provider)
            .field("decider", &self.decider)
            .field("stt", &self.stt)
            .field("max_turns", &self.max_turns)
            .field("max_tokens", &self.max_tokens)
            .field("fps", &self.fps)
            .field("risk_threshold", &self.risk_threshold)
            .field("keys", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl Default for Config {
    fn default() -> Self {
        let base_urls = [
            ("openai", "https://api.openai.com/v1"),
            ("anthropic", "https://api.anthropic.com/v1"),
            ("gemini", "https://generativelanguage.googleapis.com/v1beta"),
            ("openrouter", "https://openrouter.ai/api/v1"),
            ("deepseek", "https://api.deepseek.com"),
            ("vercel", "https://ai-gateway.vercel.sh/v1"),
            ("ollama", "http://localhost:11434/v1"),
            ("lmstudio", "http://localhost:1234/v1"),
            ("vllm", "http://localhost:8000/v1"),
            ("openai-compatible", "http://localhost:8000/v1"),
            ("whisper-local", "http://127.0.0.1:8178/v1"),
            ("deepgram", "https://api.deepgram.com/v1"),
            ("dashscope", "https://dashscope-intl.aliyuncs.com/api-ws/v1"),
            ("groq", "https://api.groq.com/openai/v1"),
            ("typesafe", "https://api.typesafe.ai/v1"),
            ("liquid", "https://api.liquid.ai/decisions/v1"),
            ("nemotron", "http://127.0.0.1:8000/v1"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        Self {
            provider: "fake:demo".into(),
            decider: "local".into(),
            stt: "openai:gpt-4o-mini-transcribe".into(),
            stt_language: String::new(),
            max_turns: 40,
            max_tokens: 800,
            request_timeout_seconds: 120,
            base_urls,
            keys: BTreeMap::new(),
            key_envs: BTreeMap::new(),
            fps: 3.0,
            risk_threshold: 0.6,
            jpeg_quality: 80,
            max_edge: 1280,
            confirmations: true,
            dry_run: true,
            reasoning_effort: "low".into(),
            codex_bin: String::new(),
            codex_workdir: String::new(),
            live_provider: "gemini-live:gemini-live-1".into(),
            allow_cleartext_base_url: false,
            ollama_thinking: false,
            pointer: "off".into(),
            data_dir: default_data_dir().to_string_lossy().into_owned(),
            runs_dir: default_data_dir()
                .join("runs")
                .to_string_lossy()
                .into_owned(),
            extra: BTreeMap::new(),
        }
    }
}

pub fn default_data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(p).join("Freefall");
    }
    home().join(".freefall")
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn default_config_path() -> PathBuf {
    std::env::var_os("FREEFALL_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config/freefall/config.toml"))
}

pub fn canonical_vendor(vendor: &str) -> &str {
    match vendor {
        "openai-responses" | "openai-realtime" | "realtime" => "openai",
        "claude" => "anthropic",
        "google" | "gemini-live" | "gemini-computer-use" | "gemini-decision" | "gemini-duplex" => {
            "gemini"
        }
        "chatgpt" => "codex",
        "jev" => "typesafe",
        "qwen" | "qwen-omni" => "dashscope",
        v => v,
    }
}

pub fn key_environment(vendor: &str) -> &'static [&'static str] {
    match canonical_vendor(vendor) {
        "openai" => &["OPENAI_API_KEY"],
        "anthropic" => &["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"],
        "gemini" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        "openrouter" => &["OPENROUTER_API_KEY"],
        "deepseek" => &["DEEPSEEK_API_KEY"],
        "vercel" => &["AI_GATEWAY_API_KEY"],
        "openai-compatible" => &["OPENAI_COMPATIBLE_API_KEY"],
        "ollama" => &["OLLAMA_API_KEY"],
        "deepgram" => &["DEEPGRAM_API_KEY"],
        "groq" => &["GROQ_API_KEY"],
        "typesafe" => &["TYPESAFE_API_KEY"],
        "liquid" => &["LIQUID_API_KEY"],
        "dashscope" => &["DASHSCOPE_API_KEY"],
        _ => &[],
    }
}

pub fn validate_url(raw: &str, cleartext: bool) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "provider URL is invalid".to_owned())?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "provider base URLs cannot contain credentials, query strings, or fragments".into(),
        );
    }
    let host = url.host_str().ok_or("provider URL needs a host")?;
    let local = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if url.scheme() != "https" && !(url.scheme() == "http" && (local || cleartext)) {
        return Err("provider URL requires HTTPS; HTTP is allowed only for loopback unless explicitly enabled".into());
    }
    Ok(url)
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        let target = path
            .map(Path::to_path_buf)
            .unwrap_or_else(default_config_path);
        let mut cfg = Self::default();
        match fs::metadata(&target) {
            Ok(info) => {
                if !info.is_file() || info.len() > MAX_CONFIG_BYTES {
                    return Err("config must be a regular file of at most 1 MiB".into());
                }
                let mut raw = String::new();
                fs::File::open(&target)
                    .and_then(|f| f.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut raw))
                    .map_err(|e| format!("cannot read config: {e}"))?;
                let mut table: toml::Value = toml::from_str(raw.trim_start_matches('\u{feff}'))
                    .map_err(|_| "config is not valid TOML".to_owned())?;
                let root = table
                    .as_table_mut()
                    .ok_or("config must contain a TOML table")?;
                if let Some(keys) = root.remove("keys") {
                    let keys = keys
                        .as_table()
                        .ok_or("config keys must map vendors to environment-variable names")?;
                    for (vendor, value) in keys {
                        let name = value
                            .as_str()
                            .ok_or("config keys must name environment variables")?;
                        if !name.ends_with("_KEY")
                            || !name
                                .chars()
                                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                        {
                            return Err("API keys belong in Windows Credential Manager, never in config.toml".into());
                        }
                        cfg.key_envs.insert(vendor.clone(), vec![name.into()]);
                    }
                }
                let migrated = cfg.key_envs.clone();
                cfg = table
                    .try_into()
                    .map_err(|_| "config contains an invalid setting type".to_owned())?;
                cfg.key_envs.extend(migrated);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.is_none() => {}
            Err(e) => return Err(format!("cannot read config: {e}")),
        }
        macro_rules! text_env {
            ($($field:ident),* $(,)?) => { $(if let Ok(value) = std::env::var(concat!("FREEFALL_", stringify!($field)).to_ascii_uppercase()) { cfg.$field = value; })* };
        }
        text_env!(
            provider,
            decider,
            stt,
            stt_language,
            reasoning_effort,
            codex_bin,
            codex_workdir,
            live_provider,
            pointer,
            data_dir,
            runs_dir
        );
        macro_rules! value_env {
            ($($field:ident),* $(,)?) => { $(if let Ok(value) = std::env::var(concat!("FREEFALL_", stringify!($field)).to_ascii_uppercase()) { cfg.$field = value.parse().map_err(|_| concat!("invalid FREEFALL_", stringify!($field)).to_owned())?; })* };
        }
        value_env!(
            max_turns,
            max_tokens,
            request_timeout_seconds,
            fps,
            risk_threshold,
            jpeg_quality,
            max_edge
        );
        cfg.allow_cleartext_base_url |=
            std::env::var("FREEFALL_ALLOW_CLEARTEXT_BASE_URL").as_deref() == Ok("1");
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.provider.trim().is_empty()
            || self.decider.trim().is_empty()
            || self.stt.trim().is_empty()
        {
            return Err("provider, decider, and stt must be nonblank".into());
        }
        if self.max_tokens == 0 || self.max_tokens > 128_000 || self.max_turns > 10_000 {
            return Err("max_tokens must be 1..128000 and max_turns at most 10000".into());
        }
        if !(1..=3600).contains(&self.request_timeout_seconds) {
            return Err("request_timeout_seconds must be 1..3600".into());
        }
        if !self.fps.is_finite() || !(0.1..=60.0).contains(&self.fps) {
            return Err("fps must be finite and between 0.1 and 60".into());
        }
        if !self.risk_threshold.is_finite() || !(0.0..=1.0).contains(&self.risk_threshold) {
            return Err("risk_threshold must be finite and between 0 and 1".into());
        }
        if !(1..=100).contains(&self.jpeg_quality) || !(64..=16384).contains(&self.max_edge) {
            return Err("jpeg_quality must be 1..100 and max_edge 64..16384".into());
        }
        if self.data_dir.trim().is_empty() || self.runs_dir.trim().is_empty() {
            return Err("data_dir and runs_dir must be nonblank".into());
        }
        for value in self.base_urls.values() {
            validate_url(value, self.allow_cleartext_base_url)?;
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create config folder: {e}"))?;
        }
        let text =
            toml::to_string_pretty(self).map_err(|_| "cannot serialize config".to_owned())?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temporary = path.with_extension(format!("{}.{}.tmp", std::process::id(), stamp));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|e| format!("cannot write config: {e}"))?;
            file.write_all(text.as_bytes())
                .and_then(|_| file.sync_all())
                .map_err(|e| format!("cannot save config: {e}"))?;
            drop(file);
            #[cfg(windows)]
            if path.exists() {
                // ReplaceFile preserves the original config until replacement succeeds.
                use std::os::windows::ffi::OsStrExt;
                #[link(name = "kernel32")]
                unsafe extern "system" {
                    fn ReplaceFileW(
                        replaced: *const u16,
                        replacement: *const u16,
                        backup: *const u16,
                        flags: u32,
                        exclude: *mut core::ffi::c_void,
                        reserved: *mut core::ffi::c_void,
                    ) -> i32;
                }
                let old: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                let new: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
                let ok = unsafe {
                    ReplaceFileW(
                        old.as_ptr(),
                        new.as_ptr(),
                        std::ptr::null(),
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(format!(
                        "cannot replace config: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                return Ok(());
            }
            fs::rename(&temporary, path).map_err(|e| format!("cannot replace config: {e}"))
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    pub fn api_key(&self, vendor: &str) -> Result<Option<String>, String> {
        let vendor = canonical_vendor(vendor);
        if let Some(key) = self.keys.get(vendor).filter(|k| !k.trim().is_empty()) {
            return Ok(Some(key.clone()));
        }
        let names: Vec<&str> = self
            .key_envs
            .get(vendor)
            .map(|names| names.iter().map(String::as_str).collect())
            .unwrap_or_else(|| key_environment(vendor).to_vec());
        for name in names {
            if let Ok(key) = std::env::var(name)
                && !key.trim().is_empty()
            {
                return Ok(Some(key));
            }
        }
        credentials::read(vendor)
    }

    pub fn base_url(&self, vendor: &str) -> Result<String, String> {
        let vendor = canonical_vendor(vendor);
        let env = format!(
            "FREEFALL_{}_BASE_URL",
            vendor.replace('-', "_").to_ascii_uppercase()
        );
        let value = std::env::var(env)
            .ok()
            .or_else(|| self.base_urls.get(vendor).cloned())
            .ok_or_else(|| format!("no base URL configured for {vendor}"))?;
        validate_url(&value, self.allow_cleartext_base_url)?;
        Ok(value.trim_end_matches('/').into())
    }
}
