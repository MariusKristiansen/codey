# codey: the demo video (script draft 3)

One continuous conversation with Claude Code inside codey: about 2 minutes, narrated.
The task is deliberately not codey's own: *breeze*, a small made-up weather app
(`demo/breeze`), has a forecast card that crams everything into one line and gets cut off
on a phone. Using codey's own code as the example confused viewers about whether we were
showing codey or just talking about code.

Recorded as one take. Claude's side is real Claude Code driven by a scripted model; its
tools run for real against `~/demo/breeze`, reset by `prep.sh` before every take
(`breeze/render.sh` makes the screenshots and mockup pictures). The pointer is codey's
demo pointer; its clicks go through codey's own handlers.

**Narrator** lines are what the voice says. **On screen** is what happens meanwhile.
Times are rough (the narrator speaks about 2.4 words a second). A line said while another
is still playing waits for it, so `--verbose` reports where the scene needs more time.

---

## Act 1: Ask (0:00–0:35) · the problem, code links, files panel

**On screen:** codey with three tabs (`api`, `docs`, `breeze`), `breeze` in front with
Claude Code ready, no panels open.

**Narrator:**
> This is codey: a terminal made for Claude Code. Every tab is a session, and the tabs come back after a restart.

**On screen:** the pointer opens the stage, on *"Forecast card today"*: the cramped one-line card.

**Narrator:**
> Beside the terminal is the stage. It holds what you and Claude look at together: screenshots, mockups, pages and video.
> Here we're working on breeze, a small weather app. Its forecast card squeezes everything into one line of small text, and on a phone it gets cut off.
> So let's ask Claude.

**On screen:** the pointer rests on the cut-off end of the card. The prompt types itself:
> the forecast card is cramped and gets cut off on a phone. how could we make it easier to read?

Claude reads `src/card.js` and `src/card.css`, then answers. A code card shows
`card.js` lines 4–11 with the bubble *"all six values in one line"*, and the next sentence
links `card.css:3` (the row never wraps and hides what doesn't fit).

**Narrator:**
> When Claude talks about code, it links to it. The lines show right in the conversation, with its note beside them.

**On screen:** the pointer clicks the card. The files panel opens on `card.js`, on the
lines, with the same bubble.

**Narrator:**
> One click opens the file, on the very lines.

## Act 2: Choose (0:35–1:10) · stage, toasts, ask

**On screen:** the prompt types:
> sketch a few options

Claude makes three mockups (HTML), each shown as it's made: *A: two lines*,
*B: big temperature*, *C: big temperature + hours*.

**Narrator:**
> Whatever Claude makes lands on the stage too, so you can follow along while it works.

**On screen:** Claude asks *"Which layout for the forecast card?"* with a picture per
option. The pointer hovers A, then B, and clicks C. The mockups get a DECIDED stamp;
Claude edits `card.js` and `card.css` (the real diff from `breeze/before` to
`breeze/after`) and shows a screenshot of the new card.

**Narrator:**
> And when it's your call, Claude asks, with a picture for every option. You answer with a click.

## Act 3: Point (1:10–1:30) · Mark, notes into the prompt

**On screen:** the pointer presses **Mark**, drags a box around the temperature on the
new card's screenshot, and types:
> the temperature could be even bigger

The note lands in Claude's prompt as `[codey] … on #5 (region …): the temperature…`.
Claude replies *"Making the temperature larger"*, edits, and shows a new screenshot.

**Narrator:**
> Feedback goes straight onto the picture. Mark a spot, write a note, and Claude gets exactly what you pointed at.

## Act 4: Review (1:30–2:05) · inline items, compare, Changes and diff

**On screen:** Claude finishes with a short summary. Under its reply, inline: the
before/after image, drawn right in the terminal, and a code link to the new CSS.

**Narrator:**
> Results can sit inline too, right where Claude talks about them.

**On screen:** the pointer opens the stage on the final card, presses **Compare**,
clicks *"Forecast card today"*, and drags the split slider across: cramped line versus new card.

**Narrator:**
> Compare two versions side by side.

**On screen:** the pointer opens the files panel, switches to **Changes**: `card.js`
and `card.css` with their +/− counts. A click opens the diff.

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
- **Title card** (`title/title.html`, rendered to `title/title.png`): the codey logo, "codey" and "A terminal made for Claude Code" on the terminal's dark grey; it holds 4 s and fades into the recording.
- **Music:** *Deep Space Drift* (Rolf's track), under the whole video at 15% volume, fading in and out.
- **Finishing:** `demo/finish.sh [music] [output]` joins the title card, the approved take (`final-take.mp4`, a copy of a good `video.mp4`; faded out over its last 1.5 s) and the music into `demo/codey.mp4`.
