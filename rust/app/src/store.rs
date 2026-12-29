use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_HISTORY: usize = 250;
const MAX_ROUTINES: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryItem {
    pub at: f64,
    pub request: String,
    pub target: Option<String>,
    pub mode: String,
    pub state: String,
    pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Routine {
    pub name: String,
    pub target: String,
    pub request: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub history: Vec<HistoryItem>,
    pub routines: Vec<Routine>,
    pub recorded_routines: Vec<freefall_protocol::brain::Routine>,
    pub app_notes: BTreeMap<String, Vec<String>>,
    pub onboarding_complete: bool,
    pub remember_history: bool,
    pub speak_answers: bool,
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
        })
        .join("Freefall")
        .join("native")
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |t| t.as_secs_f64())
}

pub fn app_key(app: &str) -> String {
    let s = app.trim();
    let lower = s.to_lowercase();
    for suffix in [".exe", ".app"] {
        if lower.ends_with(suffix) {
            return s[..s.len() - suffix.len()].trim().to_lowercase();
        }
    }
    lower
}

pub fn scrub(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            let clean = word.trim_matches(['"', '\'', ',', ';']);
            if [
                "sk-",
                "sk_",
                "AIza",
                "ghp_",
                "github_pat_",
                "xoxb-",
                "xoxp-",
            ]
            .iter()
            .any(|prefix| clean.find(prefix).is_some_and(|at| clean.len() - at > 12))
            {
                "[secret removed]".into()
            } else {
                word.into()
            }
        })
        .collect();
    words.join(" ").chars().take(4000).collect()
}

pub fn scrub_secrets(text: &str, secrets: &[String]) -> String {
    let mut clean = text.to_owned();
    for secret in secrets.iter().filter(|key| !key.is_empty()) {
        clean = clean.replace(secret, "[secret removed]");
    }
    scrub(&clean)
}

pub fn configured_secrets(config: &freefall_runtime::Config) -> Vec<String> {
    let mut secrets: Vec<String> = config.keys.values().cloned().collect();
    for vendor in config.base_urls.keys().chain(config.key_envs.keys()) {
        if let Ok(Some(key)) = config.api_key(vendor) {
            secrets.push(key);
        }
    }
    secrets.sort_by_key(|key| std::cmp::Reverse(key.len()));
    secrets.dedup();
    secrets
}

impl Saved {
    pub fn load(path: &Path) -> Result<Self, String> {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("cannot open saved settings: {e}")),
        };
        if file.metadata().map_err(|e| e.to_string())?.len() > MAX_FILE {
            return Err("saved settings exceed 8 MiB".into());
        }
        let mut data = Vec::new();
        file.take(MAX_FILE + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() as u64 > MAX_FILE {
            return Err("saved settings exceed 8 MiB".into());
        }
        let saved: Self =
            serde_json::from_slice(&data).map_err(|e| format!("invalid saved settings: {e}"))?;
        saved.validate()?;
        Ok(saved)
    }

    pub fn validate(&self) -> Result<(), String> {
        freefall_brain::validate_routines(&self.recorded_routines, &[])?;
        if self.history.len() > MAX_HISTORY
            || self.routines.len() > MAX_ROUTINES
            || self.app_notes.len() > 10
        {
            return Err("saved settings contain too many entries".into());
        }
        for routine in &self.routines {
            validate_routine(routine)?;
        }
        for (app, notes) in &self.app_notes {
            if app.is_empty() || app.chars().count() > 256 || notes.len() > 5 {
                return Err("per-app notes exceed their limits".into());
            }
            if notes
                .iter()
                .any(|n| n.chars().count() > 200 || n.contains(['\n', '\r']))
            {
                return Err("each app note must be one line of at most 200 characters".into());
            }
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        atomic_write(
            path,
            &serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
    }

    pub fn record(&mut self, mut item: HistoryItem) {
        if !self.remember_history {
            return;
        }
        item.request = scrub(&item.request);
        item.summary = scrub(&item.summary);
        self.history.insert(0, item);
        self.history.truncate(MAX_HISTORY);
    }

    pub fn add_note(&mut self, app: &str, note: &str) -> Result<(), String> {
        let key = app_key(app);
        let note = note.trim();
        if key.is_empty()
            || key.chars().count() > 256
            || note.is_empty()
            || note.chars().count() > 200
        {
            return Err("name an app and a note of 1–200 characters".into());
        }
        if note.contains(['\r', '\n']) {
            return Err("app notes must fit on one line".into());
        }
        if !self.app_notes.contains_key(&key) && self.app_notes.len() >= 10 {
            return Err("notes already cover 10 apps".into());
        }
        let notes = self.app_notes.entry(key).or_default();
        if notes.len() >= 5 {
            return Err("that app already has five notes".into());
        }
        notes.push(note.to_owned());
        Ok(())
    }

    pub fn add_routine(&mut self, routine: Routine) -> Result<(), String> {
        validate_routine(&routine)?;
        if let Some(old) = self
            .routines
            .iter_mut()
            .find(|r| r.name.eq_ignore_ascii_case(&routine.name))
        {
            *old = routine;
        } else {
            if self.routines.len() >= MAX_ROUTINES {
                return Err("100 routines are already saved".into());
            }
            self.routines.push(routine);
        }
        Ok(())
    }
}

fn validate_routine(r: &Routine) -> Result<(), String> {
    if r.name.trim().is_empty() || r.name.chars().count() > 80 || r.name.contains(['\n', '\r']) {
        return Err("a routine name must be one line of 1–80 characters".into());
    }
    if r.target.trim().is_empty() || r.target.chars().count() > 256 {
        return Err("a routine needs one target app".into());
    }
    if r.request.trim().is_empty() || r.request.chars().count() > 4000 {
        return Err("a routine needs a request of 1–4000 characters".into());
    }
    Ok(())
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("saved file needs a parent directory")?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create data directory: {e}"))?;
    let nonce = freefall_client_core::owner::random_hex()?;
    let temp = parent.join(format!(".freefall-{nonce}.tmp"));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())?;
        drop(file);
        replace(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn replace(source: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let target: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: both buffers are NUL-terminated and remain valid for this call.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(target.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| format!("cannot replace saved file: {e}"))
}

#[cfg(not(windows))]
fn replace(source: &Path, target: &Path) -> Result<(), String> {
    fs::rename(source, target).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_match_one_normalized_app_and_reject_excess() {
        let mut saved = Saved::default();
        saved.add_note("Notepad.EXE", "Use plain text").unwrap();
        assert_eq!(saved.app_notes.get("notepad").unwrap(), &["Use plain text"]);
        assert!(!saved.app_notes.contains_key("notepad++"));
        assert!(saved.add_note("Notepad", "two\nlines").is_err());
    }

    #[test]
    fn history_is_opt_in_and_removes_obvious_key_material() {
        let item = HistoryItem {
            at: now(),
            request: "set sk-verylongsecretvalue".into(),
            target: None,
            mode: "dry-run".into(),
            state: "done".into(),
            summary: "ok".into(),
        };
        let mut saved = Saved::default();
        saved.record(item.clone());
        assert!(saved.history.is_empty());
        saved.remember_history = true;
        saved.record(item);
        assert!(!saved.history[0].request.contains("sk-very"));
        assert!(!scrub("key=sk-verylongsecretvalue").contains("sk-very"));
        assert_eq!(
            scrub_secrets("token=custom-token", &["custom-token".into()]),
            "token=[secret removed]"
        );
    }

    #[test]
    fn saved_state_round_trips_and_replaces_atomically() {
        let path = std::env::temp_dir()
            .join(format!(
                "freefall-store-{}",
                freefall_client_core::owner::random_hex().unwrap()
            ))
            .join("state.json");
        let mut saved = Saved::default();
        saved.add_note("notepad", "plain text").unwrap();
        saved.save(&path).unwrap();
        saved.onboarding_complete = true;
        saved.save(&path).unwrap();
        assert!(Saved::load(&path).unwrap().onboarding_complete);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
