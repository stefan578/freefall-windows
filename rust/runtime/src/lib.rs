//! Native runtime shared by the Windows desktop app and brain.

pub mod addressed;
mod addressed_data;
pub mod audio;
pub mod codex;
pub mod config;
pub mod credentials;
mod decision_patterns;
pub mod decisions;
mod frames;
mod gemini_actions;
pub mod local_decisions;
mod local_patterns;
pub mod local_speech;
pub mod providers;
pub mod realtime;
pub mod speech_models;

pub use config::{
    AppConfig, CaptureConfig, Config, GeneralConfig, ProviderConfig, RoleConfig, SttConfig,
    default_config_path, parse_model_spec,
};
