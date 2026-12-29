//! Native Freefall planner and loopback session server.

mod control;
mod control_security;
mod gate;
mod live;
mod local;
#[rustfmt::skip]
mod local_patterns;
mod pointer;
mod prompt;
mod routines;
mod task_queue;
#[rustfmt::skip]
mod queue_patterns;
mod session;

use std::collections::BTreeSet;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub use control::{control_call, control_call_at};
use freefall_client_core::owner;
use freefall_runtime::Config;
pub use routines::validate as validate_routines;

pub struct BrainHandle {
    pub url: String,
    pub owner_token: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    hub: Arc<Hub>,
    control: Option<control::Handle>,
}

impl BrainHandle {
    pub fn enable_control(&mut self) -> Result<(), String> {
        self.enable_control_at(&control::default_path()?)
    }
    pub fn enable_control_at(&mut self, path: &std::path::Path) -> Result<(), String> {
        if self.control.is_none() {
            self.control = Some(control::start(self.hub.clone(), path.to_owned())?);
        }
        Ok(())
    }
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.control = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for BrainHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) struct Hub {
    pub cfg: Config,
    pub owner_token: Option<String>,
    pub nonces: Mutex<BTreeSet<String>>,
    pub next_task: AtomicU64,
    pub sessions: AtomicUsize,
    pub acting: AtomicBool,
    pub stop: Arc<AtomicBool>,
    pub controls: control::Registry,
}

pub fn spawn(config: Config) -> Result<BrainHandle, String> {
    config.validate()?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("brain bind: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("brain address: {e}"))?;
    let owner_token = owner::random_hex()?;
    let stop = Arc::new(AtomicBool::new(false));
    let hub = hub(config, Some(owner_token.clone()), stop.clone())?;
    let child = hub.clone();
    let handle = thread::Builder::new()
        .name("freefall-brain".into())
        .spawn(move || {
            if let Err(error) = listen(listener, child) {
                eprintln!("Freefall brain stopped: {error}");
            }
        })
        .map_err(|e| format!("brain thread: {e}"))?;
    Ok(BrainHandle {
        url: owner::url(addr),
        owner_token,
        stop,
        thread: Some(handle),
        hub,
        control: None,
    })
}

pub fn serve(
    config: Config,
    addr: SocketAddr,
    owner_token: Option<String>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    config.validate()?;
    if !addr.ip().is_loopback() {
        return Err("the brain listens on loopback only".into());
    }
    let listener = TcpListener::bind(addr).map_err(|e| format!("brain bind: {e}"))?;
    let hub = hub(config, owner_token, stop)?;
    listen(listener, hub)
}

fn hub(
    cfg: Config,
    owner_token: Option<String>,
    stop: Arc<AtomicBool>,
) -> Result<Arc<Hub>, String> {
    if owner_token
        .as_ref()
        .is_some_and(|token| token.len() < 32 || token.len() > 256)
    {
        return Err("owner token must contain 32 to 256 bytes".into());
    }
    let random = owner::random_hex()?;
    let prefix = u64::from_str_radix(&random[..10], 16).map_err(|e| e.to_string())?;
    Ok(Arc::new(Hub {
        cfg,
        owner_token,
        nonces: Mutex::new(BTreeSet::new()),
        next_task: AtomicU64::new(prefix * 1024 + 1),
        sessions: AtomicUsize::new(0),
        acting: AtomicBool::new(false),
        stop,
        controls: Mutex::new(Default::default()),
    }))
}

fn listen(listener: TcpListener, hub: Arc<Hub>) -> Result<(), String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let mut children: Vec<JoinHandle<()>> = Vec::new();
    while !hub.stop.load(Ordering::Acquire) {
        children.retain(|h| !h.is_finished());
        match listener.accept() {
            Ok((stream, address)) if address.ip().is_loopback() => {
                if hub.sessions.fetch_add(1, Ordering::AcqRel) >= 8 {
                    hub.sessions.fetch_sub(1, Ordering::AcqRel);
                    drop(stream);
                    continue;
                }
                let child = hub.clone();
                match thread::Builder::new()
                    .name("freefall-session".into())
                    .spawn(move || {
                        struct Count(Arc<Hub>);
                        impl Drop for Count {
                            fn drop(&mut self) {
                                self.0.sessions.fetch_sub(1, Ordering::AcqRel);
                            }
                        }
                        let _count = Count(child.clone());
                        let _ = session::run(stream, child);
                    }) {
                    Ok(handle) => children.push(handle),
                    Err(error) => {
                        hub.sessions.fetch_sub(1, Ordering::AcqRel);
                        return Err(format!("session thread: {error}"));
                    }
                }
            }
            Ok((stream, _)) => drop(stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10))
            }
            Err(error) => return Err(format!("brain accept: {error}")),
        }
    }
    // Session sockets are nonblocking; every session observes stop within one poll.
    for child in children {
        let _ = child.join();
    }
    Ok(())
}

pub(crate) fn prepare(stream: &TcpStream) -> Result<(), String> {
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    Ok(())
}
