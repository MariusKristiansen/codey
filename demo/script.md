# codey: the demo video (script draft 2)

One continuous conversation with Claude Code inside codey: about 2½ minutes, narrated.
The task is a real one from codey's own history: *the files panel shows the codey and
vitrail repositories as if they were two folders in one parent; make top nodes stand out.*

Recorded as five acts that continue the same session and are joined into one take.
Claude's side is real Claude Code driven by a scripted model; its tools run for real
against a throwaway clone of codey, reset before every take. The pointer is codey's
demo pointer; its clicks go through codey's own handlers.

**Narrator** lines are what the voice says. **On screen** is what happens meanwhile.
Times are rough (the narrator speaks about 2.4 words a second).

---

## Act 1: Ask (0:00–0:30) · code links, files panel

**On screen:** codey with three tabs (`api`, `docs`, `codey`), the `codey` tab in front with
Claude Code ready. The prompt types itself:
> in the files panel, codey and vitrail look like two folders in the same parent. how do we tell top nodes apart?

**Narrator:**
> This is codey: a terminal made for Claude Code. Every tab is a session, and the tabs come back after a restart.

**On screen:** Claude searches (Grep, Read), then answers. A code card opens under its
reply, showing `assets/files.html` around the row rendering, with the bubble
*"every node is drawn the same way here"*; the sentence after it has an inline link
`files.rs:120-138`.

**Narrator:**
> When Claude talks about code, it links to it. The lines show right in the conversation, with its note beside them.

**On screen:** the pointer glides to the card and clicks. The files panel slides in on
`files.html`, scrolled to the lines, with the same bubble.

**Narrator:**
> One click opens the file, on the very lines.

## Act 2: Choose (0:30–1:05) · stage, toasts, ask

**On screen:** the prompt types:
> sketch a few options

Claude makes three mockups (HTML). Each appears as a toast in the top-right while Claude
works: *A: badge*, *B: bold name*, *C: branch icon + band*.

**Narrator:**
> Whatever Claude makes, codey puts on the stage beside the terminal: images, pages, video. You can follow along while it works.

**On screen:** Claude asks *"Which look for top nodes?"*. The stage slides in with the
question panel at the bottom and one thumbnail per option. The pointer hovers A, then
B, and clicks C. The entries get a red DECIDED stamp; Claude's turn continues.

**Narrator:**
> And when it's your call, Claude asks, with a picture for every option. You answer with a click.

## Act 3: Point (1:05–1:30) · Mark, notes into the prompt

**On screen:** Claude builds option C and shows a screenshot of the real panel on the
stage. The pointer presses **Mark**, drags a box around the band of the first top node,
and types into the note:
> band needs a bit more contrast in dark mode

The note lands in Claude's prompt as `[codey] … on #N (region …): band needs…` and is
sent. Claude replies *"Raising the band's tint"*, edits, and shows a new screenshot.

**Narrator:**
> Feedback goes straight onto the picture. Mark a spot, write a note, and Claude gets exactly what you pointed at.

## Act 4: Review (1:30–2:05) · inline items, compare, Changes and diff

**On screen:** Claude finishes with a short summary. Under its reply, inline: the
before/after image, drawn right in the terminal, and a code link to the new CSS.

**Narrator:**
> Results can sit inline too, right where Claude talks about them.

**On screen:** the pointer opens the stage, presses **Compare**, clicks the "before"
thumbnail, and drags the split slider across.

**Narrator:**
> Compare two versions side by side.

**On screen:** the pointer opens the files panel, switches to **Changes**: `files.html`
and `files.rs` with their +/− counts. A click opens the diff.

**Narrator:**
> And the files panel shows everything the branch has changed, as a diff, without leaving the session.

## Act 5: Keep going (2:05–2:30) · tabs, attention, restart

**On screen:** while we watched, the `docs` tab finished; its tab is marked for
attention. The pointer clicks it: a different session, a different folder, right where it
was left. Back on `codey`, the prompt types:
> build it and restart

Claude runs the build and `codey restart`. The window closes and comes back with all
three tabs, each resuming its session.

**Narrator:**
> Many sessions, one window. Restart codey, and every tab comes back where it was.
> codey. A terminal made for Claude Code.

**End card** (slide, not video): the name, the icon, `cargo install`, the repository link.

---

## Open questions

- **Act 5's restart** has to end and resume the window mid-recording. If the screen cast
  can't follow the window across that, the restart becomes its own short clip joined at
  a cut, which is fine on video.
- **Dummy tabs** `api` and `docs` need believable content. I'd use two more scripted demo
  sessions on harmless folders, never real session names.

## What codey still needs for this

- `say` steps: voiced lines cached per text, scene timing driven by their length, mixed
  into the video after recording.
- A `drag` for the pointer (Mark's box, the compare slider).
- Several demo tabs in one scene (`api`, `docs` next to `codey`).
- Captions drawn by codey over the window, timed by the narration's word timings.

## Decided

- **Voice:** Gemini TTS "Puck" (calm, warm demo narrator).
- **Captions on**, for people watching muted.
- **Music** goes in after recording: mixed in the same pass as the voice, ducked under the narrator's lines.
