use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Finding {
    pub ok: bool,
    pub area: String,
    pub detail: String,
}

impl Finding {
    pub fn ok(area: &str, detail: impl Into<String>) -> Finding {
        Finding {
            ok: true,
            area: area.into(),
            detail: detail.into(),
        }
    }

    pub fn problem(area: &str, detail: impl Into<String>) -> Finding {
        Finding {
            ok: false,
            area: area.into(),
            detail: detail.into(),
        }
    }
}

const KNOWN_STATUSES: [&str; 4] = ["busy", "idle", "shell", "waiting"];

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

pub fn claude_version() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let out = std::process::Command::new(shell)
        .args(["-ic", "claude --version"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|l| l.contains("Claude Code"))
        .map(|l| l.trim().to_string())
}

fn check_sessions_dir() -> Vec<Finding> {
    let area = "sessions files (~/.claude/sessions/<pid>.json)";
    let dir = home().join(".claude/sessions");
    let Ok(entries) = fs::read_dir(&dir) else {
        return vec![Finding::problem(
            area,
            "folder is missing: tab titles, the duplicate-session guard and the menu's status for sessions outside codey won't work",
        )];
    };
    let mut findings = Vec::new();
    let mut checked = 0;
    for path in entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
    {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            findings.push(Finding::problem(
                area,
                format!("{} is not valid JSON", path.display()),
            ));
            continue;
        };
        checked += 1;
        let missing: Vec<&str> = ["pid", "sessionId", "cwd", "procStart", "kind"]
            .into_iter()
            .filter(|k| v.get(*k).is_none())
            .collect();
        if !missing.is_empty() {
            findings.push(Finding::problem(
                area,
                format!("{} lacks {}", path.display(), missing.join(", ")),
            ));
            continue;
        }
        if let Some(status) = v["status"].as_str()
            && !KNOWN_STATUSES.contains(&status)
        {
            findings.push(Finding::problem(
                area,
                format!("unknown status \"{status}\" in {}", path.display()),
            ));
        }
        if let Some(pid) = v["pid"].as_i64() {
            let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim() == "claude" {
                let start = fs::read_to_string(format!("/proc/{pid}/stat"))
                    .ok()
                    .and_then(|s| {
                        s.rfind(')')
                            .map(|i| s[i + 2..].split_whitespace().nth(19).map(str::to_string))
                    })
                    .flatten();
                if start.as_deref() != v["procStart"].as_str() {
                    findings.push(Finding::problem(
                        area,
                        format!(
                            "procStart in {} doesn't match the process start time",
                            path.display()
                        ),
                    ));
                }
            }
        }
    }
    let claude_running = fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "claude")
                && fs::read_to_string(e.path().join("stat"))
                    .ok()
                    .and_then(|s| s.rfind(')').and_then(|i| s[i + 2..].chars().next()))
                    .is_some_and(|state| state != 'Z')
        });
    if checked == 0 && claude_running {
        findings.push(Finding::problem(
            area,
            "claude is running but there are no sessions files: tab titles, the duplicate-session guard and outside-codey status won't work",
        ));
    }
    if findings.is_empty() {
        findings.push(Finding::ok(
            area,
            format!("{checked} files have the expected fields"),
        ));
    }
    findings
}

fn check_transcripts() -> Vec<Finding> {
    let area = "session transcripts (~/.claude/projects/*/<id>.jsonl)";
    let root = home().join(".claude/projects");
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| fs::read_dir(d.path()).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    if files.is_empty() {
        return vec![Finding::problem(
            area,
            "no transcripts found: reopening sessions by id from the menu can't find their folder",
        )];
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut findings = Vec::new();
    let (mut with_cwd, mut with_title) = (0, 0);
    let recent: Vec<PathBuf> = files.into_iter().take(5).map(|f| f.1).collect();
    let mut with_text = 0;
    for path in &recent {
        let text = crate::claude::head_of(path, 256 * 1024);
        let mut parsed = 0;
        let mut cwd = false;
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            parsed += 1;
            cwd |= v.get("cwd").and_then(|c| c.as_str()).is_some();
            with_text += !crate::search::texts_of(&v).is_empty() as usize;
        }
        if parsed == 0 {
            findings.push(Finding::problem(
                area,
                format!("{} has no JSON lines", path.display()),
            ));
        }
        with_cwd += cwd as usize;
        let tail = crate::claude::tail_of(path, 512 * 1024);
        with_title += tail.contains("\"type\":\"custom-title\"") as usize
            | tail.contains("\"type\":\"ai-title\"") as usize;
    }
    if with_text == 0 {
        findings.push(Finding::problem(
            area,
            "no user/assistant text found in recent transcripts (message.content layout changed?): deep search finds nothing",
        ));
    }
    if with_cwd == 0 {
        findings.push(Finding::problem(area, "no \"cwd\" field in recent transcripts: sessions reopened from the menu would start in your home folder"));
    }
    if with_title == 0 {
        findings.push(Finding::problem(area, "no custom-title or ai-title records in recent transcripts: the menu's recent sessions show as untitled"));
    }
    if findings.is_empty() {
        findings.push(Finding::ok(
            area,
            format!(
                "{} recent transcripts parse and have cwd; {with_title} have titles",
                recent.len()
            ),
        ));
    }
    findings
}

pub fn static_checks() -> Vec<Finding> {
    let first = checks_once();
    if first.iter().all(|f| f.ok) {
        return first;
    }
    std::thread::sleep(std::time::Duration::from_secs(5));
    checks_once()
}

fn checks_once() -> Vec<Finding> {
    let mut findings = Vec::new();
    match claude_version() {
        Some(v) => findings.push(Finding::ok("claude CLI", v)),
        None => findings.push(Finding::problem(
            "claude CLI",
            "`claude --version` failed in an interactive shell: new tabs can't start",
        )),
    }
    findings.extend(check_sessions_dir());
    findings.extend(check_transcripts());
    findings
}

pub fn report(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        out.push_str(&format!(
            "{} {}: {}\n",
            if f.ok { "ok " } else { "!! " },
            f.area,
            f.detail
        ));
    }
    out
}
