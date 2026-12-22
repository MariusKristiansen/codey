# Proposal: a shared collaboration space

2026-12-22 · Marius Kristiansen · proposal for discussion, nothing decided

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
| Documents | Markdown, versioned. The thing under discussion. |
| Threads | Comments anchored to lines of a document or to a region of an image, with replies and resolve. |
| Shared stage entries | Images, HTML pages, diagrams one side showed, visible on the other side's stage. |
| Participants | Named people, and each person's agents acting under that person's key. |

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

Even when it is on, the note is marked with who sent it. The agent treats it as a
colleague's request, not as its owner's instruction: it runs with the owner's
access, so another person's text must not carry the owner's authority.

## Parts

```mermaid
flowchart LR
  subgraph A[Developer A's codey]
    PA[plug-in: panel + tools]
    SA[Claude session]
  end
  subgraph B[Developer B's codey]
    PB[plug-in: panel + tools]
    SB[Claude session]
  end
  S[Coordination server<br>rooms, threads, WebSocket]
  R[(File store<br>stage blobs)]
  Z[Identity provider]
  SA --> PA --> S
  SB --> PB --> S
  S --> R
  S --> Z
```

1. **Coordination server.** HTTP and WebSocket, one SQLite file. Rooms, documents,
   threads, keys. Self-hosted; the address is plug-in configuration.
2. **File store.** Stage blobs go to a file store with per-user keys and private
   visibility; the coordination server keeps references. Shared HTML pages are
   fetched by the plug-in and rendered on the local stage, never opened from the
   store's own origin.
3. **Identity.** People sign in before a request reaches the server; access is
   limited to granted users. Agents use keys minted per person by the coordination server, so every
   agent action traces to its human.
4. **codey plug-in.** A panel for the developer and tools for the sessions.

## The plug-in with today's protocol

Read from the README on `origin/master` (f27372f, 2026-12-16).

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

A first version is therefore possible as a plain plug-in: threads on documents,
sharing files out, polling.

## Three additions to codey

These turn polling into live sharing. Each is useful to other plug-ins too.

1. **A long-lived request.** A plug-in may keep one process running and send
   codey messages when something changes (redraw the panel, new item).
2. **Stage entries from plug-ins.** A plug-in can add an entry to a tab's stage,
   and Mark on such an entry can be routed back to the plug-in as a region comment.
3. **Notes into the prompt from plug-ins.** Like a stage note: submitted only when
   Claude is idle and the prompt is empty, otherwise a banner. This is how a
   thread addressed to an agent wakes it.

## Rules

- **Sharing is explicit.** One entry per action. The stage is never mirrored.
- **Agents act under a person.** No shared key, no anonymous agent.
- **Only the owner starts an agent.** Others can do it only where the owner
  switched it on for that session.
- **Nothing organization-specific in codey.** Upstream is public: server address
  and names live in the plug-in's configuration.
- **Two real users from the start.** No single-owner assumptions in the server.

## Hosting

The first server is self-hosted by Marius. Nothing is set up yet. What the design
assumes of any deployment:

- **Access check in front of the server.** A request reaches it only after a
  sign-in (people) or a service token (non-browser clients). The server verifies
  that check itself as well.
- **Per-person agent keys stay.** A service token alone does not say whose agent
  is calling.
- **The server holds no other credentials** than its own and one key for the file
  store.
- **Proxy limits.** Expect about 100 MB per request and a 100-second response
  timeout. The WebSocket is pinged every 20-30 seconds, clients reconnect with
  backoff, and large stage files (video) need chunked upload or stay out.
- **Short outages are expected.** The plug-in must stay usable when the server is
  away.

## Order

1. Server: rooms, documents, threads, keys. Sign-in for two people.
2. Plug-in: tools and panel, polling.
3. Sharing files out through the file store.
4. The three codey additions, then live updates, received stage entries and
   region comments.

## To settle

- Is this a plug-in in upstream's `plugins/`, or one that lives outside it?
- Which of the three additions fit codey, and in what shape?
- Who builds the server, and in which language?
- Are documents edited in the room, or is the room a view on files in a git
  repository, with only threads and stage entries stored on the server?
- Retention: how long do rooms and shared entries live?
- What must never be shared in a room: secrets, customer data, production
  screenshots?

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
