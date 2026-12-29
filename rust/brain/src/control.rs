use crate::{Hub, control_security as security};
use freefall_client_core::owner;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_REQUEST: u64 = 262_144;
const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
pub(crate) type Registry = Mutex<BTreeMap<String, SyncSender<Request>>>;

pub(crate) struct Request {
    pub value: Value,
    pub reply: SyncSender<Result<Value, String>>,
    pub cancel: Arc<AtomicBool>,
    pub deadline: Instant,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    version: u32,
    pid: u32,
    port: u16,
    token: String,
}

pub(crate) struct Handle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
    token: String,
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if read_descriptor(&self.path).is_ok_and(|d| owner::matches(&d.token, &self.token)) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn default_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("LOCALAPPDATA is not set")?;
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or("user data directory is not set")?;
    Ok(base.join("Freefall/native/control.json"))
}

fn read_descriptor(path: &Path) -> Result<Descriptor, String> {
    security::owned(path, true)?;
    if !path.is_file() {
        return Err("control descriptor is not a file".into());
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(4097)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > 4096 {
        return Err("control descriptor is too large".into());
    }
    let descriptor: Descriptor =
        serde_json::from_slice(&data).map_err(|_| "invalid control descriptor")?;
    if descriptor.version != 1
        || descriptor.port == 0
        || descriptor.token.len() != 64
        || !descriptor.token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid control descriptor values".into());
    }
    Ok(descriptor)
}

fn request(descriptor: &Descriptor, value: Value, timeout: Duration) -> Result<Value, String> {
    let mut value = value
        .as_object()
        .cloned()
        .ok_or("control request must be an object")?;
    value.insert("token".into(), json!(descriptor.token));
    value.insert(
        "timeout_ms".into(),
        json!(timeout.as_millis().min(120_000) as u64),
    );
    let mut bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    if bytes.len() as u64 >= MAX_REQUEST {
        return Err("control request exceeds 256 KiB".into());
    }
    bytes.push(b'\n');
    let address = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, descriptor.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2).min(timeout))
        .map_err(|_| "the Freefall app control endpoint is offline")?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3).min(timeout)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(&bytes)
        .map_err(|e| format!("control send: {e}"))?;
    let mut bytes = Vec::new();
    let count = BufReader::new(stream)
        .take(MAX_RESPONSE + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|e| format!("control receive: {e}"))?;
    if count as u64 > MAX_RESPONSE || bytes.last() != Some(&b'\n') {
        return Err("control response exceeds its limit or is incomplete".into());
    }
    let response: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid control response")?;
    if let Some(error) = response["error"].as_str() {
        return Err(error.to_owned());
    }
    response
        .get("value")
        .cloned()
        .ok_or_else(|| "Freefall has no active shared app session".into())
}

pub fn control_call(value: Value, timeout: Duration) -> Result<Value, String> {
    control_call_at(&default_path()?, value, timeout)
}
pub fn control_call_at(path: &Path, value: Value, timeout: Duration) -> Result<Value, String> {
    if timeout.is_zero() || timeout > Duration::from_secs(120) {
        return Err("control timeout must be between 1 ms and 120 seconds".into());
    }
    let descriptor = read_descriptor(path)
        .map_err(|e| format!("start sharing in the Freefall app first: {e}"))?;
    request(&descriptor, value, timeout)
}

pub(crate) fn start(hub: Arc<Hub>, path: PathBuf) -> Result<Handle, String> {
    let dir = path
        .parent()
        .ok_or("control descriptor needs a parent directory")?;
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("control parent: {e}"))?;
        security::owned(parent, false)?;
    }
    fs::create_dir_all(dir).map_err(|e| format!("control directory: {e}"))?;
    security::secure(dir)?;
    if path.exists() {
        let prior = read_descriptor(&path)?;
        if request(&prior, json!({"op":"ping"}), Duration::from_millis(500)).is_ok() {
            return Err("another Freefall app already owns the control endpoint".into());
        }
        fs::remove_file(&path).map_err(|e| format!("remove stale control descriptor: {e}"))?;
    }
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("control bind: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let token = owner::random_hex()?;
    let descriptor = Descriptor {
        version: 1,
        pid: std::process::id(),
        port: listener.local_addr().map_err(|e| e.to_string())?.port(),
        token: token.clone(),
    };
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .map_err(|e| format!("create control descriptor: {e}"))?;
    if let Err(error) = security::secure(&path) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    serde_json::to_writer(&mut file, &descriptor).map_err(|e| e.to_string())?;
    file.write_all(b"\n")
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    drop(file);
    let stop = Arc::new(AtomicBool::new(false));
    let child_stop = stop.clone();
    let child_token = token.clone();
    let active = Arc::new(AtomicUsize::new(0));
    let thread = thread::Builder::new()
        .name("freefall-control".into())
        .spawn(move || {
            while !child_stop.load(Ordering::Acquire) && !hub.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, address)) if address.ip().is_loopback() => {
                        if active.fetch_add(1, Ordering::AcqRel) >= 8 {
                            active.fetch_sub(1, Ordering::AcqRel);
                            continue;
                        }
                        let count = active.clone();
                        let hub = hub.clone();
                        let token = child_token.clone();
                        let stop = child_stop.clone();
                        let child = thread::Builder::new()
                            .name("freefall-control-call".into())
                            .spawn(move || {
                                struct Count(Arc<AtomicUsize>);
                                impl Drop for Count {
                                    fn drop(&mut self) {
                                        self.0.fetch_sub(1, Ordering::AcqRel);
                                    }
                                }
                                let _count = Count(count);
                                let _ = connection(stream, &token, &hub, &stop);
                            });
                        if child.is_err() {
                            active.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
            }
        })
        .map_err(|e| format!("control listener: {e}"))?;
    Ok(Handle {
        stop,
        thread: Some(thread),
        path,
        token,
    })
}

fn connection(
    mut stream: TcpStream,
    token: &str,
    hub: &Hub,
    stop: &AtomicBool,
) -> Result<(), String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let mut line = Vec::new();
    BufReader::new(stream.try_clone().map_err(|e| e.to_string())?)
        .take(MAX_REQUEST + 1)
        .read_until(b'\n', &mut line)
        .map_err(|e| e.to_string())?;
    if line.len() as u64 > MAX_REQUEST || line.last() != Some(&b'\n') {
        return Err("control request exceeds its limit or is incomplete".into());
    }
    let mut value: Value = serde_json::from_slice(&line).map_err(|_| "invalid control JSON")?;
    if !value["token"]
        .as_str()
        .is_some_and(|presented| owner::matches(presented, token))
    {
        return Err("control authentication failed".into());
    }
    let object = value
        .as_object_mut()
        .ok_or("control request must be an object")?;
    object.remove("token");
    let timeout = object
        .remove("timeout_ms")
        .and_then(|n| n.as_u64())
        .unwrap_or(30_000)
        .clamp(1, 120_000);
    let result = if value["op"] == "ping" {
        Ok(json!({"pid":std::process::id()}))
    } else {
        let sender = {
            let registry = hub
                .controls
                .lock()
                .map_err(|_| "control session lock failed")?;
            if registry.len() != 1 {
                None
            } else {
                registry.values().next().cloned()
            }
        };
        if let Some(sender) = sender {
            let (reply, receiver) = mpsc::sync_channel(1);
            let cancel = Arc::new(AtomicBool::new(false));
            let deadline = Instant::now() + Duration::from_millis(timeout);
            match sender.try_send(Request {
                value,
                reply,
                cancel: cancel.clone(),
                deadline,
            }) {
                Err(_) => Err("Freefall control queue is busy".into()),
                Ok(()) => loop {
                    match receiver.recv_timeout(Duration::from_millis(20)) {
                        Ok(result) => break result,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            break Err("Freefall app session disconnected".into());
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if Instant::now() >= deadline
                                || stop.load(Ordering::Acquire)
                                || hub.stop.load(Ordering::Acquire)
                            {
                                cancel.store(true, Ordering::Release);
                                break Err("Freefall control request timed out or stopped".into());
                            }
                        }
                    }
                },
            }
        } else {
            Err("Freefall needs exactly one active shared app session".into())
        }
    };
    let response = match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"error":error}),
    };
    let mut bytes = serde_json::to_vec(&response).map_err(|e| e.to_string())?;
    if bytes.len() as u64 >= MAX_RESPONSE {
        return Err("control response exceeds 16 MiB".into());
    }
    bytes.push(b'\n');
    stream.write_all(&bytes).map_err(|e| e.to_string())
}
