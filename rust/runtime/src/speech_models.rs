//! The original application's immutable speech-model catalog. Downloads are opt-in.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::Config;

#[derive(Clone, Copy, Debug)]
pub struct ModelFile {
    pub name: &'static str,
    pub remote: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub spec: &'static str,
    pub label: &'static str,
    pub folder: &'static str,
    pub repository: &'static str,
    pub revision: &'static str,
    pub older_revisions: &'static [&'static str],
    pub files: &'static [ModelFile],
}

// Provenance: src/freefall/audio/local_speech.py at 07f946267b24154658c5506bef07ae13e83a074e.
pub static MODELS: &[Model] = &[
    Model {
        spec: "parakeet:v3",
        label: "Parakeet v3",
        folder: "parakeet-tdt-0.6b-v3-int8",
        repository: "istupakov/parakeet-tdt-0.6b-v3-onnx",
        revision: "676e7dfc730a954fba4463b3c03611ab513fa273",
        older_revisions: &[
            "52f237ef8ceb35228717b31a9f689eec2b5d704b",
            "30888a17aa193ffcca9f8c9348bc03cee370bcc5",
        ],
        files: &[
            ModelFile {
                name: "config.json",
                remote: "config.json",
                bytes: 131,
                sha256: "7bca5613d27a6afbd685bc7fed04a216e75370c5e62db1d14dbd97bbdc8b29cd",
            },
            ModelFile {
                name: "vocab.txt",
                remote: "vocab.txt",
                bytes: 93939,
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            },
            ModelFile {
                name: "decoder_joint-model.int8.onnx",
                remote: "decoder_joint-model.int8.onnx",
                bytes: 18202004,
                sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
            },
            ModelFile {
                name: "encoder-model.int8.onnx",
                remote: "encoder-model.int8.onnx",
                bytes: 652183999,
                sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
            },
        ],
    },
    Model {
        spec: "canary:180m-flash",
        label: "Canary 180M Flash",
        folder: "canary-180m-flash-mix",
        repository: "istupakov/canary-180m-flash-onnx",
        revision: "a5a8427ca53ed2a2f3e7ef61b7bb5fe9c77b50cb",
        older_revisions: &[],
        files: &[
            ModelFile {
                name: "config.json",
                remote: "config.json",
                bytes: 193,
                sha256: "9aaa81c1b2c812b338e9ad4fbe008ce5e8f0dea54adcf7730b5409af0e494734",
            },
            ModelFile {
                name: "vocab.txt",
                remote: "vocab.txt",
                bytes: 53555,
                sha256: "2dae6fc7815f9640645e0c765522b278ee0cef49b482d91f6913e334628d3e77",
            },
            ModelFile {
                name: "decoder-model.mix.onnx",
                remote: "decoder-model.int8.onnx",
                bytes: 85230868,
                sha256: "ee46ef52e0c998483814808e6fac5e7bb004e1356aadd478b237fb15798fc5bd",
            },
            ModelFile {
                name: "encoder-model.mix.onnx",
                remote: "encoder-model.onnx",
                bytes: 497185209,
                sha256: "26bb3b5d51019dc52ab2896204e39544b1df38612c36a9f653db44380fa37bff",
            },
        ],
    },
    Model {
        spec: "whisper:small",
        label: "Whisper Small",
        folder: "whisper-small-quantized",
        repository: "onnx-community/whisper-small",
        revision: "36050c46d777d46dc4b5f43f6d90574fc38f8732",
        older_revisions: &[],
        files: &[
            ModelFile {
                name: "config.json",
                remote: "config.json",
                bytes: 2227,
                sha256: "457854d452f17661e197d74aee12b8e74fb75ba30ebfaa7426d0d61ea1e08a18",
            },
            ModelFile {
                name: "vocab.json",
                remote: "vocab.json",
                bytes: 1036584,
                sha256: "50d6a919f0a0601d56a04eb583c780d18553aa388254ba3158eb6a00f13e2c1a",
            },
            ModelFile {
                name: "added_tokens.json",
                remote: "added_tokens.json",
                bytes: 34604,
                sha256: "9715fd2243b6f06a5858b5e32950d2853f73dd5bc201aafcf76f5082a2d8acd1",
            },
            ModelFile {
                name: "encoder_model_quantized.onnx",
                remote: "onnx/encoder_model_quantized.onnx",
                bytes: 92326160,
                sha256: "a43a83f3c5361cd591cfa7c36f14b43cf7cb22f47a415cc14a8d557be800fa92",
            },
            ModelFile {
                name: "decoder_model_merged_quantized.onnx",
                remote: "onnx/decoder_model_merged_quantized.onnx",
                bytes: 156750845,
                sha256: "ec07c3cbb64172c39791e26ee870a65ac22b458c36722bfe2776b3dbf741e0c9",
            },
        ],
    },
    Model {
        spec: "whisper:turbo",
        label: "Whisper Large v3 Turbo",
        folder: "whisper-large-v3-turbo-quantized",
        repository: "onnx-community/whisper-large-v3-turbo",
        revision: "360ebcde2559d60bb474678be3c1de9ef347d01a",
        older_revisions: &[],
        files: &[
            ModelFile {
                name: "config.json",
                remote: "config.json",
                bytes: 1332,
                sha256: "35cd83669f75bc2867f3b3a4461850392d5e308cd6ea951c3700539883c28df1",
            },
            ModelFile {
                name: "vocab.json",
                remote: "vocab.json",
                bytes: 1036558,
                sha256: "e2aa043ef015641d363d8288e7c241c85e36a5c761fb303598e0710233344387",
            },
            ModelFile {
                name: "added_tokens.json",
                remote: "added_tokens.json",
                bytes: 34648,
                sha256: "3c51f66c4c21f9e126970078f11ae77a78c74aee8df606ee9daba86e467108e0",
            },
            ModelFile {
                name: "encoder_model_quantized.onnx",
                remote: "onnx/encoder_model_quantized.onnx",
                bytes: 644822195,
                sha256: "d2f853dc3254fdc0079f55dd4433ea716ac98ec5574d3b475f288f2a77cebba9",
            },
            ModelFile {
                name: "decoder_model_merged_quantized.onnx",
                remote: "onnx/decoder_model_merged_quantized.onnx",
                bytes: 439936716,
                sha256: "61481bd3be3a445d5a4b9070e8f8b2c6cc4fbbbbdc9f0e7ed048a132b8b84e0d",
            },
        ],
    },
];

#[derive(Clone, Debug, Serialize)]
pub struct ModelStatus {
    pub spec: String,
    pub label: String,
    pub path: PathBuf,
    pub installed: bool,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub problem: Option<String>,
}

pub fn models_root() -> PathBuf {
    if let Some(path) = std::env::var_os("FREEFALL_MODELS_DIR").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        if let Ok(tail) = path.strip_prefix("~") {
            return crate::config::home().join(tail);
        }
        return path;
    }
    crate::config::home().join(".freefall").join("models")
}

pub fn model(spec: &str) -> Result<&'static Model, String> {
    MODELS
        .iter()
        .find(|m| m.spec == spec)
        .ok_or_else(|| format!("unknown on-device speech model {spec}"))
}

pub fn list_models() -> Result<Vec<ModelStatus>, String> {
    Ok(MODELS.iter().map(|m| {
        let path = models_root().join(m.folder);
        let total_bytes = m.files.iter().map(|f| f.bytes).sum();
        let downloaded_bytes = m.files.iter().filter_map(|f| fs::metadata(path.join(f.name)).ok().filter(|v| v.is_file() && v.len() == f.bytes).map(|_| f.bytes)).sum();
        ModelStatus {spec:m.spec.into(),label:m.label.into(),path,installed:downloaded_bytes==total_bytes,downloaded_bytes,total_bytes,problem:(downloaded_bytes!=total_bytes).then(|| "Model files are missing or have the wrong size. Install the model before transcription.".into())}
    }).collect())
}

pub(crate) fn verify_model(spec: &str, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let m = model(spec)?;
    let folder = models_root().join(m.folder);
    for f in m.files {
        verify_file(&folder.join(f.name), f, cancel).map_err(|error| {
            format!("{spec}: {error}; run freefall speech-model install {spec}")
        })?;
    }
    Ok(folder)
}

fn verify_file(path: &Path, expected: &ModelFile, cancel: &AtomicBool) -> Result<(), String> {
    let mut input = File::open(path).map_err(|_| format!("missing {}", expected.name))?;
    if !input.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("model input is not a regular file".into());
    }
    if input.metadata().map_err(|e| e.to_string())?.len() != expected.bytes {
        return Err(format!("wrong size for {}", expected.name));
    }
    let digest = checksum(&mut input, cancel)?;
    if digest != expected.sha256 {
        return Err(format!("checksum mismatch for {}", expected.name));
    }
    Ok(())
}

fn checksum(input: &mut dyn Read, cancel: &AtomicBool) -> Result<String, String> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        crate::providers::checked(cancel)?;
        let read = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hex(&hash.finalize()))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct InstallLock(PathBuf);
impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn download_model(
    config: &Config,
    spec: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, String> {
    crate::providers::checked(cancel)?;
    let m = model(spec)?;
    let folder = models_root().join(m.folder);
    fs::create_dir_all(&folder).map_err(|e| format!("cannot create model directory: {e}"))?;
    reject_link(&folder)?;
    let lock = folder.join(".install.lock");
    OpenOptions::new().write(true).create_new(true).open(&lock).map_err(|_| "speech-model operation already active; remove .install.lock only after confirming no installer is running")?;
    let _lock = InstallLock(lock);
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(
            config.request_timeout_seconds.max(3600),
        ))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| e.to_string())?;
    let total = m.files.iter().map(|f| f.bytes).sum();
    let mut done = 0;
    for file in m.files {
        crate::providers::checked(cancel)?;
        let target = folder.join(file.name);
        if verify_file(&target, file, cancel).is_ok() {
            done += file.bytes;
            progress(done, total);
            continue;
        }
        let temporary = folder.join(format!(".{}.{}.part", file.name, std::process::id()));
        let result = (|| {
            let mut last_error = String::new();
            for revision in std::iter::once(m.revision).chain(m.older_revisions.iter().copied()) {
                crate::providers::checked(cancel)?;
                let url = format!(
                    "https://huggingface.co/{}/resolve/{}/{}",
                    m.repository, revision, file.remote
                );
                let attempt = (|| {
                    let response = client.get(url).send().map_err(|e| {
                        format!(
                            "model download failed: {}",
                            if e.is_timeout() {
                                "timeout"
                            } else {
                                "connection failed"
                            }
                        )
                    })?;
                    if !response.status().is_success() {
                        return Err(format!(
                            "model download returned HTTP {}",
                            response.status().as_u16()
                        ));
                    }
                    let mut output = File::create(&temporary).map_err(|e| e.to_string())?;
                    let mut input = response.take(file.bytes + 1);
                    let mut received = 0u64;
                    let mut hash = Sha256::new();
                    let mut buffer = [0u8; 65536];
                    loop {
                        crate::providers::checked(cancel)?;
                        let n = input
                            .read(&mut buffer)
                            .map_err(|_| "model download interrupted")?;
                        if n == 0 {
                            break;
                        }
                        received += n as u64;
                        if received > file.bytes {
                            return Err("model download exceeded pinned size".into());
                        }
                        output.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
                        hash.update(&buffer[..n]);
                        progress(done + received, total);
                    }
                    if received != file.bytes || hex(&hash.finalize()) != file.sha256 {
                        return Err(format!("download integrity check failed for {}", file.name));
                    }
                    output.sync_all().map_err(|e| e.to_string())?;
                    drop(output);
                    if target.exists() {
                        fs::remove_file(&target).map_err(|e| e.to_string())?;
                    }
                    fs::rename(&temporary, &target).map_err(|e| e.to_string())?;
                    Ok(())
                })();
                match attempt {
                    Ok(()) => return Ok(()),
                    Err(error) => last_error = error,
                }
            }
            Err(last_error)
        })();
        let _ = fs::remove_file(&temporary);
        result?;
        done += file.bytes;
        progress(done, total);
    }
    Ok(folder)
}

fn reject_link(path: &Path) -> Result<(), String> {
    let info = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return Err("refusing a speech-model directory that is a reparse point".into());
        }
    }
    if info.file_type().is_symlink() {
        return Err("refusing a speech-model directory that is a symlink".into());
    }
    Ok(())
}

pub fn remove_model(spec: &str) -> Result<(), String> {
    let m = model(spec)?;
    let folder = models_root().join(m.folder);
    if !folder.exists() {
        return Ok(());
    }
    reject_link(&folder)?;
    if folder.join(".install.lock").exists() {
        return Err("speech-model download is active".into());
    }
    crate::local_speech::unload(spec)?;
    fs::remove_dir_all(&folder).map_err(|e| format!("cannot remove {}: {e}", folder.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_is_pinned_and_paths_are_flat() {
        assert_eq!(MODELS.len(), 4);
        for m in MODELS {
            assert_eq!(m.revision.len(), 40);
            assert!(!m.folder.contains(['/', '\\']));
            for f in m.files {
                assert_eq!(f.sha256.len(), 64);
                assert!(f.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
                assert!(f.bytes > 0);
                assert!(!f.name.contains(['/', '\\']));
            }
        }
    }
    #[test]
    fn checksum_checks_cancel_and_known_digest() {
        let cancel = AtomicBool::new(false);
        assert_eq!(
            checksum(&mut &b"abc"[..], &cancel).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(checksum(&mut &b"abc"[..], &cancel).is_err());
    }
}
