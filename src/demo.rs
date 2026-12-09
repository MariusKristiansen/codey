//! `codey demo <scene.json>`: plays a scripted session in a new codey tab.
//! The tab runs the real Claude Code, pointed at a fake model served here,
//! so everything on screen is genuine while every reply comes from the scene.

use serde_json::{Value, json};
use crate::narrate::{self, Line, Voice};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const API_KEY: &str = "sk-ant-codey-demo";
const USAGE: &str = "usage: codey demo <scene.json> [--verbose]";

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(String),
    Tool { name: String, input: Value },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub think: f64,
    pub speed: f64,
    pub blocks: Vec<Block>,
}

#[derive(Default)]
struct Model {
    turns: VecDeque<Turn>,
    title: String,
    suggestion: String,
    verbose: bool,
}

pub fn parse_turn(v: &Value) -> Result<Turn, String> {
    let blocks = v["blocks"]
        .as_array()
        .ok_or("a turn needs \"blocks\"")?
        .iter()
        .map(|b| {
            if let Some(t) = b["text"].as_str() {
                Ok(Block::Text(t.to_string()))
            } else if let Some(name) = b["tool"].as_str() {
                Ok(Block::Tool { name: name.to_string(), input: b["input"].clone() })
            } else {
                Err(format!("a block needs \"text\" or \"tool\": {b}"))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Turn {
        think: v["think"].as_f64().unwrap_or(1.0),
        speed: v["speed"].as_f64().unwrap_or(250.0),
        blocks,
    })
}

#[derive(Debug, PartialEq)]
pub enum Kind {
    Main,
    Suggestion,
    Side,
}

/// Claude Code also asks the model for a session title (no tools offered)
/// and for a guess at the next prompt; only the agent loop takes scene turns.
pub fn classify(req: &Value) -> Kind {
    let last_text = req["messages"]
        .as_array()
        .and_then(|m| m.last())
        .map(|m| match &m["content"] {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        })
        .unwrap_or_default();
    if last_text.trim_start().starts_with("[SUGGESTION MODE") {
        Kind::Suggestion
    } else if req["tools"].as_array().is_some_and(|t| !t.is_empty()) {
        Kind::Main
    } else {
        Kind::Side
    }
}

/// Text in the pieces it streams in: a word with the space after it.
pub fn chunks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    for (i, c) in text.char_indices() {
        let space = c.is_whitespace();
        if in_space && !space {
            out.push(&text[start..i]);
            start = i;
        }
        in_space = space;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn read_request(stream: &TcpStream) -> Option<(String, String, Value)> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut length = 0;
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((method, path, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

type Models = Arc<Mutex<HashMap<String, Model>>>;

/// The tab a request comes from: each tab's Claude has its own base URL path.
fn tab_of(path: &str) -> &str {
    path.strip_prefix("/t/").and_then(|p| p.split('/').next()).unwrap_or_default()
}

fn handle(mut stream: TcpStream, models: Models) {
    let Some((method, path, req)) = read_request(&stream) else { return };
    if method != "POST" {
        respond(&mut stream, "200 OK", "application/json", br#"{"data":[],"has_more":false}"#);
        return;
    }
    if path.contains("count_tokens") {
        respond(&mut stream, "200 OK", "application/json", br#"{"input_tokens":100}"#);
        return;
    }
    let kind = classify(&req);
    let turn = {
        let mut all = models.lock().unwrap();
        let m = all.entry(tab_of(&path).to_string()).or_default();
        let text = |t: &str| Turn { think: 0.0, speed: 10_000.0, blocks: vec![Block::Text(t.to_string())] };
        let turn = match kind {
            Kind::Main => m
                .turns
                .pop_front()
                .unwrap_or_else(|| text("(the scene has no more replies)")),
            Kind::Suggestion => text(&m.suggestion),
            Kind::Side => text(&m.title),
        };
        if m.verbose {
            eprintln!("codey demo: {kind:?} request -> {:?}", turn.blocks);
        }
        turn
    };
    let model_name = req["model"].as_str().unwrap_or("claude-opus-5-5").to_string();
    let id = format!("msg_demo{:x}", Instant::now().elapsed().as_nanos() ^ std::process::id() as u128);
    let usage = json!({ "input_tokens": 1200, "output_tokens": 1, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0 });
    let content: Vec<Value> = turn
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| match b {
            Block::Text(t) => json!({ "type": "text", "text": t }),
            Block::Tool { name, input } => json!({ "type": "tool_use", "id": format!("toolu_demo{i}{id}"), "name": name, "input": input }),
        })
        .collect();
    let stop = if content.iter().any(|c| c["type"] == "tool_use") { "tool_use" } else { "end_turn" };
    if req["stream"].as_bool() != Some(true) {
        let body = json!({ "id": id, "type": "message", "role": "assistant", "model": model_name, "content": content,
            "stop_reason": stop, "stop_sequence": null, "usage": usage });
        respond(&mut stream, "200 OK", "application/json", body.to_string().as_bytes());
        return;
    }
    std::thread::sleep(Duration::from_secs_f64(turn.think.max(0.0)));
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n";
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let mut send = |name: &str, data: Value| -> bool {
        stream.write_all(format!("event: {name}\ndata: {data}\n\n").as_bytes()).is_ok() && stream.flush().is_ok()
    };
    let mut start = json!({ "id": id, "type": "message", "role": "assistant", "model": model_name, "content": [],
        "stop_reason": null, "stop_sequence": null, "usage": usage });
    start["usage"]["output_tokens"] = 1.into();
    if !send("message_start", json!({ "type": "message_start", "message": start })) {
        return;
    }
    let mut out_tokens = 0;
    for (i, block) in content.iter().enumerate() {
        let ok = match turn.blocks[i] {
            Block::Text(ref t) => {
                send("content_block_start", json!({ "type": "content_block_start", "index": i, "content_block": { "type": "text", "text": "" } }))
                    && chunks(t).into_iter().all(|piece| {
                        out_tokens += 1;
                        std::thread::sleep(Duration::from_secs_f64(piece.chars().count() as f64 / turn.speed.max(1.0)));
                        send("content_block_delta", json!({ "type": "content_block_delta", "index": i, "delta": { "type": "text_delta", "text": piece } }))
                    })
            }
            Block::Tool { ref input, .. } => {
                let mut empty = block.clone();
                empty["input"] = json!({});
                out_tokens += 20;
                send("content_block_start", json!({ "type": "content_block_start", "index": i, "content_block": empty }))
                    && send("content_block_delta", json!({ "type": "content_block_delta", "index": i, "delta": { "type": "input_json_delta", "partial_json": input.to_string() } }))
            }
        };
        if !ok || !send("content_block_stop", json!({ "type": "content_block_stop", "index": i })) {
            return;
        }
    }
    send("message_delta", json!({ "type": "message_delta", "delta": { "stop_reason": stop, "stop_sequence": null }, "usage": { "output_tokens": out_tokens } }));
    send("message_stop", json!({ "type": "message_stop" }));
}

pub fn state_dir() -> PathBuf {
    std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(crate::state::home_dir()).join(".local/state"))
        .join("codey/demo")
}

/// A Claude config folder of its own, so demo sessions never touch
/// ~/.claude, with first-run dialogs already answered.
fn seed_config(dir: &Path, cwd: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(".claude.json");
    let mut cfg: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    let version = std::process::Command::new("claude")
        .arg("--version")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or_default().to_string())
        .unwrap_or_default();
    cfg["hasCompletedOnboarding"] = true.into();
    cfg["lastOnboardingVersion"] = version.into();
    cfg["theme"] = "dark".into();
    let key_tail = &API_KEY[API_KEY.len().saturating_sub(20)..];
    cfg["customApiKeyResponses"] = json!({ "approved": [key_tail], "rejected": [] });
    if !cfg["projects"].is_object() {
        cfg["projects"] = json!({});
    }
    cfg["projects"][cwd]["hasTrustDialogAccepted"] = true.into();
    std::fs::write(&path, cfg.to_string()).map_err(|e| e.to_string())
}

fn expand(path: &str, base: &Path) -> String {
    let p = match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(crate::state::home_dir()).join(rest),
        None if path == "~" => PathBuf::from(crate::state::home_dir()),
        None => base.join(path),
    };
    std::path::absolute(&p).unwrap_or(p).to_string_lossy().into_owned()
}

fn tab_status(uid: &str) -> Option<Value> {
    let reply = crate::ipc::request_tabless(json!({ "cmd": "status" })).ok()?;
    reply["tabs"].as_array()?.iter().find(|t| t["uid"] == uid).cloned()
}

fn wait_for(uid: &str, what: &str, timeout: Duration, done: impl Fn(&Value) -> bool) -> Result<(), String> {
    let start = Instant::now();
    loop {
        match tab_status(uid) {
            Some(t) if done(&t) => return Ok(()),
            Some(_) => {}
            None => return Err(format!("the demo tab {uid} is gone")),
        }
        if start.elapsed() > timeout {
            return Err(format!("timed out waiting for {what}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A steady typist with a little unevenness, the same on every run.
fn typing_delays(text: &str, ms: f64) -> Vec<Duration> {
    let mut seed: u32 = 0x9e37_79b9;
    text.chars()
        .map(|c| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let jitter = 0.6 + (seed % 1000) as f64 / 1000.0 * 0.8;
            let pause = if c == ' ' { 1.4 } else { 1.0 };
            Duration::from_secs_f64(ms * jitter * pause / 1000.0)
        })
        .collect()
}

fn type_text(uid: &str, text: &str, ms: f64) -> Result<(), String> {
    for (c, delay) in text.chars().zip(typing_delays(text, ms)) {
        crate::ipc::request_tab(uid, json!({ "cmd": "debug-type", "text": c.to_string() }))?;
        std::thread::sleep(delay);
    }
    Ok(())
}

/// The narrator's lines, and when each was said in the recording.
struct Narration {
    lines: HashMap<String, Line>,
    recording: Option<Instant>,
    said: Vec<(f64, PathBuf)>,
    current: Arc<AtomicU64>,
    free: Instant,
}

impl Narration {
    /// Show the line's captions in time with it, from a thread. A line said
    /// while another still plays starts when that one ends; the returned
    /// length counts the wait.
    fn say(&mut self, uid: &str, text: &str) -> Result<f64, String> {
        let line = self.lines.get(text).ok_or("a line that wasn't voiced")?;
        let delay = self.free.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            eprintln!("codey demo: \"{}…\" waits {:.1}s for the line before it", text.chars().take(40).collect::<String>(), delay.as_secs_f64());
        }
        if let Some(start) = self.recording {
            self.said.push(((start.elapsed() + delay).as_secs_f64(), line.mp3.clone()));
        }
        let length = line.length;
        self.free = Instant::now() + delay + Duration::from_secs_f64(length + 0.25);
        let (current, phrases, uid) = (self.current.clone(), line.phrases.clone(), uid.to_string());
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let (me, begin) = (current.fetch_add(1, Ordering::SeqCst) + 1, Instant::now());
            let caption = |text: &str| current.load(Ordering::SeqCst) == me && crate::ipc::request_tab(&uid, json!({ "cmd": "caption", "text": text })).is_ok();
            let until = |t: f64| std::thread::sleep(Duration::from_secs_f64((t - begin.elapsed().as_secs_f64()).max(0.0)));
            for (i, (start, end, text)) in phrases.iter().enumerate() {
                until(*start);
                if !caption(text) {
                    return;
                }
                let next = phrases.get(i + 1).map_or(length, |p| p.0);
                if next - end > 0.6 {
                    until(end + 0.3);
                    caption("");
                }
            }
            until(length);
            caption("");
        });
        Ok(length + delay.as_secs_f64())
    }
}

struct DemoTab {
    name: String,
    uid: String,
    cwd: String,
}

fn run_step(step: &Value, tabs: &[DemoTab], models: &Models, narration: &mut Narration) -> Result<(), String> {
    let tab = match step["tab"].as_str() {
        Some(name) => tabs.iter().find(|t| t.name == name).ok_or_else(|| format!("no demo tab {name}"))?,
        None => tabs.last().ok_or("no demo tab")?,
    };
    let (uid, cwd) = (tab.uid.as_str(), tab.cwd.as_str());
    if let Some(panel) = step["unless_open"].as_str()
        && crate::ipc::request_tab(uid, json!({ "cmd": "panel-visible", "panel": panel }))?["visible"] == true
    {
        return Ok(());
    }
    if let Some(panel) = step["if_open"].as_str()
        && crate::ipc::request_tab(uid, json!({ "cmd": "panel-visible", "panel": panel }))?["visible"] != true
    {
        return Ok(());
    }
    if let (Some(panel), Some(selector)) = (step["unless"]["panel"].as_str(), step["unless"]["selector"].as_str()) {
        let expr = format!("String(!!document.querySelector({}))", serde_json::to_string(selector).unwrap_or_default());
        let reply = crate::ipc::request_tab(uid, json!({ "cmd": "debug-js", "expr": expr, "panel": panel }))?;
        if reply["result"].as_str().is_some_and(|r| r.contains("true")) {
            return Ok(());
        }
    }
    let ipc = |req: Value| -> Result<Value, String> {
        let reply = crate::ipc::request_tab(uid, req)?;
        if reply["ok"] == false {
            return Err(reply["error"].as_str().unwrap_or("failed").to_string());
        }
        Ok(reply)
    };
    if let Some(prompt) = step["prompt"].as_str() {
        let turns = step["turns"]
            .as_array()
            .map(|t| t.iter().map(parse_turn).collect::<Result<Vec<_>, _>>())
            .transpose()?
            .unwrap_or_default();
        {
            let mut all = models.lock().unwrap();
            let m = all.entry(tab.name.clone()).or_default();
            m.turns.extend(turns);
            m.suggestion = step["suggest"].as_str().unwrap_or_default().to_string();
        }
        type_text(uid, prompt, step["typing"].as_f64().unwrap_or(45.0))?;
        std::thread::sleep(Duration::from_millis(350));
        ipc(json!({ "cmd": "debug-type", "text": "\r" }))?;
        wait_for(uid, "the prompt to be submitted", Duration::from_secs(15), |t| t["status"] == "busy")?;
        if step["wait"].as_bool() == Some(false) {
            return Ok(());
        }
        return wait_for(uid, "the turn to end", Duration::from_secs(600), |t| t["status"] != "busy");
    }
    if let Some(turns) = step["queue"].as_array() {
        let turns = turns.iter().map(parse_turn).collect::<Result<Vec<_>, _>>()?;
        models.lock().unwrap().entry(tab.name.clone()).or_default().turns.extend(turns);
        return Ok(());
    }
    if step["until"] == "busy" {
        return wait_for(uid, "Claude to start", Duration::from_secs(60), |t| t["status"] == "busy");
    }
    if step["until"] == "idle" {
        return wait_for(uid, "the turn to end", Duration::from_secs(600), |t| t["status"] != "busy");
    }
    if let Some(s) = step["wait"].as_f64() {
        std::thread::sleep(Duration::from_secs_f64(s));
        return Ok(());
    }
    if let Some(text) = step["type"].as_str() {
        return type_text(uid, text, step["typing"].as_f64().unwrap_or(45.0));
    }
    if let Some(keys) = step["keys"].as_str() {
        ipc(json!({ "cmd": "debug-type", "text": keys }))?;
        return Ok(());
    }
    for op in ["move", "click", "drag"] {
        if step[op].is_object() {
            let mut req = json!({ "cmd": "cursor", "op": op, "target": step[op] });
            if let Some(ms) = step["ms"].as_u64() {
                req["ms"] = ms.into();
            }
            ipc(req)?;
            return Ok(());
        }
    }
    if let Some(text) = step["say"].as_str() {
        let length = narration.say(uid, text)?;
        if step["wait"].as_bool() != Some(false) {
            std::thread::sleep(Duration::from_secs_f64(length + step["pause"].as_f64().unwrap_or(0.4)));
        }
        return Ok(());
    }
    if let Some(rec) = step["record"].as_str() {
        if rec == "stop" {
            stop_recording(uid, narration)?;
        } else {
            let path = expand(rec, Path::new("."));
            ipc(json!({ "cmd": "record", "path": path, "fps": step["fps"].as_u64().unwrap_or(30) }))?;
            narration.recording = Some(Instant::now());
            narration.said.clear();
            RECORDING.with(|r| *r.borrow_mut() = Some(path));
        }
        return Ok(());
    }
    if step["cursor"] == "hide" {
        ipc(json!({ "cmd": "cursor", "op": "hide" }))?;
        return Ok(());
    }
    if let Some(text) = step["input"].as_str() {
        let selector = step["selector"].as_str().ok_or("an input step needs a selector")?;
        let mut so_far = String::new();
        for (c, delay) in text.chars().zip(typing_delays(text, step["typing"].as_f64().unwrap_or(90.0))) {
            so_far.push(c);
            let expr = format!(
                "(() => {{ const e = document.querySelector({}); e.focus(); e.value = {}; e.dispatchEvent(new Event('input', {{ bubbles: true }})); return 1; }})()",
                Value::String(selector.into()),
                Value::String(so_far.clone())
            );
            let mut req = json!({ "cmd": "debug-js", "expr": expr });
            if let Some(p) = step["panel"].as_str() {
                req["panel"] = p.into();
            }
            ipc(req)?;
            std::thread::sleep(delay);
        }
        return Ok(());
    }
    if let Some(name) = step["action"].as_str() {
        ipc(json!({ "cmd": "debug-action", "name": name }))?;
        return Ok(());
    }
    if let Some(expr) = step["js"].as_str() {
        let mut req = json!({ "cmd": "debug-js", "expr": expr });
        if let Some(p) = step["panel"].as_str() {
            req["panel"] = p.into();
        }
        ipc(req)?;
        return Ok(());
    }
    if let Some(cmd) = step["run"].as_str() {
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", cmd])
            .current_dir(cwd)
            .env("CODEY_TAB", uid)
            .env("CODEY_SOCKET", crate::ipc::client_socket());
        if step["background"].as_bool() == Some(true) {
            command.stdout(std::process::Stdio::null()).spawn().map_err(|e| e.to_string())?;
        } else {
            let status = command.status().map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("`{cmd}` failed: {status}"));
            }
        }
        return Ok(());
    }
    Err(format!("unknown step: {step}"))
}

thread_local! {
    static RECORDING: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Stop the recording and mix in what the narrator said.
fn stop_recording(uid: &str, narration: &mut Narration) -> Result<String, String> {
    let reply = crate::ipc::request_tab(uid, json!({ "cmd": "record-stop" }))?;
    if reply["ok"] == false {
        return Err(reply["error"].as_str().unwrap_or("recording failed").to_string());
    }
    narration.recording = None;
    if let Some(path) = RECORDING.with(|r| r.borrow_mut().take()) {
        narrate::mix(&path, &narration.said)?;
    }
    Ok(reply["result"].as_str().unwrap_or_default().to_string())
}

/// Every line the scene's narrator says, voiced (or taken from the cache).
fn voice_lines(scene: &Value, verbose: bool) -> Result<HashMap<String, Line>, String> {
    let voice = Voice {
        name: scene["voice"].as_str().unwrap_or("Puck").to_string(),
        style: scene["style"].as_str().unwrap_or_default().to_string(),
    };
    let mut lines = HashMap::new();
    for step in scene["steps"].as_array().into_iter().flatten() {
        if let Some(text) = step["say"].as_str()
            && !lines.contains_key(text)
        {
            if verbose && !narrate::cached(text, &voice) {
                eprintln!("codey demo: voicing {text:?}");
            }
            lines.insert(text.to_string(), narrate::line(text, &voice)?);
        }
    }
    Ok(lines)
}

pub fn cli(args: &[String]) -> Result<String, String> {
    let verbose = args.iter().any(|a| a == "--verbose");
    let file = args.iter().find(|a| !a.starts_with("--")).ok_or(USAGE)?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let scene: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
    let base = Path::new(file).parent().map(Path::to_path_buf).unwrap_or_default();
    let config = state_dir().join("claude");
    let mut narration = Narration { lines: voice_lines(&scene, verbose)?, recording: None, said: Vec::new(), current: Arc::default(), free: Instant::now() };

    let models: Models = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let served = models.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let m = served.clone();
            std::thread::spawn(move || handle(stream, m));
        }
    });

    let mut allowed = vec!["mcp__codey", "Read", "Grep", "Glob", "Bash", "Edit", "Write"];
    allowed.extend(scene["allow"].as_array().into_iter().flatten().filter_map(Value::as_str));
    let mut claude_args = match scene["mode"].as_str() {
        Some(mode) => vec!["--permission-mode".to_string(), mode.to_string()],
        None => vec!["--enable-auto-mode".to_string()],
    };
    claude_args.extend(["--allowedTools".to_string(), allowed.join(",")]);
    claude_args.extend(scene["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_string)));

    let mut specs: Vec<&Value> = scene["tabs"].as_array().into_iter().flatten().collect();
    specs.push(&scene);
    let mut tabs = Vec::new();
    for spec in specs {
        let name = spec["name"].as_str().unwrap_or("demo").to_string();
        let cwd = expand(spec["cwd"].as_str().unwrap_or("."), &base);
        seed_config(&config, &cwd)?;
        models.lock().unwrap().insert(
            name.clone(),
            Model { title: spec["title"].as_str().unwrap_or(&name).to_string(), verbose, ..Default::default() },
        );
        let env = [
            format!("CLAUDE_CONFIG_DIR={}", config.display()),
            format!("ANTHROPIC_BASE_URL=http://127.0.0.1:{port}/t/{name}"),
            format!("ANTHROPIC_API_KEY={API_KEY}"),
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".to_string(),
        ];
        let reply = crate::ipc::request_tabless(json!({ "cmd": "demo-open", "cwd": cwd, "args": claude_args, "env": env, "name": name }))?;
        let uid = reply["uid"].as_str().ok_or("codey did not open a demo tab")?.to_string();
        tabs.push(DemoTab { name, uid, cwd });
    }
    for tab in &tabs {
        wait_for(&tab.uid, "Claude Code to start", Duration::from_secs(60), |t| t["hooks"] == true)?;
    }
    let uid = tabs.last().map(|t| t.uid.clone()).unwrap_or_default();
    let zoomed = match scene["zoom"].as_f64() {
        Some(scale) => crate::ipc::request_tab(&uid, json!({ "cmd": "zoom", "scale": scale }))?["scale"].as_f64(),
        None => None,
    };
    if let Some(pages) = scene["panel_zoom"].as_f64() {
        crate::ipc::request_tab(&uid, json!({ "cmd": "zoom", "pages": pages }))?;
    }
    if let Some(monitor) = scene["monitor"].as_str() {
        let reply = crate::ipc::request_tab(&uid, json!({ "cmd": "window-monitor", "monitor": monitor }))?;
        if reply["ok"] == false {
            return Err(reply["error"].as_str().unwrap_or("no such monitor").to_string());
        }
        let want = (reply["width"].as_i64(), reply["height"].as_i64());
        let mut got = (None, None);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            let size = crate::ipc::request_tab(&uid, json!({ "cmd": "window-size" }))?;
            got = (size["width"].as_i64(), size["height"].as_i64());
            if got == want {
                break;
            }
        }
        if got != want {
            crate::ipc::request_tab(&uid, json!({ "cmd": "window-monitor", "monitor": "" }))?;
            return Err(format!("the window is on another monitor; move it to the {monitor} monitor first (Wayland doesn't let codey move it)"));
        }
    }
    if let Some(size) = scene["size"].as_array() {
        let (w, h) = (size.first().cloned().unwrap_or_default(), size.get(1).cloned().unwrap_or_default());
        for _ in 0..10 {
            crate::ipc::request_tab(&uid, json!({ "cmd": "window-size", "width": w, "height": h }))?;
            std::thread::sleep(Duration::from_millis(400));
            let now = crate::ipc::request_tab(&uid, json!({ "cmd": "window-size" }))?;
            if now["width"] == w && now["height"] == h {
                break;
            }
        }
    }
    if scene["alone"].as_bool() == Some(true) {
        let keep: Vec<&str> = tabs.iter().map(|t| t.uid.as_str()).collect();
        crate::ipc::request_tab(&uid, json!({ "cmd": "close", "fresh": true, "keep": keep }))?;
    }
    std::thread::sleep(Duration::from_secs_f64(scene["settle"].as_f64().unwrap_or(1.0)));

    if let Some(path) = scene["record"].as_str().map(|r| expand(r, &base)) {
        let reply = crate::ipc::request_tab(&uid, json!({ "cmd": "record", "path": path, "fps": scene["fps"].as_u64().unwrap_or(30) }))?;
        if reply["ok"] == false {
            return Err(reply["error"].as_str().unwrap_or("recording failed").to_string());
        }
        narration.recording = Some(Instant::now());
        RECORDING.with(|r| *r.borrow_mut() = Some(path));
    }
    let played = scene["steps"].as_array().into_iter().flatten().enumerate().try_for_each(|(i, step)| {
        if verbose {
            eprintln!("codey demo: step {}: {step}", i + 1);
        }
        run_step(step, &tabs, &models, &mut narration).map_err(|e| format!("step {}: {e}", i + 1))
    });
    if RECORDING.with(|r| r.borrow().is_some()) {
        let saved = stop_recording(&uid, &mut narration)?;
        if verbose {
            eprintln!("codey demo: {saved}");
        }
    }
    if scene["monitor"].is_string() {
        crate::ipc::request_tab(&uid, json!({ "cmd": "window-monitor", "monitor": "" }))?;
    }
    if let Some(scale) = zoomed {
        crate::ipc::request_tab(&uid, json!({ "cmd": "zoom", "scale": scale }))?;
    }
    played?;
    Ok(format!("scene played in tab {uid}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_keep_spaces_with_words() {
        assert_eq!(chunks("a bc  d\n\ne"), vec!["a ", "bc  ", "d\n\n", "e"]);
        assert_eq!(chunks(""), Vec::<&str>::new());
    }

    #[test]
    fn classifies_requests() {
        let tools = json!([{ "name": "Read" }]);
        let main = json!({ "tools": tools, "messages": [{ "role": "user", "content": [{ "type": "text", "text": "hi" }] }] });
        let suggest = json!({ "tools": tools, "messages": [{ "role": "user", "content": "[SUGGESTION MODE: x]" }] });
        let title = json!({ "messages": [{ "role": "user", "content": "<session>hi</session>" }] });
        assert_eq!(classify(&main), Kind::Main);
        assert_eq!(classify(&suggest), Kind::Suggestion);
        assert_eq!(classify(&title), Kind::Side);
    }

    #[test]
    fn parses_turns() {
        let t = parse_turn(&json!({ "think": 2, "blocks": [{ "text": "hi" }, { "tool": "Read", "input": { "file_path": "/a" } }] })).unwrap();
        assert_eq!(t.think, 2.0);
        assert_eq!(t.blocks[1], Block::Tool { name: "Read".into(), input: json!({ "file_path": "/a" }) });
        assert!(parse_turn(&json!({ "blocks": [{ "nope": 1 }] })).is_err());
    }

    #[test]
    fn typing_is_repeatable() {
        let a = typing_delays("hello world", 40.0);
        assert_eq!(a, typing_delays("hello world", 40.0));
        assert!(a.iter().all(|d| d.as_millis() >= 20 && d.as_millis() <= 90));
    }
}
