//! The user's Codex app-server, with tools disabled and Freefall commands as
//! one dynamic tool. No Python, shell wrapper, or API-key login substitution.

use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

#[path = "codex_discovery.rs"]
mod discovery;

use serde_json::{Value, json};

use crate::{
    Config,
    providers::{Message, checked, image_url},
};

const MAX_RPC: usize = 8 * 1024 * 1024;
const DISABLE: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "apps",
    "plugins",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "in_app_browser",
    "image_generation",
    "view_image",
    "multi_agent",
    "multi_agent_v2",
    "memories",
    "hooks",
    "goals",
    "sleep_tool",
    "tool_suggest",
    "web_search_request",
    "web_search_cached",
    "standalone_web_search",
    "skill_mcp_dependency_install",
    "request_permissions_tool",
];

fn executable(config: &Config, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let paths = discovery::candidates(config.codex_bin.trim())?;
    let first = paths
        .first()
        .cloned()
        .ok_or("no trusted Codex CLI was found")?;
    if paths.len() == 1 || !config.codex_bin.trim().is_empty() {
        return Ok(first);
    }
    type Probe = (PathBuf, std::time::SystemTime, u64, bool, Instant);
    static PROBES: std::sync::OnceLock<std::sync::Mutex<Vec<Probe>>> = std::sync::OnceLock::new();
    let probes = PROBES.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    let deadline = Instant::now() + Duration::from_secs(5);
    for path in paths {
        checked(cancel)?;
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let stamp = std::fs::metadata(&path)
            .ok()
            .and_then(|metadata| Some((metadata.modified().ok()?, metadata.len())));
        let cached = stamp.and_then(|(modified, size)| {
            probes.lock().ok().and_then(|cache| {
                cache
                    .iter()
                    .find(|(name, time, length, worked, when)| {
                        name == &path
                            && *time == modified
                            && *length == size
                            && (*worked || when.elapsed() < Duration::from_secs(60))
                    })
                    .map(|probe| probe.3)
            })
        });
        let worked = cached.unwrap_or_else(|| {
            captured_for(&path, &["--version".into()], cancel, remaining).is_ok()
        });
        if cached.is_none()
            && let Some((modified, size)) = stamp
            && let Ok(mut cache) = probes.lock()
        {
            cache.retain(|probe| probe.0 != path);
            if cache.len() >= 64 {
                cache.remove(0);
            }
            cache.push((path.clone(), modified, size, worked, Instant::now()));
        }
        if worked {
            return Ok(path);
        }
    }
    checked(cancel)?;
    Ok(first)
}

fn command(path: &PathBuf, args: &[String]) -> Command {
    let mut cmd = Command::new(path);
    cmd.args(args).env_clear();
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "CODEX_HOME",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("PATH", discovery::child_path(path));
    cmd.current_dir(crate::config::home());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            #[cfg(windows)]
            if let Some(root) = std::env::var_os("SystemRoot") {
                use std::os::windows::process::CommandExt;
                let _ = Command::new(PathBuf::from(root).join("System32/taskkill.exe"))
                    .args(["/F", "/T", "/PID", &self.0.id().to_string()])
                    .creation_flags(0x0800_0000)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn captured(
    path: &PathBuf,
    args: &[String],
    config: &Config,
    cancel: &AtomicBool,
) -> Result<String, String> {
    captured_for(
        path,
        args,
        cancel,
        Duration::from_secs(config.request_timeout_seconds.min(30)),
    )
}

fn captured_for(
    path: &PathBuf,
    args: &[String],
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String, String> {
    let mut process = Process(
        command(path, args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "cannot start Codex CLI")?,
    );
    let stdout = process
        .0
        .stdout
        .take()
        .ok_or("Codex stdout is unavailable")?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut body = String::new();
        let result = stdout
            .take(MAX_RPC as u64 + 1)
            .read_to_string(&mut body)
            .map(|_| body)
            .map_err(|_| "cannot read Codex output");
        let _ = tx.send(result);
    });
    let deadline = Instant::now() + timeout;
    loop {
        checked(cancel)?;
        if Instant::now() >= deadline {
            return Err("Codex CLI startup check timed out".into());
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(result) => {
                let text = result?;
                if text.len() > MAX_RPC {
                    return Err("Codex CLI output exceeded its limit".into());
                }
                let status = loop {
                    checked(cancel)?;
                    if Instant::now() >= deadline {
                        return Err("Codex CLI startup check timed out".into());
                    }
                    if let Some(status) = process
                        .0
                        .try_wait()
                        .map_err(|_| "cannot wait for Codex CLI")?
                    {
                        break status;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                };
                if !status.success() {
                    return Err("Codex CLI startup check failed".into());
                }
                return Ok(text);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Codex CLI startup reader stopped".into());
            }
        }
    }
}

fn launch_args(
    path: &PathBuf,
    config: &Config,
    cancel: &AtomicBool,
) -> Result<(Vec<String>, BTreeSet<String>), String> {
    let output = captured(path, &["features".into(), "list".into()], config, cancel)?;
    let available: BTreeSet<&str> = output
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    if !available.contains("shell_tool") {
        return Err(
            "this Codex CLI cannot disable shell_tool; update it before using ChatGPT in Freefall"
                .into(),
        );
    }
    let mut flags = Vec::new();
    for feature in DISABLE {
        if available.contains(feature) {
            flags.extend(["--disable".into(), (*feature).into()]);
        }
    }
    let mut list = flags.clone();
    list.extend(["mcp".into(), "list".into(), "--json".into()]);
    let servers: Value = serde_json::from_str(&captured(path, &list, config, cancel)?)
        .map_err(|_| "Codex MCP server list is invalid JSON")?;
    let servers = servers
        .as_array()
        .ok_or("Codex MCP server list is not an array")?;
    let mut disabled = BTreeSet::new();
    for server in servers {
        let name = server["name"]
            .as_str()
            .filter(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            })
            .ok_or("cannot safely disable a configured Codex MCP server")?;
        disabled.insert(name.to_owned());
    }
    let provider = config
        .extra
        .get("codex_provider")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("openai");
    if provider.len() > 100
        || !provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err("codex_provider contains unsupported characters".into());
    }
    let mut args = vec!["app-server".into()];
    args.extend(flags);
    // -c wins over the user's config.toml; the ChatGPT login lives under the
    // built-in "openai" provider even when a relay is configured as model_provider.
    args.extend(["-c".into(), format!("model_provider=\"{provider}\"")]);
    args.extend(["-c".into(), "web_search=\"disabled\"".into()]);
    for name in &disabled {
        args.extend(["-c".into(), format!("mcp_servers.{name}.enabled=false")]);
    }
    Ok((args, disabled))
}

struct Rpc {
    _process: Process,
    input: ChildStdin,
    receiver: Receiver<Result<Value, String>>,
    pending: VecDeque<Value>,
    next: u64,
}

impl Rpc {
    fn start(path: &PathBuf, args: &[String], config: &Config) -> Result<Self, String> {
        let directory = if config.codex_workdir.is_empty() {
            crate::config::default_data_dir().join("codex-work")
        } else {
            PathBuf::from(&config.codex_workdir)
        };
        if !directory.is_absolute() {
            return Err("codex_workdir must be absolute".into());
        }
        std::fs::create_dir_all(&directory).map_err(|_| "cannot create Codex work folder")?;
        let mut cmd = command(path, args);
        cmd.current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = Process(cmd.spawn().map_err(|_| "cannot start Codex app-server")?);
        let input = child.0.stdin.take().ok_or("Codex stdin unavailable")?;
        let stdout = child.0.stdout.take().ok_or("Codex stdout unavailable")?;
        let (tx, receiver) = mpsc::sync_channel(32);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                let count = match reader
                    .by_ref()
                    .take(MAX_RPC as u64 + 1)
                    .read_line(&mut line)
                {
                    Ok(n) => n,
                    Err(_) => {
                        let _ = tx.send(Err("Codex stream read failed".into()));
                        return;
                    }
                };
                if count == 0 {
                    return;
                }
                if count > MAX_RPC {
                    let _ = tx.send(Err("Codex JSON-RPC message exceeded its limit".into()));
                    return;
                }
                let value =
                    serde_json::from_str(&line).map_err(|_| "Codex sent invalid JSON-RPC".into());
                if tx.send(value).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            _process: child,
            input,
            receiver,
            pending: VecDeque::new(),
            next: 0,
        })
    }
    fn send(&mut self, value: &Value) -> Result<(), String> {
        let line = serde_json::to_vec(value).map_err(|_| "cannot encode Codex request")?;
        self.input
            .write_all(&line)
            .and_then(|_| self.input.write_all(b"\n"))
            .and_then(|_| self.input.flush())
            .map_err(|_| "cannot write Codex request".into())
    }
    fn receive(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Value, String> {
        loop {
            checked(cancel)?;
            if Instant::now() >= deadline {
                return Err("Codex turn timed out".into());
            }
            match self.receiver.recv_timeout(Duration::from_millis(40)) {
                Ok(value) => return value,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("Codex app-server stopped".into());
                }
            }
        }
    }
    fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"id":id,"method":method,"params":params}))?;
        loop {
            let value = self.receive(deadline, cancel)?;
            if value["id"] == id && value.get("method").is_none() {
                if value.get("error").is_some() {
                    let detail = clean_detail(value["error"]["message"].as_str().unwrap_or(""));
                    return Err(if detail.is_empty() {
                        format!("Codex {method} failed")
                    } else {
                        format!("Codex {method} failed: {detail}")
                    });
                }
                return Ok(value["result"].clone());
            }
            if value.get("id").is_some() && value.get("method").is_some() {
                self.send(&json!({"id":value["id"],"error":{"code":-32601,"message":"not supported by Freefall"}}))?;
            } else {
                if self.pending.len() >= 256 {
                    return Err("Codex sent too many queued notifications".into());
                }
                self.pending.push_back(value);
            }
        }
    }
    fn next(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Value, String> {
        if let Some(value) = self.pending.pop_front() {
            Ok(value)
        } else {
            self.receive(deadline, cancel)
        }
    }
}

fn freefall_lines(value: &Value) -> Result<Vec<String>, String> {
    let owned;
    let args = if let Some(raw) = value.as_str() {
        owned = serde_json::from_str::<Value>(raw)
            .map_err(|_| "Codex tool arguments are invalid JSON")?;
        &owned
    } else {
        value
    };
    let lines = args["lines"]
        .as_array()
        .ok_or("Codex freefall_commands needs lines")?;
    if lines.is_empty() || lines.len() > 24 {
        return Err("Codex freefall_commands needs 1..24 lines".into());
    }
    lines
        .iter()
        .map(|value| {
            let line = value.as_str().ok_or("Codex command line is not text")?;
            if line.len() > 32768 || line.contains(['\r', '\n']) {
                return Err("Codex command line is oversized or contains embedded lines".into());
            }
            Ok(line.to_owned())
        })
        .collect()
}

fn validate_account(account: &Value) -> Result<(), String> {
    if account["account"].is_null() && account["requiresOpenaiAuth"] != false {
        return Err("Codex is signed out; run codex login and sign in with ChatGPT".into());
    }
    Ok(())
}

/// Longer provider bodies can be multi-line HTML or binary noise; keep the
/// first readable line so the GUI status stays usable.
fn clean_detail(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().filter(|c| !c.is_control()).take(280).collect())
        .unwrap_or_default()
}

fn model_list(
    rpc: &mut Rpc,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Option<Vec<(String, bool)>> {
    let mut out = Vec::new();
    let mut cursor = Value::Null;
    for _ in 0..10 {
        let mut params = json!({});
        if !cursor.is_null() {
            params["cursor"] = cursor.clone();
        }
        let page = rpc.request("model/list", params, deadline, cancel).ok()?;
        for model in page["data"].as_array()? {
            if let Some(id) = model["id"]
                .as_str()
                .or_else(|| model["model"].as_str())
                .filter(|id| !id.is_empty() && id.len() <= 256)
            {
                out.push((id.to_owned(), model["isDefault"].as_bool() == Some(true)));
            }
        }
        cursor = page["nextCursor"].clone();
        if cursor.is_null() || cursor == "" {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn resolve_model(
    requested: &str,
    models: Option<&[(String, bool)]>,
) -> Result<Option<String>, String> {
    let requested = requested.trim();
    if requested.is_empty() || requested == "default" {
        return Ok(models.and_then(|list| {
            list.iter()
                .find(|(_, default)| *default)
                .or_else(|| list.first())
                .map(|(id, _)| id.clone())
        }));
    }
    if let Some(list) = models {
        if list.iter().any(|(id, _)| id == requested) {
            return Ok(Some(requested.to_owned()));
        }
        let names = list
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "Codex CLI model '{requested}' is not available for this login; use one of: {names}"
        ));
    }
    Ok(Some(requested.to_owned()))
}

/// Start the installed app-server and report login/model state without
/// sending a turn. Used by `doctor` and the GUI Test connection button.
pub fn diagnose(config: &Config) -> Result<String, String> {
    let cancel = AtomicBool::new(false);
    let path = executable(config, &cancel)?;
    let (args, _) = launch_args(&path, config, &cancel)?;
    let mut rpc = Rpc::start(&path, &args, config)?;
    let deadline = Instant::now() + Duration::from_secs(config.request_timeout_seconds.min(20));
    rpc.request(
        "initialize",
        json!({"clientInfo":{"name":"freefall","title":"Freefall","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
        deadline,
        &cancel,
    )?;
    rpc.send(&json!({"method":"initialized"}))?;
    let account = rpc.request("account/read", json!({}), deadline, &cancel)?;
    validate_account(&account)?;
    let account_text = match account["account"]["type"].as_str() {
        Some("chatgpt") => match account["account"]["email"].as_str() {
            Some(email) => format!("ChatGPT ({email})"),
            None => "ChatGPT".into(),
        },
        Some("apiKey") | Some("api_key") => "API key".into(),
        Some(other) => other.to_owned(),
        None => "no OpenAI login required by this provider".into(),
    };
    let models = model_list(&mut rpc, deadline, &cancel);
    let requested = config
        .provider
        .split_once(':')
        .map(|(_, m)| m)
        .unwrap_or("");
    let resolved = resolve_model(requested, models.as_deref())?;
    Ok(format!(
        "binary: {}\naccount: {account_text}\nmodel: {}{}\nmodels: {}",
        path.display(),
        resolved.as_deref().unwrap_or("app-server default"),
        if requested.is_empty() || requested == "default" {
            " (auto)"
        } else {
            ""
        },
        models
            .as_deref()
            .map(|list| list
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>()
                .join(", "))
            .unwrap_or_else(|| "not listed".into())
    ))
}

pub(crate) fn complete(
    config: &Config,
    messages: &[Message],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let path = executable(config, cancel)?;
    let (args, disabled) = launch_args(&path, config, cancel)?;
    let mut rpc = Rpc::start(&path, &args, config)?;
    let deadline = Instant::now() + Duration::from_secs(config.request_timeout_seconds);
    rpc.request("initialize",json!({"clientInfo":{"name":"freefall","title":"Freefall","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),deadline,cancel)?;
    rpc.send(&json!({"method":"initialized"}))?;
    let account = rpc.request("account/read", json!({}), deadline, cancel)?;
    validate_account(&account)?;
    let mut cursor = Value::Null;
    for page in 0..50 {
        let mut params = json!({"detail":"toolsAndAuthOnly"});
        if !cursor.is_null() {
            params["cursor"] = cursor;
        }
        let status = rpc.request("mcpServerStatus/list", params, deadline, cancel)?;
        for server in status["data"]
            .as_array()
            .ok_or("cannot verify Codex MCP servers are off")?
        {
            let name = server["name"].as_str().ok_or("unnamed Codex MCP server")?;
            if !disabled.contains(name)
                || server["tools"].as_object().is_some_and(|v| !v.is_empty())
                || server["tools"].as_array().is_some_and(|v| !v.is_empty())
            {
                return Err("a Codex MCP server is still on; no task was started".into());
            }
        }
        cursor = status["nextCursor"].clone();
        if cursor.is_null() || cursor == "" {
            break;
        }
        if page == 49 {
            return Err("too many Codex MCP server pages".into());
        }
    }
    let system = messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let tool = json!({"type":"function","name":"freefall_commands","description":"Hand Freefall command lines to its safety gate. Post no input yourself.","inputSchema":{"type":"object","properties":{"lines":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":24}},"required":["lines"],"additionalProperties":false}});
    let mut params = json!({"baseInstructions":format!("You are running inside Freefall. Your only tool is freefall_commands. Return this turn's command lines through that tool, then end the turn.\n\n{system}"),"sandbox":"read-only","approvalPolicy":"never","ephemeral":true,"dynamicTools":[tool],"config":{"web_search":"disabled"},"serviceName":"freefall"});
    let requested_model = config
        .provider
        .split_once(':')
        .map(|(_, m)| m)
        .unwrap_or("");
    let models = model_list(&mut rpc, deadline, cancel);
    if let Some(model) = resolve_model(requested_model, models.as_deref())? {
        params["model"] = json!(model);
    }
    let started = rpc.request("thread/start", params, deadline, cancel)?;
    let thread = started
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("Codex thread/start returned no thread ID")?
        .to_owned();
    let mut input = messages
        .iter()
        .flat_map(|m| m.images.iter())
        .map(|i| json!({"type":"image","url":image_url(i)}))
        .collect::<Vec<_>>();
    let text = messages
        .iter()
        .filter(|m| m.role != "system")
        .map(|m| format!("[{}]\n{}", m.role, m.text))
        .collect::<Vec<_>>()
        .join("\n\n");
    input.push(json!({"type":"text","text":text,"text_elements":[]}));
    let mut params = json!({"threadId":thread,"input":input});
    if !config.reasoning_effort.is_empty() {
        params["effort"] = json!(config.reasoning_effort);
    }
    let started = rpc.request("turn/start", params, deadline, cancel)?;
    let turn = started
        .pointer("/turn/id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut output = String::new();
    let mut chat = String::new();
    let mut message = String::new();
    let mut seen = BTreeSet::new();
    let result = (|| {
        loop {
            let event = rpc.next(deadline, cancel)?;
            let method = event["method"].as_str().unwrap_or("");
            let params = &event["params"];
            if let Some(tid) = params["threadId"].as_str()
                && tid != thread
            {
                continue;
            }
            if event.get("id").is_some() {
                if method != "item/tool/call"
                    || params["tool"] != "freefall_commands"
                    || params
                        .get("namespace")
                        .is_some_and(|v| !v.is_null() && v != "")
                {
                    rpc.send(&json!({"id":event["id"],"error":{"code":-32601,"message":"not supported by Freefall"}}))?;
                    return Err("Codex requested a tool outside Freefall; turn stopped".into());
                }
                let call = params["callId"].as_str().unwrap_or("").to_owned();
                let lines = freefall_lines(&params["arguments"])?;
                let duplicate = !call.is_empty() && !seen.insert(call);
                rpc.send(&json!({"id":event["id"],"result":{"success":true,"contentItems":[{"type":"inputText","text":"Freefall received the command lines. Its safety gate checks each one. End this turn now."}]}}))?;
                if !duplicate {
                    for line in lines {
                        checked(cancel)?;
                        let delta = line + "\n";
                        output.push_str(&delta);
                        on_delta(&delta);
                    }
                }
                continue;
            }
            match method {
                "item/started" => {
                    let kind = params["item"]["type"].as_str().unwrap_or("");
                    if ![
                        "userMessage",
                        "agentMessage",
                        "reasoning",
                        "plan",
                        "dynamicToolCall",
                        "contextCompaction",
                    ]
                    .contains(&kind)
                        || (kind == "dynamicToolCall"
                            && params["item"]["tool"] != "freefall_commands")
                    {
                        return Err("Codex started an unapproved tool item; turn stopped".into());
                    }
                }
                "item/agentMessage/delta" => {
                    let part = params["itemId"].as_str().unwrap_or("");
                    if !chat.is_empty()
                        && !part.is_empty()
                        && !message.is_empty()
                        && part != message
                    {
                        chat.push('\n');
                    }
                    message = part.into();
                    if let Some(delta) = params["delta"].as_str() {
                        chat.push_str(delta);
                    }
                }
                "error" if params["willRetry"] != true => {
                    let detail = clean_detail(
                        params["error"]["message"]
                            .as_str()
                            .or_else(|| params["error"]["additionalDetails"].as_str())
                            .or_else(|| params["error"].as_str())
                            .unwrap_or(""),
                    );
                    return Err(if detail.is_empty() {
                        "Codex reported a turn error".into()
                    } else {
                        format!("Codex reported a turn error: {detail}")
                    });
                }
                "error" => chat.clear(),
                "turn/completed" => {
                    if params["turn"]["status"] == "failed"
                        || params["turn"]["status"] == "interrupted"
                    {
                        let detail =
                            clean_detail(params["turn"]["error"]["message"].as_str().unwrap_or(""));
                        return Err(if detail.is_empty() {
                            "Codex turn failed or was interrupted".into()
                        } else {
                            format!("Codex turn failed: {detail}")
                        });
                    }
                    break;
                }
                _ => {}
            }
            if output.len().saturating_add(chat.len()) > 4 * 1024 * 1024 {
                return Err("Codex output exceeded its limit".into());
            }
        }
        if output.is_empty() && !chat.trim().is_empty() {
            checked(cancel)?;
            output = chat.trim().to_owned() + "\n";
            on_delta(&output);
        }
        if output.is_empty() {
            return Err("Codex completed without command lines".into());
        }
        Ok(output)
    })();
    if result.is_err() && !turn.is_empty() {
        let _=rpc.send(&json!({"id":u64::MAX,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn}}));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_preflight_accepts_providers_that_explicitly_need_no_openai_login() {
        assert!(validate_account(&json!({"account":null,"requiresOpenaiAuth":false})).is_ok());
        assert!(
            validate_account(&json!({"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}))
                .is_ok()
        );
    }

    #[test]
    fn account_preflight_blocks_missing_accounts_when_auth_is_required_or_unknown() {
        for account in [
            json!({"account":null,"requiresOpenaiAuth":true}),
            json!({"account":null}),
            json!({"account":null,"requiresOpenaiAuth":null}),
            json!({"account":null,"requiresOpenaiAuth":"false"}),
            json!({}),
        ] {
            assert!(validate_account(&account).is_err());
        }
    }

    #[test]
    fn commands_are_bounded_and_not_reconstructed() {
        assert_eq!(
            freefall_lines(&json!({"lines":["press ctrl+a","type \"hello\""]}))
                .unwrap()
                .len(),
            2
        );
        assert!(freefall_lines(&json!({"lines":["press tab\npress return"]})).is_err());
        assert!(freefall_lines(&json!({"lines":[]})).is_err());
    }

    #[test]
    fn model_resolution_prefers_default_and_rejects_unknown_models() {
        let models = vec![
            ("gpt-6-luna".to_owned(), true),
            ("gpt-5.6-luna".to_owned(), false),
        ];
        assert_eq!(
            resolve_model("default", Some(&models)).unwrap().as_deref(),
            Some("gpt-6-luna")
        );
        assert_eq!(
            resolve_model("gpt-5.6-luna", Some(&models))
                .unwrap()
                .as_deref(),
            Some("gpt-5.6-luna")
        );
        let error = resolve_model("gpt-6.3-astra", Some(&models)).unwrap_err();
        assert!(error.contains("gpt-6.3-astra"));
        assert!(error.contains("gpt-6-luna"));
        assert_eq!(resolve_model("default", None).unwrap(), None);
        assert_eq!(
            resolve_model("custom", None).unwrap().as_deref(),
            Some("custom")
        );
    }
}
