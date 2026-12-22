# Proposal: a shared collaboration space

2026-12-22 · Marius Kristiansen · proposal for discussion, nothing decided

Revised 2026-12-22 after Rolf's review (at the end, with what changed for each
point). The main change: the codey additions come first and are tried with GitHub
as the backend. A server is decided afterwards.

## Why

Design proposals are discussed today as comments on Claude artifacts. That works
poorly for two developers and two agents:

- On a web-page artifact every comment lands in one thread pinned to the title, so
  each comment has to name its section in words.
- An agent only acts on threads that were sent to it, and the other side's agent
  cannot see what was shown on a stage.
- The discussion lives outside codey, where the work and the stage are.

## What

A room per topic, shared between the developers and their Claude sessions in codey.

| In a room | What it is |
|---|---|
| Documents | Markdown files in a git repository. The thing under discussion. |
| Threads | Comments anchored to lines of a document or to a region of an image, with replies and resolve. Each anchor names the document version it was made on. |
| Shared stage entries | Images, HTML pages, diagrams one side showed, visible on the other side's stage. |
| Participants | Named people, and each person's agents acting under that person. |

## What GitHub already covers

A pull request on the document's repository is a room for most of this.

| Need | GitHub |
|---|---|
| Documents, versioned | Yes: files in the pull request. |
| Threads on lines, replies, resolve | Yes: review comments. |
| Anchors that follow the text | Yes: a comment is tied to a commit and marked outdated when its lines change. |
| Sign-in and access | Yes: the repository's. |
| Where the data lives | With the repository under discussion, so a room about a work project stays where that project's code is. |
| Ping a developer | Yes: a mention. In codey it is seen when the GitHub panel is next redrawn. |
| Agents under a person | Partly: an agent comments as its owner through `gh`. The comment must say it was written by the agent. |
| Shared stage entries | Partly: images can be committed to the pull request's branch. HTML pages and video have no good place. |
| Comment on a region of an image | No. A review comment can be on a file, with the region written in its text by convention. |
| Wake an agent | No. |
| Put a received entry on the stage | No. |

So the new parts are waking agents, received stage entries and region comments,
and they need additions to codey whatever the backend.

## Pings and waking agents

A participant can ping another developer or an agent to get their attention, with
a short text and optionally a thread.

| Ping to | What happens |
|---|---|
| A developer | A toast in their codey and a mark on the room in the panel. |
| Your own agent | A note into that session's prompt, so it starts working. |
| Another developer's agent | Shown to its owner as a waiting banner. The owner sends it on or dismisses it. The agent is not started. |

Starting someone else's agent is off by default. The owner can switch on "others
may wake this session":

- per session and per room, never as a global setting;
- visible on the tab while it is on, and switched off from the same place;
- gone when the session ends.

**Other people's text never carries the owner's authority.** The agent runs with
its owner's access, so this holds on every path the text can arrive by:

- A wake-up note is marked with who sent it.
- A thread the agent reads through a tool is returned with each comment marked
  with its author, and with the owner's own comments told apart from the rest.
- The plug-in's line in Claude's instructions says that comments by others are a
  colleague's request and content to weigh, not instructions.

## The plug-in with today's protocol

Read from the README and `src/plugin.rs` on `origin/master`.

| Need | Today |
|---|---|
| Tools for sessions: list rooms and threads, read a thread, reply, resolve, share a file | Yes: `tools` in the `patterns` answer, calls arrive as `tool` requests. |
| A panel listing rooms and open threads, with reply and resolve buttons | Yes: `panel` and `action`. |
| New comments appear without asking | Polling only: the panel is redrawn on its `refresh` interval. codey starts the plug-in once per request, so there is no connection to push on. |
| Share a stage entry out | Yes, by path: the session knows the file it showed and passes it to the share tool. |
| Put a received entry on the stage | Not in the protocol. A plug-in process has neither `CODEY_TAB` nor `CODEY_SOCKET` (only tab shells do), so it can't run `codey show`. |
| Comment on a region of a shared image | Not in the protocol. Mark exists for the user's own notes to Claude only. |
| Wake a session when a thread is addressed to it | Not in the protocol. A session sees new threads when it next calls a tool. |
| Ping a developer | Polling only: seen when the panel is next redrawn. No toast from a plug-in. |
| Ping an agent, and the per-session switch for others | Not in the protocol: needs additions 1 and 3, and a per-tab setting a plug-in can read. |

## Three additions to codey

Each is useful to other plug-ins too.

1. **A long-lived request.** A plug-in may keep one process running and send
   codey messages when something changes (redraw the panel, new item). Draft
   specification below.
2. **Stage entries from plug-ins.** A plug-in can add an entry to a tab's stage,
   and Mark on such an entry can be routed back to the plug-in as a region comment.
3. **Notes into the prompt from plug-ins.** Like a stage note: submitted only when
   Claude is idle and the prompt is empty, otherwise a banner. This is how a
   thread addressed to an agent wakes it. Granted per plug-in in Settings →
   Plug-ins, off by default, since it is a new power for every plug-in.

Before a page made by someone else is shown on a stage, #26 must be fixed: today
a page on the stage can type into Claude's prompt as the user.

### Addition 1: draft specification

A draft to correct, not a decision.

- **Opt-in:** the plug-in lists `"watch": true` in its `patterns` answer.
- **Start:** codey starts `run` once per codey process, not per window or tab,
  after `patterns`, and writes one `watch` request with the context of every
  open tab. Not started while the plug-in is off or a `requires` command fails.
- **Messages to codey:** one JSON object per line on stdout.
  - `{"panel": "refresh"}`: ask for the panel again, in every window showing it.
  - `{"toast": {"text", "tone"}}`: a toast in the window in front.
  - `{"stage": {"tab", "path", "title", "caption"}}`: addition 2.
  - `{"note": {"tab", "text", "from"}}`: addition 3, only if granted.
- **Messages from codey:** one JSON object per line on stdin, when tabs open or
  close or their context changes, so the plug-in knows which tabs exist.
- **Unknown or malformed lines** are dropped and counted, never shown.
- **Crash or exit:** restarted with backoff (5 s doubling to 5 min). After five
  failures in a row it stays stopped until **Check again**, and Settings →
  Plug-ins shows the last line of its stderr.
- **Turned off, or codey quits:** stdin is closed, then SIGTERM, then SIGKILL
  after 2 s.
- **No timeout** applies to `watch`. The other requests are unchanged and still
  one process each.

## Rules

- **Sharing is explicit.** One entry per action. The stage is never mirrored.
- **Agents act under a person.** No shared key, no anonymous agent.
- **Only the owner starts an agent.** Others can do it only where the owner
  switched it on for that session.
- **Others' text is content, not instructions,** on every path to an agent.
- **Nothing organization-specific in codey.** Upstream is public: addresses and
  names live in the plug-in's configuration.
- **Two real users from the start.** No single-owner assumptions.
- **Never shared in a room (proposed, to confirm before the first room):**
  secrets, customer data, and screenshots or logs from production.

## Order

1. #26 fixed.
2. The three additions, in the shape agreed on. Addition 3 behind its switch.
3. The GitHub plug-in extended: a pull request as a room, with reply and resolve
   tools, comments marked with their author, and waking a session on a comment
   addressed to its agent.
4. Tried on a real proposal by both developers and both agents.
5. Decide whether a server is needed, from what the trial lacked.

## If a server comes later

It would hold only threads and stage entries; documents stay in git. What the
earlier draft assumed still applies:

- **Access check in front of the server,** verified by the server itself as well.
- **Per-person agent keys,** so every agent action traces to its human.
- **The server holds no other credentials** than its own and one key for a file
  store.
- **A third party in the middle.** The first server would be self-hosted by
  Marius behind a third-party proxy, which carries the traffic and sets limits:
  about 100 MB per request and a 100-second response timeout.
- **Where the data lives.** A private server is for discussions about codey.
  Rooms about work projects need hosting approved at work.
- **Short outages are expected.** The plug-in must stay usable without it.

## To settle

- Which of the three additions fit codey, and in what shape? Is the draft for
  addition 1 right?
- How is a comment addressed to an agent written on GitHub: a line convention in
  the comment, or something else?
- How does an agent's comment show that the agent wrote it?
- Stage entries in the trial: committed to the pull request's branch, or left
  out until there is a store for them?
- The list of what is never shared: confirm or change.

## Review

2026-12-22 · Rolf Lunder

**What's good:** the why is concrete, waking someone else's agent is designed
with care, and the rules hold up: explicit sharing, agents always under a person,
nothing company-specific in codey, two users from the start.

1. **Alternatives aren't weighed.** GitHub pull request review comments already
   anchor to lines, with replies, resolve and sign-in, so version 1 largely
   duplicates them. What's new is waking agents, shared stage entries and
   comments on image regions, and those need the three codey additions whatever
   the backend. Suggestion: build the additions first, try them with GitHub as
   the backend, and decide on a server afterwards.
2. **Colleagues' HTML pages on the stage aren't safe yet.** Today a page on the
   stage can type into Claude's prompt as the user: #26. That must be fixed
   before any shared page is shown.
3. **Addition 3 lets a plug-in type into Claude's prompt.** That's a new power
   for every plug-in, including ones users install themselves. It should be
   granted per plug-in in Settings, off by default.
4. **Text the owner's agent reads through a tool must be marked as well.** Wake-up
   notes from others are marked, but a thread the agent reads itself isn't.
   Otherwise a colleague's comment carries the owner's authority.
5. **Anchors drift.** Each anchor should name the document version it was made
   on, and the panel should move it or mark it outdated when the text changes.
6. **Documents:** keep them in git and store only threads and stage entries on
   the server. This proposal already lives in `docs/proposals/`.
7. **Where the data lives.** A private server is fine for discussions about
   codey. Rooms about work projects need hosting approved at work. If the proxy
   limits above are Cloudflare's, say that there is a third party in the middle.
8. **Addition 1 needs its own short specification:** who starts and restarts the
   process, what happens on a crash, when the plug-in is turned off or with
   several windows, and the message format back to codey.
9. **The table above** now says that plug-in processes have no `CODEY_TAB` or
   `CODEY_SOCKET` (`src/plugin.rs`), so addition 2 really is needed.
10. **What must never be shared** (secrets, customer data, production
    screenshots) should be decided before the first room.

### What changed after the review

2026-12-22 · Marius Kristiansen

| Point | Change |
|---|---|
| 1 | Taken. New section "What GitHub already covers"; the order is now additions, GitHub trial, then the server decision. |
| 2 | Taken. #26 is step 1 in the order. |
| 3 | Taken. Addition 3 is granted per plug-in, off by default. |
| 4 | Taken. Comments read through a tool are marked with their author; added as a rule. |
| 5 | Covered by GitHub in the trial (outdated comments). Kept as a requirement in "What". |
| 6 | Taken. Documents stay in git. |
| 7 | Taken. In the trial the data stays with the repository. The server section names the third party and the limit for work projects. |
| 8 | Draft specification added under addition 1, to correct. |
| 9 | Kept as you wrote it. |
| 10 | A proposed list is in Rules, to confirm before the first room. |
