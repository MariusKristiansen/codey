#!/usr/bin/env python3
"""codey plug-in for GitHub pull requests and issues, through the gh CLI.

Reads one JSON request on stdin and writes one JSON answer on stdout; see
"Plug-ins" in codey's README for the protocol.
"""

import json
import re
import subprocess
import sys
from datetime import datetime, timezone

PR_FIELDS = "number,title,state,isDraft,headRefName,baseRefName,url,updatedAt,reviewDecision,statusCheckRollup,author"
ISSUE_FIELDS = "number,title,state,url,updatedAt,author,assignees,labels"

FULL = re.compile(r"^([\w.-]+/[\w.-]+)#(\d+)$")
URL = re.compile(r"^https://github\.com/([\w.-]+/[\w.-]+)/(?:pull|issues)/(\d+)")
SHORT = re.compile(r"^(?:PR ?)?#?(\d+)$", re.IGNORECASE)
REMOTE = re.compile(r"github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$")


def gh(*args):
    out = subprocess.run(["gh", *args], capture_output=True, text=True, timeout=20)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or "gh failed")
    return json.loads(out.stdout) if out.stdout.strip() else None


def ago(stamp):
    if not stamp:
        return ""
    then = datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    s = (datetime.now(timezone.utc) - then).total_seconds()
    for unit, size in (("d", 86400), ("h", 3600), ("min", 60)):
        if s >= size:
            return f"{int(s // size)} {unit} ago"
    return "just now"


def checks(rollup):
    """(summary text, tone, busy) from statusCheckRollup."""
    passed = failed = running = 0
    for c in rollup or []:
        state = (c.get("conclusion") or c.get("state") or "").upper()
        status = (c.get("status") or "").upper()
        if c.get("__typename") == "CheckRun" and status != "COMPLETED":
            running += 1
        elif state in ("SUCCESS", "NEUTRAL", "SKIPPED"):
            passed += 1
        elif state in ("PENDING", "EXPECTED", "QUEUED", "IN_PROGRESS"):
            running += 1
        else:
            failed += 1
    if not (passed or failed or running):
        return "", "neutral", False
    parts = []
    if failed:
        parts.append(f"✗ {failed} failed")
    if running:
        parts.append(f"● {running} running")
    if passed:
        parts.append(f"✓ {passed} passed")
    tone = "bad" if failed else "warn" if running else "good"
    return ", ".join(parts), tone, bool(running)


def mark(rollup):
    text, tone, _ = checks(rollup)
    return {"bad": "✗", "warn": "●", "good": "✓"}.get(tone, "") if text else ""


def state_of(d, pr):
    s = d.get("state", "")
    if pr and d.get("isDraft") and s == "OPEN":
        return {"label": "Draft", "tone": "neutral"}
    return {"label": s.capitalize(), "tone": {"OPEN": "good", "MERGED": "accent", "CLOSED": "bad"}.get(s, "neutral")}


def github_of(repo):
    """owner/repo of a local repository from its remotes, origin first."""
    remotes = repo.get("remotes", {})
    for name in ["origin", *sorted(remotes)]:
        m = REMOTE.search(remotes.get(name, ""))
        if m:
            return m.group(1)
    return None


def repos_of(context):
    seen = []
    for r in context.get("repos", []):
        g = github_of(r)
        if g and g not in seen:
            seen.append(g)
    return seen


def target(ref, context):
    """[(repo, number)] a reference can mean."""
    ref = ref.strip()
    for pattern in (FULL, URL):
        m = pattern.match(ref)
        if m:
            return [(m.group(1), int(m.group(2)))]
    m = SHORT.match(ref)
    if m:
        return [(repo, int(m.group(1))) for repo in repos_of(context)]
    return []


def pr_card(repo, d):
    text, _tone, _ = checks(d.get("statusCheckRollup"))
    review = {"APPROVED": "Approved", "CHANGES_REQUESTED": "Changes requested", "REVIEW_REQUIRED": "Review required"}.get(d.get("reviewDecision") or "", "")
    facts = [["Branch", f"{d['headRefName']} → {d['baseRefName']}"]]
    if text:
        facts.append(["Checks", text])
    if review:
        facts.append(["Review", review])
    facts.append(["Author", (d.get("author") or {}).get("login", "")])
    facts.append(["Updated", ago(d.get("updatedAt"))])
    state = state_of(d, True)
    return {
        "kind": "Pull request",
        "id": f"{repo}#{d['number']}",
        "title": d["title"],
        "state": state,
        "facts": facts,
        "links": [{"label": "Open in GitHub", "url": d["url"]}],
        "refs": [],
        "branches": [d["headRefName"]],
        "note": f"PR {repo}#{d['number']} \"{d['title']}\": {state['label']}"
                + (f", checks {text}" if text else "") + (f", {review.lower()}" if review else "")
                + f", branch {d['headRefName']} → {d['baseRefName']}, {d['url']}",
    }


def issue_card(repo, d):
    facts = []
    if d.get("assignees"):
        facts.append(["Assignees", ", ".join(a["login"] for a in d["assignees"])])
    if d.get("labels"):
        facts.append(["Labels", ", ".join(label["name"] for label in d["labels"])])
    facts.append(["Author", (d.get("author") or {}).get("login", "")])
    facts.append(["Updated", ago(d.get("updatedAt"))])
    state = state_of(d, False)
    return {
        "kind": "Issue",
        "id": f"{repo}#{d['number']}",
        "title": d["title"],
        "state": state,
        "facts": facts,
        "links": [{"label": "Open in GitHub", "url": d["url"]}],
        "refs": [],
        "branches": [],
        "note": f"Issue {repo}#{d['number']} \"{d['title']}\": {state['label']}, {d['url']}",
    }


def lookup(ref, context):
    cards, errors = [], []
    for repo, number in target(ref, context):
        try:
            cards.append(pr_card(repo, gh("pr", "view", str(number), "--repo", repo, "--json", PR_FIELDS)))
            continue
        except Exception as e:
            errors.append(str(e))
        try:
            cards.append(issue_card(repo, gh("issue", "view", str(number), "--repo", repo, "--json", ISSUE_FIELDS)))
        except Exception as e:
            errors.append(str(e))
    if not cards and not target(ref, context):
        return {"error": "No GitHub repository for this tab to look the number up in"}
    if not cards:
        return {"error": errors[-1] if errors else "Not found"}
    return {"cards": cards}


def related(ref, context):
    if target(ref, context):
        return {"items": []}
    owners = sorted({r.split("/")[0] for r in repos_of(context)})
    if not owners:
        return {"items": []}
    args = ["search", "prs", ref, "--json", "number,title,state,isDraft,repository,url", "--limit", "8"]
    for o in owners:
        args += ["--owner", o]
    items = []
    for d in gh(*args) or []:
        repo = d["repository"]["nameWithOwner"]
        state = "Draft" if d.get("isDraft") and d["state"] == "open" else d["state"].capitalize()
        items.append({"ref": f"{repo}#{d['number']}", "label": f"#{d['number']} {d['title']}", "state": state})
    return {"items": items}


def badge(repo):
    github = github_of(repo)
    if not github or not repo.get("branch"):
        return {}
    try:
        d = gh("pr", "view", repo["branch"], "--repo", github, "--json", "number,state,isDraft,statusCheckRollup")
    except Exception:
        return {}
    if d["state"] != "OPEN":
        return {}
    _text, _tone, busy = checks(d.get("statusCheckRollup"))
    text = f"#{d['number']}" + (f" {mark(d.get('statusCheckRollup'))}" if mark(d.get("statusCheckRollup")) else "")
    return {"text": text, "ref": f"{github}#{d['number']}", "busy": busy, "refresh": 30 if busy else 120}


def main():
    req = json.load(sys.stdin)
    kind = req.get("request")
    if kind == "patterns":
        out = {"patterns": [
            r"\b[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+#[0-9]+\b",
            r"https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/(?:pull|issues)/[0-9]+",
            r"\bPR ?#?[0-9]{1,6}\b",
            r"(?<![A-Za-z0-9_/#&])#[0-9]{1,6}\b",
        ]}
    elif kind == "lookup":
        out = lookup(req["ref"], req.get("context", {}))
    elif kind == "related":
        out = related(req["ref"], req.get("context", {}))
    elif kind == "badge":
        out = badge(req.get("repo", {}))
    else:
        out = {"error": f"unknown request {kind}"}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        json.dump({"error": str(e)}, sys.stdout)
