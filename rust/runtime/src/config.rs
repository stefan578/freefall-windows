use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::credentials;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

const MAX_CONFIG_BYTES: u64 = 1_048_576;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralConfig {
    pub dry_run: bool,
    pub max_turns: u32,
    pub timeout_seconds: u64,
    pub max_tokens: u32,
    pub confirm_actions: bool,
}
impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            dry_run: true,
            max_turns: 40,
            timeout_seconds: 180,
            max_tokens: 800,
            confirm_actions: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CaptureConfig {
    pub jpeg_quality: u8,
    pub max_frames_in_memory: usize,
    pub hidden_apps: Vec<String>,
    pub fps: f64,
    pub max_edge: u32,
}
impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            jpeg_quality: 80,
            max_frames_in_memory: 3,
            hidden_apps: Vec::new(),
            fps: 3.0,
            max_edge: 1280,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct RoleConfig {
    pub spec: String,
    pub temperature: f64,
    pub enabled: bool,
}
impl Default for RoleConfig {
    fn default() -> Self {
        Self {
            spec: "fake:demo".into(),
            temperature: 0.2,
            enabled: true,
        }
    }
}
fn default_decider() -> RoleConfig {
    RoleConfig {
        spec: "local".into(),
        ..RoleConfig::default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SttConfig {
    pub spec: String,
    pub language: String,
    pub local_url: String,
    pub end_of_speech_pause_ms: u64,
}
impl Default for SttConfig {
    fn default() -> Self {
        Self {
            spec: "openai:gpt-4o-mini-transcribe".into(),
            language: String::new(),
            local_url: "http://127.0.0.1:8178/v1".into(),
            end_of_speech_pause_ms: 300,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    pub base_url: String,
    pub api_key_env: String,
    pub require_key: bool,
}
impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            api_key_env: String::new(),
            require_key: true,
        }
    }
}
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("base_url", &"<configured endpoint>")
            .field("api_key_env", &self.api_key_env)
            .field("require_key", &self.require_key)
            .finish()
    }
}

/// Canonical file representation. Credential values never belong in this type.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub general: GeneralConfig,
    pub capture: CaptureConfig,
    pub planner: RoleConfig,
    #[serde(default = "default_decider")]
    pub decider: RoleConfig,
    pub stt: SttConfig,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub request_timeout_seconds: u64,
    pub risk_threshold: f64,
    pub reasoning_effort: String,
    pub codex_bin: String,
    pub codex_workdir: String,
    pub live_provider: String,
    pub allow_cleartext_base_url: bool,
    pub ollama_thinking: bool,
    pub pointer: String,
    pub data_dir: String,
    pub runs_dir: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub key_envs: BTreeMap<String, Vec<String>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, toml::Value>,
}
impl Default for AppConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            capture: CaptureConfig::default(),
            planner: RoleConfig::default(),
            decider: default_decider(),
            stt: SttConfig::default(),
            providers: default_providers(),
            request_timeout_seconds: 120,
            risk_threshold: 0.6,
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
            key_envs: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

/// Normalized adapter for existing brain and desktop consumers.
#[derive(Clone)]
pub struct Config {
    pub provider: String,
    pub decider: String,
    pub stt: String,
    pub stt_language: String,
    pub max_turns: u32,
    pub max_tokens: u32,
    pub request_timeout_seconds: u64,
    pub session_timeout_seconds: u64,
    pub base_urls: BTreeMap<String, String>,
    pub keys: BTreeMap<String, String>,
    pub key_envs: BTreeMap<String, Vec<String>>,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub temperature: f64,
    pub planner_enabled: bool,
    pub decider_enabled: bool,
    pub decider_temperature: f64,
    pub max_frames_in_memory: usize,
    pub hidden_apps: Vec<String>,
    pub stt_local_url: String,
    pub end_of_speech_pause_ms: u64,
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
            .field("keys", &"<redacted>")
            .finish_non_exhaustive()
    }
}
impl Default for Config {
    fn default() -> Self {
        AppConfig::default().into()
    }
}
impl From<AppConfig> for Config {
    fn from(app: AppConfig) -> Self {
        let mut providers = default_providers();
        providers.extend(app.providers);
        let base_urls = providers
            .iter()
            .map(|(name, p)| (name.clone(), p.base_url.clone()))
            .collect();
        Self {
            provider: app.planner.spec,
            decider: app.decider.spec,
            stt: app.stt.spec,
            stt_language: app.stt.language,
            max_turns: app.general.max_turns,
            max_tokens: app.general.max_tokens,
            request_timeout_seconds: app.request_timeout_seconds,
            session_timeout_seconds: app.general.timeout_seconds,
            base_urls,
            keys: BTreeMap::new(),
            key_envs: app.key_envs,
            providers,
            temperature: app.planner.temperature,
            planner_enabled: app.planner.enabled,
            decider_enabled: app.decider.enabled,
            decider_temperature: app.decider.temperature,
            max_frames_in_memory: app.capture.max_frames_in_memory,
            hidden_apps: app.capture.hidden_apps,
            stt_local_url: app.stt.local_url,
            end_of_speech_pause_ms: app.stt.end_of_speech_pause_ms,
            fps: app.capture.fps,
            risk_threshold: app.risk_threshold,
            jpeg_quality: app.capture.jpeg_quality,
            max_edge: app.capture.max_edge,
            confirmations: app.general.confirm_actions,
            dry_run: app.general.dry_run,
            reasoning_effort: app.reasoning_effort,
            codex_bin: app.codex_bin,
            codex_workdir: app.codex_workdir,
            live_provider: app.live_provider,
            allow_cleartext_base_url: app.allow_cleartext_base_url,
            ollama_thinking: app.ollama_thinking,
            pointer: app.pointer,
            data_dir: app.data_dir,
            runs_dir: app.runs_dir,
            extra: app.extra,
        }
    }
}
impl Serialize for Config {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_app_config().serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_value(toml::Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

fn default_providers() -> BTreeMap<String, ProviderConfig> {
    [
        (
            "openai",
            "https://api.openai.com/v1",
            "OPENAI_API_KEY",
            true,
        ),
        (
            "anthropic",
            "https://api.anthropic.com/v1",
            "ANTHROPIC_API_KEY",
            true,
        ),
        (
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta",
            "GEMINI_API_KEY",
            true,
        ),
        (
            "openrouter",
            "https://openrouter.ai/api/v1",
            "OPENROUTER_API_KEY",
            true,
        ),
        (
            "deepseek",
            "https://api.deepseek.com",
            "DEEPSEEK_API_KEY",
            true,
        ),
        (
            "vercel",
            "https://ai-gateway.vercel.sh/v1",
            "AI_GATEWAY_API_KEY",
            true,
        ),
        (
            "ollama",
            "http://localhost:11434/v1",
            "OLLAMA_API_KEY",
            false,
        ),
        ("lmstudio", "http://localhost:1234/v1", "", false),
        ("vllm", "http://localhost:8000/v1", "", false),
        (
            "openai-compatible",
            "http://localhost:8000/v1",
            "OPENAI_COMPATIBLE_API_KEY",
            false,
        ),
        ("whisper-local", "http://127.0.0.1:8178/v1", "", false),
        (
            "deepgram",
            "https://api.deepgram.com/v1",
            "DEEPGRAM_API_KEY",
            true,
        ),
        (
            "dashscope",
            "https://dashscope-intl.aliyuncs.com/api-ws/v1",
            "DASHSCOPE_API_KEY",
            true,
        ),
        (
            "groq",
            "https://api.groq.com/openai/v1",
            "GROQ_API_KEY",
            true,
        ),
        (
            "typesafe",
            "https://api.typesafe.ai/v1",
            "TYPESAFE_API_KEY",
            true,
        ),
        (
            "liquid",
            "https://api.liquid.ai/decisions/v1",
            "LIQUID_API_KEY",
            true,
        ),
        ("nemotron", "http://127.0.0.1:8000/v1", "", false),
        (
            "nvidia",
            "https://integrate.api.nvidia.com/v1",
            "NVIDIA_API_KEY",
            true,
        ),
    ]
    .into_iter()
    .map(|(name, base, env, require_key)| {
        (
            name.into(),
            ProviderConfig {
                base_url: base.into(),
                api_key_env: env.into(),
                require_key,
            },
        )
    })
    .collect()
}

pub fn default_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Freefall"))
        .unwrap_or_else(|| home().join(".freefall"))
}
pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}
pub fn default_config_path() -> PathBuf {
    if let Some(path) = std::env::var_os("FREEFALL_CONFIG") {
        return PathBuf::from(path);
    }
    #[cfg(windows)]
    if let Some(path) = std::env::var_os("APPDATA") {
        return PathBuf::from(path).join("Freefall/config.toml");
    }
    #[cfg(not(windows))]
    if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(path).join("freefall/config.toml");
    }
    home().join(".config/freefall/config.toml")
}
pub fn canonical_vendor(vendor: &str) -> &str {
    match vendor {
        "openai-responses" | "openai-realtime" | "realtime" | "openai-decisions" | "decisions" => {
            "openai"
        }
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
        "nvidia" => &["NVIDIA_API_KEY"],
        _ => &[],
    }
}
pub fn parse_model_spec(spec: &str) -> Result<(String, String), String> {
    let (vendor, model) = spec
        .split_once(':')
        .ok_or("model spec must name provider:model")?;
    if !valid_vendor(vendor)
        || model.trim().is_empty()
        || model.len() > 1024
        || model.chars().any(char::is_control)
    {
        return Err("model spec needs a valid provider and nonblank model".into());
    }
    Ok((vendor.to_owned(), model.to_owned()))
}
fn valid_vendor(vendor: &str) -> bool {
    !vendor.is_empty()
        && vendor.len() <= 64
        && vendor
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}
fn valid_env(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .bytes()
            .enumerate()
            .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit())
}
pub fn validate_url(raw: &str, cleartext: bool) -> Result<reqwest::Url, String> {
    if raw.len() > 4096 {
        return Err("provider URL exceeds 4096 bytes".into());
    }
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
fn overlay<T: Serialize + for<'de> Deserialize<'de>>(
    base: T,
    value: toml::Value,
) -> Result<T, String> {
    let mut table =
        toml::Value::try_from(base).map_err(|_| "cannot normalize config".to_owned())?;
    let source = value
        .as_table()
        .ok_or("nested config settings must be tables")?;
    table
        .as_table_mut()
        .ok_or("invalid config table")?
        .extend(source.clone());
    table
        .try_into()
        .map_err(|_| "config contains an invalid setting or type".into())
}

impl Config {
    fn from_value(mut value: toml::Value) -> Result<Self, String> {
        let table = value
            .as_table_mut()
            .ok_or("config must contain a TOML table")?;
        let mut app = AppConfig::default();
        let general = table.remove("general");
        let capture = table.remove("capture");
        let planner = table.remove("planner");
        let decider = table.remove("decider");
        let stt = table.remove("stt");
        let providers = table.remove("providers");
        macro_rules! legacy { ($($name:literal=>$target:expr),*$(,)?)=>{$(if let Some(value)=table.remove($name){$target=value.try_into().map_err(|_|"config contains an invalid setting type".to_owned())?;})*}; }
        legacy!("provider"=>app.planner.spec,"temperature"=>app.planner.temperature,"planner_enabled"=>app.planner.enabled,"decider_enabled"=>app.decider.enabled,"decider_temperature"=>app.decider.temperature,"dry_run"=>app.general.dry_run,"max_turns"=>app.general.max_turns,"session_timeout_seconds"=>app.general.timeout_seconds,"max_tokens"=>app.general.max_tokens,"confirmations"=>app.general.confirm_actions,"jpeg_quality"=>app.capture.jpeg_quality,"max_frames_in_memory"=>app.capture.max_frames_in_memory,"hidden_apps"=>app.capture.hidden_apps,"fps"=>app.capture.fps,"max_edge"=>app.capture.max_edge,"stt_language"=>app.stt.language,"stt_local_url"=>app.stt.local_url,"end_of_speech_pause_ms"=>app.stt.end_of_speech_pause_ms,"request_timeout_seconds"=>app.request_timeout_seconds,"risk_threshold"=>app.risk_threshold,"reasoning_effort"=>app.reasoning_effort,"codex_bin"=>app.codex_bin,"codex_workdir"=>app.codex_workdir,"live_provider"=>app.live_provider,"allow_cleartext_base_url"=>app.allow_cleartext_base_url,"ollama_thinking"=>app.ollama_thinking,"pointer"=>app.pointer,"data_dir"=>app.data_dir,"runs_dir"=>app.runs_dir,"key_envs"=>app.key_envs);
        if let Some(value) = table.remove("keys") {
            for (vendor, value) in value
                .as_table()
                .ok_or("config keys must name environment variables")?
            {
                let env=value.as_str().filter(|s|valid_env(s) && s.ends_with("_KEY")).ok_or("API keys belong in environment variables or Windows Credential Manager, never in config.toml")?;
                app.key_envs
                    .insert(canonical_vendor(vendor).into(), vec![env.into()]);
            }
        }
        if let Some(value) = table.remove("base_urls") {
            let entries: BTreeMap<String, String> = value
                .try_into()
                .map_err(|_| "base_urls must map providers to URLs")?;
            for (vendor, url) in entries {
                if canonical_vendor(&vendor) == "whisper-local" {
                    app.stt.local_url = url.clone();
                }
                app.providers
                    .entry(canonical_vendor(&vendor).into())
                    .or_default()
                    .base_url = url;
            }
        }
        for (name, value) in table {
            if matches!(
                name.as_str(),
                "api_key" | "api_keys" | "access_token" | "token"
            ) {
                return Err("API key values cannot be stored in config.toml".into());
            }
            app.extra.insert(name.clone(), value.clone());
        }
        if let Some(value) = general {
            app.general = overlay(app.general, value)?;
        }
        if let Some(value) = capture {
            app.capture = overlay(app.capture, value)?;
        }
        if let Some(value) = planner {
            app.planner = overlay(app.planner, value)?;
        }
        if let Some(value) = decider {
            if let Some(spec) = value.as_str() {
                app.decider.spec = spec.into();
            } else {
                app.decider = overlay(app.decider, value)?;
            }
        }
        if let Some(value) = stt {
            if let Some(spec) = value.as_str() {
                app.stt.spec = spec.into();
            } else {
                app.stt = overlay(app.stt, value)?;
            }
        }
        if let Some(value) = providers {
            for (vendor, settings) in value.as_table().ok_or("providers must be a table")? {
                let vendor = canonical_vendor(vendor);
                let base = app.providers.remove(vendor).unwrap_or_default();
                app.providers
                    .insert(vendor.into(), overlay(base, settings.clone())?);
            }
        }
        Ok(app.into())
    }
    pub fn from_toml_with_overrides(
        raw: &str,
        overrides: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        if raw.len() as u64 > MAX_CONFIG_BYTES {
            return Err("config exceeds 1 MiB".into());
        }
        let value = toml::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|_| "config is not valid TOML".to_owned())?;
        let mut cfg = Self::from_value(value)?;
        cfg.apply_overrides(overrides)?;
        cfg.validate()?;
        Ok(cfg)
    }
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        let mut target = path
            .map(Path::to_path_buf)
            .unwrap_or_else(default_config_path);
        let explicit = path.is_some() || std::env::var_os("FREEFALL_CONFIG").is_some();
        if !explicit && !target.exists() {
            let legacy = home().join(".config/freefall/config.toml");
            if legacy.is_file() {
                target = legacy;
            }
        }
        let raw = match fs::metadata(&target) {
            Ok(info) => {
                if !info.is_file() || info.len() > MAX_CONFIG_BYTES {
                    return Err("config must be a regular file of at most 1 MiB".into());
                }
                let mut raw = String::new();
                fs::File::open(&target)
                    .and_then(|f| f.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut raw))
                    .map_err(|e| format!("cannot read config: {e}"))?;
                raw
            }
            Err(e) if !explicit && e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read config: {e}")),
        };
        Self::from_toml_with_overrides(
            &raw,
            &std::env::vars_os()
                .filter_map(|(name, value)| {
                    Some((name.into_string().ok()?, value.into_string().ok()?))
                })
                .filter(|(name, _)| {
                    name.starts_with("FREEFALL_")
                        || matches!(
                            name.as_str(),
                            "APP_PLANNER_SPEC" | "APP_DECIDER_SPEC" | "APP_DRY_RUN"
                        )
                })
                .collect(),
        )
    }
    fn apply_overrides(&mut self, env: &BTreeMap<String, String>) -> Result<(), String> {
        macro_rules! text { ($($field:ident),*$(,)?)=>{$(if let Some(value)=env.get(&format!("FREEFALL_{}",stringify!($field).to_ascii_uppercase())){self.$field=value.clone();})*}; }
        text!(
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
            runs_dir,
            stt_local_url
        );
        macro_rules! numeric { ($($field:ident),*$(,)?)=>{$(if let Some(value)=env.get(&format!("FREEFALL_{}",stringify!($field).to_ascii_uppercase())){self.$field=value.parse().map_err(|_|format!("invalid FREEFALL_{}",stringify!($field).to_ascii_uppercase()))?;})*}; }
        numeric!(
            max_turns,
            max_tokens,
            request_timeout_seconds,
            session_timeout_seconds,
            fps,
            risk_threshold,
            jpeg_quality,
            max_edge,
            temperature,
            decider_temperature,
            max_frames_in_memory,
            end_of_speech_pause_ms
        );
        for (name, target) in [
            ("FREEFALL_DRY_RUN", &mut self.dry_run),
            ("FREEFALL_CONFIRMATIONS", &mut self.confirmations),
            ("FREEFALL_DECIDER_ENABLED", &mut self.decider_enabled),
            ("FREEFALL_PLANNER_ENABLED", &mut self.planner_enabled),
            (
                "FREEFALL_ALLOW_CLEARTEXT_BASE_URL",
                &mut self.allow_cleartext_base_url,
            ),
        ] {
            if let Some(value) = env.get(name) {
                *target = parse_bool(value)
                    .ok_or_else(|| format!("invalid {name}; use true, false, 1, or 0"))?;
            }
        }
        if let Some(value) = env.get("APP_PLANNER_SPEC") {
            self.provider = value.clone();
        }
        if let Some(value) = env.get("APP_DECIDER_SPEC") {
            self.decider = value.clone();
        }
        if let Some(value) = env.get("APP_DRY_RUN") {
            self.dry_run =
                parse_bool(value).ok_or("invalid APP_DRY_RUN; use true, false, 1, or 0")?;
        }
        for (vendor, settings) in &mut self.providers {
            let name = format!(
                "FREEFALL_{}_BASE_URL",
                vendor.replace('-', "_").to_ascii_uppercase()
            );
            if let Some(value) = env.get(&name) {
                settings.base_url = value.clone();
                self.base_urls.insert(vendor.clone(), value.clone());
                if vendor == "whisper-local" {
                    self.stt_local_url = value.clone();
                }
            }
        }
        Ok(())
    }
    pub fn to_app_config(&self) -> AppConfig {
        let mut providers = self.providers.clone();
        for vendor in self.base_urls.keys().chain(self.key_envs.keys()) {
            if let Ok(settings) = self.provider_settings_without_env(vendor) {
                providers.insert(canonical_vendor(vendor).into(), settings);
            }
        }
        AppConfig {
            general: GeneralConfig {
                dry_run: self.dry_run,
                max_turns: self.max_turns,
                timeout_seconds: self.session_timeout_seconds,
                max_tokens: self.max_tokens,
                confirm_actions: self.confirmations,
            },
            capture: CaptureConfig {
                jpeg_quality: self.jpeg_quality,
                max_frames_in_memory: self.max_frames_in_memory,
                hidden_apps: self.hidden_apps.clone(),
                fps: self.fps,
                max_edge: self.max_edge,
            },
            planner: RoleConfig {
                spec: self.provider.clone(),
                temperature: self.temperature,
                enabled: self.planner_enabled,
            },
            decider: RoleConfig {
                spec: self.decider.clone(),
                temperature: self.decider_temperature,
                enabled: self.decider_enabled,
            },
            stt: SttConfig {
                spec: self.stt.clone(),
                language: self.stt_language.clone(),
                local_url: self.stt_local_url.clone(),
                end_of_speech_pause_ms: self.end_of_speech_pause_ms,
            },
            providers,
            request_timeout_seconds: self.request_timeout_seconds,
            risk_threshold: self.risk_threshold,
            reasoning_effort: self.reasoning_effort.clone(),
            codex_bin: self.codex_bin.clone(),
            codex_workdir: self.codex_workdir.clone(),
            live_provider: self.live_provider.clone(),
            allow_cleartext_base_url: self.allow_cleartext_base_url,
            ollama_thinking: self.ollama_thinking,
            pointer: self.pointer.clone(),
            data_dir: self.data_dir.clone(),
            runs_dir: self.runs_dir.clone(),
            key_envs: self.key_envs.clone(),
            extra: self.extra.clone(),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.provider.trim().is_empty()
            || self.decider.trim().is_empty()
            || self.stt.trim().is_empty()
        {
            return Err("provider, decider, and stt must be nonblank".into());
        }
        self.validate_planner_spec(&self.provider)?;
        if self.decider_enabled {
            self.validate_decider_spec(&self.decider, 0)?;
        }
        self.validate_stt_spec()?;
        if self.max_tokens == 0
            || self.max_tokens > 128_000
            || self.max_turns == 0
            || self.max_turns > 10_000
        {
            return Err("max_tokens must be 1..128000 and max_turns 1..10000".into());
        }
        if !(1..=3600).contains(&self.request_timeout_seconds)
            || !(1..=86400).contains(&self.session_timeout_seconds)
        {
            return Err(
                "request timeout must be 1..3600 and session timeout 1..86400 seconds".into(),
            );
        }
        if !self.fps.is_finite() || !(0.1..=60.0).contains(&self.fps) {
            return Err("fps must be finite and between 0.1 and 60".into());
        }
        if !self.risk_threshold.is_finite() || !(0.0..=1.0).contains(&self.risk_threshold) {
            return Err("risk_threshold must be finite and between 0 and 1".into());
        }
        if [self.temperature, self.decider_temperature]
            .iter()
            .any(|n| !n.is_finite() || !(0.0..=2.0).contains(n))
        {
            return Err("role temperatures must be finite and between 0 and 2".into());
        }
        if !(1..=100).contains(&self.jpeg_quality)
            || !(64..=16384).contains(&self.max_edge)
            || !(1..=64).contains(&self.max_frames_in_memory)
        {
            return Err(
                "jpeg_quality must be 1..100, max_edge 64..16384, and max_frames_in_memory 1..64"
                    .into(),
            );
        }
        if self.hidden_apps.len() > 128
            || self.hidden_apps.iter().any(|name| {
                name.trim().is_empty()
                    || name.chars().count() > 256
                    || name.chars().any(char::is_control)
            })
        {
            return Err("hidden_apps needs at most 128 nonblank names of 1..256 characters".into());
        }
        if !(100..=10000).contains(&self.end_of_speech_pause_ms) {
            return Err("end_of_speech_pause_ms must be 100..10000".into());
        }
        let local = validate_url(&self.stt_local_url, false)?;
        let host = local.host_str().unwrap_or("").trim_matches(['[', ']']);
        if !host.eq_ignore_ascii_case("localhost")
            && !host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        {
            return Err("stt.local_url must use a loopback server".into());
        }
        if self.stt_language.len() > 64 || self.stt_language.chars().any(char::is_control) {
            return Err("stt.language must be at most 64 bytes without controls".into());
        }
        if self.data_dir.trim().is_empty() || self.runs_dir.trim().is_empty() {
            return Err("data_dir and runs_dir must be nonblank".into());
        }
        if self.providers.len() > 128 || self.base_urls.len() > 128 || self.key_envs.len() > 128 {
            return Err("provider configuration is limited to 128 providers".into());
        }
        for vendor in self
            .providers
            .keys()
            .chain(self.base_urls.keys())
            .chain(self.key_envs.keys())
        {
            if vendor == "dexter"
                && !self.providers.contains_key(vendor)
                && !self.base_urls.contains_key(vendor)
            {
                continue;
            }
            Self::validate_provider(
                vendor,
                &self.provider_settings_without_env(vendor)?,
                self.allow_cleartext_base_url,
            )?;
        }
        for names in self.key_envs.values() {
            if names.is_empty() || names.len() > 8 || names.iter().any(|n| !valid_env(n)) {
                return Err(
                    "key_envs must contain 1..8 environment variable names per provider".into(),
                );
            }
        }
        Ok(())
    }
    fn validate_planner_spec(&self, spec: &str) -> Result<(), String> {
        if matches!(spec, "codex" | "chatgpt") {
            return Ok(());
        }
        let (vendor, _) = parse_model_spec(spec)?;
        if vendor == "fake" || canonical_vendor(&vendor) == "codex" {
            return Ok(());
        }
        self.provider_settings_without_env(&vendor).map(|_| ())
    }
    fn validate_decider_spec(&self, spec: &str, depth: u8) -> Result<(), String> {
        if depth > 2 {
            return Err("nested decider specs exceed their limit".into());
        }
        if matches!(spec, "local" | "heuristic" | "none" | "off" | "fake") {
            return Ok(());
        }
        let (vendor, rest) = parse_model_spec(spec)?;
        match vendor.as_str() {
            "structured" => self.validate_planner_spec(&rest),
            "split" => {
                let (a, b) = rest
                    .split_once('|')
                    .ok_or("split needs two decider specs")?;
                self.validate_decider_spec(a.trim(), depth + 1)?;
                self.validate_decider_spec(b.trim(), depth + 1)
            }
            "fake" => Ok(()),
            _ => self.provider_settings_without_env(&vendor).map(|_| ()),
        }
    }
    fn validate_stt_spec(&self) -> Result<(), String> {
        if matches!(self.stt.as_str(), "off" | "none" | "whisper-local") {
            return Ok(());
        }
        let (vendor, _) = parse_model_spec(&self.stt)?;
        if matches!(vendor.as_str(), "fake" | "parakeet" | "canary" | "whisper") {
            return Ok(());
        }
        self.provider_settings_without_env(&vendor).map(|_| ())
    }
    fn validate_provider(
        vendor: &str,
        settings: &ProviderConfig,
        cleartext: bool,
    ) -> Result<(), String> {
        if !valid_vendor(vendor) {
            return Err("provider names need 1..64 ASCII letters, digits, or hyphens".into());
        }
        validate_url(&settings.base_url, cleartext)?;
        if !settings.api_key_env.is_empty() && !valid_env(&settings.api_key_env) {
            return Err(
                "api_key_env must name an environment variable, never contain an API key".into(),
            );
        }
        if settings.require_key && settings.api_key_env.is_empty() {
            return Err("a provider requiring a key must name api_key_env".into());
        }
        Ok(())
    }
    fn provider_settings_without_env(&self, vendor: &str) -> Result<ProviderConfig, String> {
        let vendor = canonical_vendor(vendor);
        if !valid_vendor(vendor) {
            return Err("invalid provider name".into());
        }
        let defaults = default_providers();
        let mut settings = self
            .providers
            .get(vendor)
            .cloned()
            .or_else(|| defaults.get(vendor).cloned())
            .or_else(|| {
                self.base_urls.get(vendor).map(|base| ProviderConfig {
                    base_url: base.clone(),
                    api_key_env: self
                        .key_envs
                        .get(vendor)
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or_default(),
                    require_key: self.key_envs.contains_key(vendor),
                })
            })
            .ok_or_else(|| format!("unknown provider {vendor}; add [providers.{vendor}]"))?;
        if let Some(base) = self.base_urls.get(vendor) {
            let legacy_changed = defaults.get(vendor).is_none_or(|p| &p.base_url != base);
            let registry_changed = defaults
                .get(vendor)
                .is_none_or(|p| p.base_url != settings.base_url);
            if legacy_changed || !registry_changed {
                settings.base_url = base.clone();
            }
        }
        if let Some(env) = self.key_envs.get(vendor).and_then(|names| names.first()) {
            settings.api_key_env = env.clone();
        }
        Ok(settings)
    }
    pub fn provider_settings(&self, vendor: &str) -> Result<ProviderConfig, String> {
        let vendor = canonical_vendor(vendor);
        let mut settings = self.provider_settings_without_env(vendor)?;
        let env = format!(
            "FREEFALL_{}_BASE_URL",
            vendor.replace('-', "_").to_ascii_uppercase()
        );
        if let Ok(value) = std::env::var(env) {
            settings.base_url = value;
        }
        Self::validate_provider(vendor, &settings, self.allow_cleartext_base_url)?;
        settings.base_url = settings.base_url.trim_end_matches('/').to_owned();
        Ok(settings)
    }
    pub fn set_provider_settings(
        &mut self,
        vendor: &str,
        settings: ProviderConfig,
    ) -> Result<(), String> {
        let vendor = canonical_vendor(vendor);
        Self::validate_provider(vendor, &settings, self.allow_cleartext_base_url)?;
        if !self.providers.contains_key(vendor) && self.providers.len() >= 128 {
            return Err("provider configuration is limited to 128 providers".into());
        }
        self.base_urls
            .insert(vendor.into(), settings.base_url.clone());
        if vendor == "whisper-local" {
            self.stt_local_url = settings.base_url.clone();
        }
        self.key_envs.remove(vendor);
        self.providers.insert(vendor.into(), settings);
        Ok(())
    }
    fn key_names(&self, vendor: &str, settings: &ProviderConfig) -> Vec<String> {
        if let Some(names) = self.key_envs.get(vendor) {
            return names.clone();
        }
        let mut names = Vec::new();
        if !settings.api_key_env.is_empty() {
            names.push(settings.api_key_env.clone());
        }
        if default_providers()
            .get(vendor)
            .is_some_and(|p| p.api_key_env == settings.api_key_env)
        {
            names.extend(key_environment(vendor).iter().map(|n| (*n).to_owned()));
        }
        let mut seen = BTreeSet::new();
        names.retain(|name| seen.insert(name.clone()));
        names
    }
    fn lookup_key(
        &self,
        vendor: &str,
        settings: &ProviderConfig,
        env: &impl Fn(&str) -> Option<String>,
        vault: &impl Fn(&str) -> Result<Option<String>, String>,
    ) -> Result<Option<String>, String> {
        if !settings.require_key {
            return Ok(None);
        }
        if let Some(key) = self.keys.iter().find_map(|(name, value)| {
            (canonical_vendor(name) == vendor && !value.trim().is_empty()).then(|| value.clone())
        }) {
            return Ok(Some(key));
        }
        for name in self.key_names(vendor, settings) {
            if let Some(key) = env(&name).filter(|s| !s.trim().is_empty()) {
                return Ok(Some(key));
            }
        }
        if let Some(key) = vault(vendor)?.filter(|s| !s.trim().is_empty()) {
            return Ok(Some(key));
        }
        Err(format!(
            "no API key for {vendor}; set {} or save a key in Settings > Models",
            settings.api_key_env
        ))
    }
    pub fn api_key(&self, vendor: &str) -> Result<Option<String>, String> {
        let vendor = canonical_vendor(vendor);
        let settings = self.provider_settings(vendor)?;
        self.lookup_key(
            vendor,
            &settings,
            &|name| std::env::var(name).ok(),
            &credentials::read,
        )
    }
    pub fn dexter_api_key(&self) -> Result<Option<String>, String> {
        self.dexter_key_with_sources(&|name| std::env::var(name).ok(), &credentials::read)
    }
    fn dexter_key_with_sources(
        &self,
        env: &impl Fn(&str) -> Option<String>,
        vault: &impl Fn(&str) -> Result<Option<String>, String>,
    ) -> Result<Option<String>, String> {
        if let Some(key) = env("FREEFALL_DEXTER_KEY").filter(|key| !key.trim().is_empty()) {
            return Ok(Some(key));
        }
        if let Some(key) = self.keys.get("dexter").filter(|key| !key.trim().is_empty()) {
            return Ok(Some(key.clone()));
        }
        if let Some(names) = self.key_envs.get("dexter") {
            for name in names {
                if let Some(key) = env(name).filter(|key| !key.trim().is_empty()) {
                    return Ok(Some(key));
                }
            }
        }
        vault("dexter").map(|key| key.filter(|value| !value.trim().is_empty()))
    }
    pub fn configured_secrets(&self) -> Vec<String> {
        self.configured_secrets_with_sources(&|name| std::env::var(name).ok(), &credentials::read)
    }
    fn configured_secrets_with_sources(
        &self,
        env: &impl Fn(&str) -> Option<String>,
        vault: &impl Fn(&str) -> Result<Option<String>, String>,
    ) -> Vec<String> {
        let mut secrets: Vec<String> = self
            .keys
            .values()
            .filter(|v| !v.is_empty())
            .cloned()
            .collect();
        let vendors: BTreeSet<&str> = self
            .providers
            .keys()
            .chain(self.base_urls.keys())
            .chain(self.key_envs.keys())
            .chain(self.keys.keys())
            .map(|v| canonical_vendor(v))
            .collect();
        for vendor in vendors {
            let Ok(settings) = self.provider_settings_without_env(vendor) else {
                continue;
            };
            if !settings.require_key {
                continue;
            }
            for name in self.key_names(vendor, &settings) {
                if let Some(key) = env(&name).filter(|key| !key.is_empty()) {
                    secrets.push(key);
                }
            }
            if let Ok(Some(key)) = vault(vendor)
                && !key.is_empty()
            {
                secrets.push(key);
            }
        }
        if self
            .pointer
            .split(':')
            .next()
            .is_some_and(|vendor| vendor.trim() == "dexter")
            && let Ok(Some(key)) = self.dexter_key_with_sources(env, vault)
        {
            secrets.push(key);
        }
        let unique: BTreeSet<String> = secrets.into_iter().collect();
        let mut secrets: Vec<String> = unique.into_iter().collect();
        secrets.sort_by_key(|key| std::cmp::Reverse(key.len()));
        secrets
    }
    pub fn base_url(&self, vendor: &str) -> Result<String, String> {
        self.provider_settings(vendor)
            .map(|settings| settings.base_url)
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create config folder: {e}"))?;
        }
        let text = toml::to_string_pretty(&self.to_app_config())
            .map_err(|_| "cannot serialize config".to_owned())?;
        if text.len() as u64 > MAX_CONFIG_BYTES {
            return Err("serialized config exceeds 1 MiB".into());
        }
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
                // SAFETY: both terminated strings remain valid for this synchronous call.
                if unsafe {
                    ReplaceFileW(
                        old.as_ptr(),
                        new.as_ptr(),
                        std::ptr::null(),
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                } == 0
                {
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
}
fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn parse(raw: &str) -> Result<Config, String> {
        Config::from_toml_with_overrides(raw, &BTreeMap::new())
    }

    #[test]
    fn nested_tables_control_the_runtime_and_preserve_unspecified_defaults() {
        let cfg = parse(
            r#"
[general]
dry_run = false
max_turns = 9
timeout_seconds = 47
max_tokens = 1200
confirm_actions = false
[capture]
jpeg_quality = 63
max_frames_in_memory = 2
hidden_apps = ["vault.exe"]
[planner]
spec = "localserver:vision:latest"
temperature = 0.7
[decider]
spec = "local"
enabled = false
[stt]
spec = "whisper-local:whisper-1"
language = "en"
local_url = "http://127.0.0.1:9001/v1"
end_of_speech_pause_ms = 650
[providers.localserver]
base_url = "http://localhost:1234/v1"
require_key = false
"#,
        )
        .unwrap();
        assert!(!cfg.dry_run);
        assert_eq!(
            (cfg.max_turns, cfg.session_timeout_seconds, cfg.max_tokens),
            (9, 47, 1200)
        );
        assert!(!cfg.confirmations);
        assert_eq!((cfg.jpeg_quality, cfg.max_frames_in_memory), (63, 2));
        assert_eq!(cfg.hidden_apps, ["vault.exe"]);
        assert_eq!(cfg.provider, "localserver:vision:latest");
        assert_eq!(cfg.temperature, 0.7);
        assert!(!cfg.decider_enabled);
        assert_eq!(cfg.stt_language, "en");
        assert_eq!(cfg.stt_local_url, "http://127.0.0.1:9001/v1");
        assert_eq!(cfg.end_of_speech_pause_ms, 650);
        assert_eq!(cfg.max_edge, 1280);
        assert!(cfg.providers.contains_key("nvidia"));
        assert!(
            !cfg.provider_settings_without_env("localserver")
                .unwrap()
                .require_key
        );
    }

    #[test]
    fn canonical_serialization_uses_current_adapter_fields_and_no_key_values() {
        let cfg = Config {
            provider: "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b".into(),
            dry_run: false,
            jpeg_quality: 55,
            keys: BTreeMap::from([("nvidia".into(), "private-fixture-key".into())]),
            ..Config::default()
        };
        let raw = toml::to_string_pretty(&cfg).unwrap();
        assert!(raw.contains("[general]"));
        assert!(raw.contains("[planner]"));
        assert!(raw.contains("[providers.nvidia]"));
        assert!(!raw.contains("private-fixture-key"));
        assert!(!raw.contains("[base_urls]"));
        assert!(!format!("{cfg:?}").contains("private-fixture-key"));
        let back: Config = toml::from_str(&raw).unwrap();
        back.validate().unwrap();
        assert_eq!(back.provider, cfg.provider);
        assert_eq!(back.jpeg_quality, 55);
        assert!(!back.dry_run);
        assert!(back.keys.is_empty());
    }

    #[test]
    fn nested_fields_override_legacy_fields_without_losing_unrelated_settings() {
        let cfg = parse(
            r#"
provider = "openai:old-model"
max_turns = 8
dry_run = true
stt = "whisper-local:whisper-1"
decider = "local"
[base_urls]
whisper-local = "http://127.0.0.1:9999/v1"
[keys]
openai = "CUSTOM_OPENAI_KEY"
[general]
dry_run = false
[planner]
spec = "nvidia:new:model"
"#,
        )
        .unwrap();
        assert_eq!(cfg.provider, "nvidia:new:model");
        assert_eq!(cfg.max_turns, 8);
        assert!(!cfg.dry_run);
        assert_eq!(cfg.stt_local_url, "http://127.0.0.1:9999/v1");
        assert_eq!(cfg.key_envs["openai"], ["CUSTOM_OPENAI_KEY"]);
        assert!(parse("[keys]\nopenai = 'sk-private-secret'\n").is_err());
    }

    #[test]
    fn app_overrides_win_after_file_and_legacy_environment_values() {
        let overrides = BTreeMap::from([
            ("FREEFALL_PROVIDER".into(), "openai:legacy".into()),
            ("FREEFALL_DRY_RUN".into(), "true".into()),
            ("APP_PLANNER_SPEC".into(), "nvidia:final:model".into()),
            (
                "APP_DECIDER_SPEC".into(),
                "structured:nvidia:final:judge".into(),
            ),
            ("APP_DRY_RUN".into(), "0".into()),
        ]);
        let cfg =
            Config::from_toml_with_overrides("[planner]\nspec='fake:demo'\n", &overrides).unwrap();
        assert_eq!(cfg.provider, "nvidia:final:model");
        assert_eq!(cfg.decider, "structured:nvidia:final:judge");
        assert!(!cfg.dry_run);
        assert!(
            Config::from_toml_with_overrides(
                "",
                &BTreeMap::from([("APP_DRY_RUN".into(), "probably".into())])
            )
            .is_err()
        );
    }

    #[test]
    fn first_colon_parser_preserves_the_complete_model_identifier() {
        assert_eq!(
            parse_model_spec("ollama:qwen2.5-vl:7b").unwrap(),
            ("ollama".into(), "qwen2.5-vl:7b".into())
        );
        for spec in [
            "",
            ":model",
            "provider:",
            "provider:  ",
            "bad provider:model",
            "provider:model\nline",
        ] {
            assert!(parse_model_spec(spec).is_err(), "{spec:?}");
        }
        assert!(
            parse("[planner]\nspec='missing:model'\n")
                .unwrap_err()
                .contains("unknown provider")
        );
    }

    #[test]
    fn local_speech_backend_can_omit_its_default_model() {
        let cfg = parse("[stt]\nspec='whisper-local'\n").unwrap();
        assert_eq!(cfg.stt, "whisper-local");
        assert_eq!(cfg.stt_local_url, "http://127.0.0.1:8178/v1");
        for spec in ["openai", "groq", "unknown", "whisper-local:"] {
            let raw = format!("[stt]\nspec='{spec}'\n");
            assert!(parse(&raw).is_err(), "accepted invalid speech spec {spec}");
        }
        for spec in ["none", "off", "whisper-local:whisper-1"] {
            let raw = format!("[stt]\nspec='{spec}'\n");
            assert!(parse(&raw).is_ok(), "rejected supported speech spec {spec}");
        }
    }

    #[test]
    fn provider_updates_are_atomic_and_preserve_registry_settings() {
        let mut cfg = Config::default();
        let wanted = ProviderConfig {
            base_url: "https://gateway.example/v1".into(),
            api_key_env: "CUSTOM_NVIDIA_KEY".into(),
            require_key: true,
        };
        cfg.set_provider_settings("nvidia", wanted.clone()).unwrap();
        assert_eq!(cfg.provider_settings_without_env("nvidia").unwrap(), wanted);
        let mut bad = wanted.clone();
        bad.base_url = "https://secret:password@example.com/v1".into();
        assert!(cfg.set_provider_settings("nvidia", bad).is_err());
        assert_eq!(cfg.provider_settings_without_env("nvidia").unwrap(), wanted);
        let back = parse(&toml::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(
            back.provider_settings_without_env("nvidia").unwrap(),
            wanted
        );
    }

    #[test]
    fn required_keys_are_resolved_for_each_request_and_optional_auth_skips_sources() {
        let cfg = Config::default();
        let settings = cfg.provider_settings_without_env("nvidia").unwrap();
        let calls = Cell::new(0usize);
        let environment = |name: &str| {
            assert_eq!(name, "NVIDIA_API_KEY");
            calls.set(calls.get() + 1);
            Some(format!("secret-{}", calls.get()))
        };
        assert_eq!(
            cfg.lookup_key("nvidia", &settings, &environment, &|_| panic!(
                "vault unnecessary"
            ))
            .unwrap()
            .as_deref(),
            Some("secret-1")
        );
        assert_eq!(
            cfg.lookup_key("nvidia", &settings, &environment, &|_| panic!(
                "vault unnecessary"
            ))
            .unwrap()
            .as_deref(),
            Some("secret-2")
        );
        let optional = ProviderConfig {
            require_key: false,
            ..settings.clone()
        };
        assert!(
            cfg.lookup_key(
                "nvidia",
                &optional,
                &|_| panic!("optional endpoint read environment"),
                &|_| panic!("optional endpoint read vault")
            )
            .unwrap()
            .is_none()
        );
        let error = cfg
            .lookup_key("nvidia", &settings, &|_| None, &|_| Ok(None))
            .unwrap_err();
        assert!(error.contains("NVIDIA_API_KEY"));
        assert!(!error.contains("secret-"));
    }

    #[test]
    fn secret_redaction_skips_external_sources_for_keyless_providers() {
        let cfg = Config {
            providers: BTreeMap::from([
                (
                    "optional".into(),
                    ProviderConfig {
                        base_url: "http://127.0.0.1:1234/v1".into(),
                        api_key_env: "OPTIONAL_TEST_KEY".into(),
                        require_key: false,
                    },
                ),
                (
                    "required".into(),
                    ProviderConfig {
                        base_url: "https://example.com/v1".into(),
                        api_key_env: "REQUIRED_TEST_KEY".into(),
                        require_key: true,
                    },
                ),
            ]),
            base_urls: BTreeMap::new(),
            key_envs: BTreeMap::new(),
            keys: BTreeMap::from([("optional".into(), "explicit-test-secret".into())]),
            ..Config::default()
        };
        let env_calls = Cell::new(0);
        let vault_calls = Cell::new(0);
        let secrets = cfg.configured_secrets_with_sources(
            &|name| {
                assert_eq!(
                    name, "REQUIRED_TEST_KEY",
                    "keyless provider read environment"
                );
                env_calls.set(env_calls.get() + 1);
                Some("environment-test-secret".into())
            },
            &|vendor| {
                assert_eq!(vendor, "required", "keyless provider read vault");
                vault_calls.set(vault_calls.get() + 1);
                Ok(Some("vault-test-secret".into()))
            },
        );
        assert_eq!((env_calls.get(), vault_calls.get()), (1, 1));
        assert_eq!(
            secrets.into_iter().collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "explicit-test-secret".to_owned(),
                "environment-test-secret".to_owned(),
                "vault-test-secret".to_owned(),
            ])
        );
    }

    #[test]
    fn legacy_dexter_key_names_do_not_require_a_model_provider() {
        let cfg = parse("[key_envs]\ndexter=['CUSTOM_DEXTER_KEY']\n").unwrap();
        assert_eq!(cfg.key_envs["dexter"], ["CUSTOM_DEXTER_KEY"]);
        assert!(!cfg.providers.contains_key("dexter"));
        let saved = toml::to_string(&cfg).unwrap();
        assert_eq!(
            parse(&saved).unwrap().key_envs["dexter"],
            ["CUSTOM_DEXTER_KEY"]
        );
        assert!(parse("[key_envs]\ndexter=['bad key name']\n").is_err());
        assert!(parse("[key_envs]\nunregistered=['UNKNOWN_TEST_KEY']\n").is_err());
    }

    #[test]
    fn dexter_credentials_remain_optional_and_preserve_their_lookup_order() {
        let mut cfg = Config::default();
        assert!(
            cfg.api_key("dexter")
                .unwrap_err()
                .contains("unknown provider")
        );
        assert!(
            cfg.dexter_key_with_sources(
                &|name| {
                    assert_eq!(name, "FREEFALL_DEXTER_KEY");
                    None
                },
                &|vendor| {
                    assert_eq!(vendor, "dexter");
                    Ok(None)
                },
            )
            .unwrap()
            .is_none()
        );
        cfg.keys
            .insert("dexter".into(), "in-memory-dexter-fixture".into());
        cfg.key_envs
            .insert("dexter".into(), vec!["CUSTOM_DEXTER_KEY".into()]);
        assert_eq!(
            cfg.dexter_key_with_sources(
                &|name| {
                    assert_eq!(name, "FREEFALL_DEXTER_KEY");
                    Some("environment-dexter-fixture".into())
                },
                &|_| panic!("environment override consulted vault"),
            )
            .unwrap()
            .as_deref(),
            Some("environment-dexter-fixture")
        );
        assert_eq!(
            cfg.dexter_key_with_sources(
                &|name| {
                    assert_eq!(name, "FREEFALL_DEXTER_KEY");
                    None
                },
                &|_| panic!("explicit key consulted vault"),
            )
            .unwrap()
            .as_deref(),
            Some("in-memory-dexter-fixture")
        );
        cfg.keys.clear();
        assert_eq!(
            cfg.dexter_key_with_sources(
                &|name| match name {
                    "FREEFALL_DEXTER_KEY" => None,
                    "CUSTOM_DEXTER_KEY" => Some("custom-dexter-fixture".into()),
                    _ => panic!("unexpected environment lookup"),
                },
                &|_| panic!("custom environment key consulted vault"),
            )
            .unwrap()
            .as_deref(),
            Some("custom-dexter-fixture")
        );
        assert_eq!(
            cfg.dexter_key_with_sources(&|_| None, &|vendor| {
                assert_eq!(vendor, "dexter");
                Ok(Some("vault-dexter-fixture".into()))
            },)
                .unwrap()
                .as_deref(),
            Some("vault-dexter-fixture")
        );
    }

    #[test]
    fn enabled_pointer_secret_is_included_in_redaction() {
        let cfg = Config {
            pointer: "dexter:ws://127.0.0.1:8770/ws".into(),
            providers: BTreeMap::new(),
            base_urls: BTreeMap::new(),
            ..Config::default()
        };
        let secrets = cfg.configured_secrets_with_sources(
            &|name| {
                assert_eq!(name, "FREEFALL_DEXTER_KEY");
                Some("pointer-redaction-fixture".into())
            },
            &|_| panic!("environment pointer key consulted vault"),
        );
        assert_eq!(secrets, ["pointer-redaction-fixture"]);
    }

    #[test]
    fn off_decider_alias_loads_and_uses_local_rules() {
        let cfg = parse("[decider]\nspec='off'\n").unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        assert_eq!(
            crate::decisions::risk(&cfg, "send email", None, &cancel).unwrap()["risk"],
            1.0
        );
        assert!(
            crate::decisions::finish(&cfg, "Task", None, &cancel)
                .unwrap_err()
                .starts_with("decision unverified:")
        );
    }

    #[test]
    fn bounds_and_unknown_nested_settings_fail_during_loading() {
        for raw in [
            "[general]\ntimeout_seconds=0",
            "[general]\nmax_turns=0",
            "[capture]\nmax_frames_in_memory=65",
            "[capture]\njpeg_quality=0",
            "[capture]\nhidden_apps=['']",
            "[planner]\ntemperature=nan",
            "[stt]\nlocal_url='https://remote.example/v1'",
            "[stt]\nend_of_speech_pause_ms=99",
            "[general]\nmax_tunrs=12",
            "[providers.custom]\nbase_url='https://example.com/v1'\napi_key='secret'",
            "[providers.custom]\nbase_url='https://example.com/v1'\nrequire_key=true",
        ] {
            assert!(parse(raw).is_err(), "accepted {raw}");
        }
    }

    #[test]
    fn explicit_missing_config_does_not_silently_load_defaults() {
        let path = std::env::temp_dir().join(format!(
            "freefall-missing-{}-{}.toml",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(
            Config::load(Some(&path))
                .unwrap_err()
                .contains("cannot read config")
        );
    }
}
