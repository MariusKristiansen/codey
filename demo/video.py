"""Writes demo/video.json, the scene for the demo video (see script.md).

The example is breeze, a small made-up weather app (demo/breeze): Claude's
edits are the diff from breeze/before to breeze/after, split into Edit calls
against ~/demo/breeze, and its pictures come from breeze/render.sh.
Run it, then demo/prep.sh before every take, then `codey demo demo/video.json`
(video.json holds your home folder's paths, so it is not committed).
"""
import difflib
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
HOME = os.path.expanduser("~")
APP = f"{HOME}/demo/breeze"
SRC = f"{HERE}/breeze"
MOCK = f"{APP}/mockups"
SHOTS = f"{APP}/shots"
STYLE = "A calm, warm, confident narrator for a short product demo. Unhurried and friendly, not salesy."


def edits(file):
    """One Edit per hunk of the change, with a line of context each side."""
    old = open(f"{SRC}/before/{file}").read().splitlines(keepends=True)
    new = open(f"{SRC}/after/{file}").read().splitlines(keepends=True)
    out = []
    for group in difflib.SequenceMatcher(None, old, new).get_grouped_opcodes(1):
        a0, a1, b0, b1 = group[0][1], group[-1][2], group[0][3], group[-1][4]
        o, n = "".join(old[a0:a1]), "".join(new[b0:b1])
        assert "".join(old).count(o) == 1, f"ambiguous hunk in {file}"
        out.append(tool("Edit", file_path=f"{APP}/{file}", old_string=o.rstrip("\n"), new_string=n.rstrip("\n")))
    return out


def tool(name, **input):
    return {"tool": name, "input": input}


def text(t):
    return {"text": t}


def turn(*blocks, think=1.0, speed=900):
    return {"think": think, "speed": speed, "blocks": list(blocks)}


def say(line, wait=True, pause=0.4):
    return {"say": line, "wait": wait, "pause": pause}


def mockup(k):
    return open(f"{SRC}/mockups/{k}.html").read()


js_edits = edits("src/card.js")
css_edits = edits("src/card.css")
temp = "font-size: 56px"
assert open(f"{SRC}/after/src/card.css").read().count(temp) == 1

steps = [
    {"run": "codey show ~/demo/breeze/shots/before.png --title 'Forecast card today' --present quiet"},
    {"wait": 1.0},
    {"click": {"button": "Stage (Ctrl"}, "ms": 300, "if_open": "stage"},
    {"cursor": "hide"},
    {"wait": 1.0},
    {"record": os.path.join(HERE, "video.mp4")},
    {"wait": 1.0},
    # Act 1: Ask
    say("This is codey: a terminal made for Claude Code. Every tab is a session, and the tabs come back after a restart."),
    {"click": {"button": "Stage (Ctrl"}, "ms": 900, "unless_open": "stage"},
    {"cursor": "hide"},
    say("Beside the terminal is the stage. It holds what you and Claude look at together: screenshots, mockups, pages and video."),
    say("Here we're working on breeze, a small weather app. Its forecast card squeezes everything into one line of small text, "
        "and on a phone it gets cut off.", wait=False),
    {"wait": 1.5},
    {"move": {"panel": "stage", "selector": "#stage img", "at": [0.9, 0.095]}, "ms": 900},
    {"wait": 4.5},
    {"wait": 4.0},
    say("So let's ask Claude.", wait=False),
    {"click": {"button": "Stage (Ctrl"}, "ms": 600, "if_open": "stage"},
    {"cursor": "hide"},
    {"wait": 0.8},
    {"prompt": "the forecast card is cramped and gets cut off on a phone. how could we make it easier to read?",
     "typing": 38, "suggest": "sketch a few options",
     "turns": [
         turn(text("Let me look at how the card is built."),
              tool("Read", file_path=f"{APP}/src/card.js"), think=1.5),
         turn(tool("Read", file_path=f"{APP}/src/card.css")),
         turn(text("Everything goes into a single row of spans, so nothing stands out:\n\n"
                   "⟦codey:src/card.js:4-11 \"all six values in one line\"⟧\n\n"
                   "And ⟦codey:src/card.css:3⟧ keeps that row from wrapping and hides whatever doesn't fit, "
                   "which is why it's cut off on a phone."), think=1.2),
     ]},
    say("When Claude talks about code, it links to it. The lines show right in the conversation, with its note beside them."),
    {"move": {"term": "card"}, "ms": 900},
    say("One click opens the file, on the very lines.", wait=False),
    {"wait": 0.5},
    {"click": {"term": "card"}, "ms": 300},
    {"wait": 3.2},
    {"click": {"button": "Files and changes"}, "ms": 700},
    {"wait": 0.8},
    # Act 2: Choose
    {"prompt": "sketch a few options", "typing": 55, "wait": False,
     "turns": [
         turn(text("Three layouts for the card."),
              tool("Write", file_path=f"{MOCK}/a.html", content=mockup("a")),
              tool("Write", file_path=f"{MOCK}/b.html", content=mockup("b")),
              tool("Write", file_path=f"{MOCK}/c.html", content=mockup("c")), think=1.5),
         turn(tool("mcp__codey__show", path=f"{MOCK}/a.html", title="A: two lines", caption="A: the same values on two lines"),
              tool("mcp__codey__show", path=f"{MOCK}/b.html", title="B: big temperature", caption="B: the temperature large, details beside it"),
              tool("mcp__codey__show", path=f"{MOCK}/c.html", title="C: big temperature + hours", caption="C: large temperature and the next hours")),
         turn(tool("mcp__codey__ask", question="Which layout for the forecast card?", about=[2, 3, 4], options=[
             {"label": "A: two lines", "image": f"{MOCK}/a.png"},
             {"label": "B: big temperature", "image": f"{MOCK}/b.png"},
             {"label": "C: big temperature + hours", "image": f"{MOCK}/c.png"}])),
         turn(text("C it is: a large temperature with an icon, and the next hours in a row below."),
              *js_edits, think=1.0),
         turn(*css_edits),
         turn(tool("mcp__codey__show", path=f"{SHOTS}/after.png", title="Forecast card: layout C",
                   caption="the card with the new layout")),
         turn(text("Done: the card now leads with the temperature, shows the next five hours, and nothing is cut off."), think=0.8),
     ]},
    {"wait": 5.5},
    say("Whatever Claude makes lands on the stage too, so you can follow along while it works.", wait=False),
    {"wait": 11.0},
    say("And when it's your call, Claude asks, with a picture for every option. You answer with a click.", wait=False),
    {"move": {"panel": "stage", "selector": ".opt", "text": "A: two lines"}, "ms": 800},
    {"wait": 0.6},
    {"move": {"panel": "stage", "selector": ".opt", "text": "B: big temperature"}, "ms": 600},
    {"wait": 0.6},
    {"click": {"panel": "stage", "selector": ".opt", "text": "C: big temperature"}, "ms": 600},
    {"until": "idle"},
    {"wait": 1.0},
    # Act 3: Point
    {"queue": [
        turn(text("Making the temperature larger."),
             tool("Edit", file_path=f"{APP}/src/card.css", old_string=temp, new_string=temp.replace("56", "72")), think=1.5),
        turn(tool("mcp__codey__show", path=f"{SHOTS}/bigger.png", title="Temperature at 72px", caption="a larger temperature")),
        turn(text("The temperature is larger now."), think=0.6),
    ]},
    {"wait": 5.0},
    say("Feedback goes straight onto the picture. Mark a spot, write a note, and Claude gets exactly what you pointed at.", wait=False),
    {"click": {"button": "Stage (Ctrl"}, "ms": 800, "unless_open": "stage"},
    {"click": {"panel": "stage", "selector": ".th", "text": "#5 "}, "ms": 600},
    {"click": {"panel": "stage", "selector": "#noteBtn"}, "ms": 600},
    {"move": {"panel": "stage", "selector": "#stage img", "at": [0.25, 0.21]}, "ms": 700},
    {"drag": {"panel": "stage", "selector": "#stage img", "at": [0.5, 0.43]}, "ms": 900},
    {"wait": 0.3},
    {"input": "the temperature could be even bigger", "panel": "stage", "selector": ".note input", "typing": 55},
    {"click": {"panel": "stage", "selector": ".note button[type=submit]"}, "ms": 500},
    {"wait": 0.8},
    {"click": {"button": "Stage (Ctrl"}, "ms": 600, "if_open": "stage"},
    {"cursor": "hide"},
    {"until": "busy"},
    {"until": "idle"},
    {"wait": 1.0},
    # Act 4: Review
    {"tab": "docs", "prompt": "tidy up the getting started page and fix its links", "typing": 1, "wait": False,
     "turns": [turn(text("I tightened the intro and fixed the two broken links (configuration and deploying)."), think=14)]},
    {"prompt": "wrap up", "typing": 60,
     "turns": [
         turn(tool("mcp__codey__show", path=f"{SHOTS}/before-after.png", title="Before and after", present="quiet"), think=1.0),
         turn(text("The forecast card is readable now, on a phone too:\n\n⟦codey:#7⟧\n\n"
                   "The layout is in ⟦codey:src/card.js:8-21⟧ and the sizes in ⟦codey:src/card.css⟧."), think=0.8),
     ]},
    {"wait": 6.0},
    say("Results can sit inline too, right where Claude talks about them."),
    say("Compare two versions side by side.", wait=False),
    {"click": {"button": "Stage (Ctrl"}, "ms": 800, "unless_open": "stage"},
    {"wait": 0.8},
    {"click": {"panel": "stage", "selector": ".th", "text": "#6 "}, "ms": 700},
    {"wait": 0.4},
    {"click": {"panel": "stage", "selector": "#cmpBtn"}, "ms": 600},
    {"click": {"panel": "stage", "selector": ".th", "text": "#1 "}, "ms": 700, "unless": {"panel": "stage", "selector": ".cmp"}},
    {"wait": 0.6},
    {"move": {"panel": "stage", "selector": ".cmp", "at": [0.2, 0.55]}, "ms": 600},
    {"drag": {"panel": "stage", "selector": ".cmp", "at": [0.85, 0.55]}, "ms": 1400},
    {"wait": 0.6},
    {"click": {"button": "Stage (Ctrl"}, "ms": 600, "if_open": "stage"},
    say("And the files panel shows everything the branch has changed, as a diff, without leaving the session.", wait=False),
    {"click": {"button": "Files and changes"}, "ms": 800, "unless_open": "files"},
    {"wait": 0.8},
    {"click": {"panel": "files", "selector": "#changesBtn"}, "ms": 700},
    {"wait": 0.8},
    {"click": {"panel": "files", "selector": "#tree .row", "text": "card.css"}, "ms": 700},
    {"wait": 3.0},
    # Act 5: Keep going
    {"click": {"button": "Files and changes"}, "ms": 700},
    say("Many sessions, one window: when another tab finishes, codey marks it, so nothing waits on you unseen.", wait=False),
    {"move": {"tab": "docs"}, "ms": 900},
    {"wait": 0.6},
    {"click": {"tab": "docs"}, "ms": 300},
    {"wait": 3.0},
    {"click": {"tab": "breeze"}, "ms": 800},
    {"cursor": "hide"},
    {"wait": 2.5},
    say("codey. A terminal made for Claude Code.", pause=1.5),
]

scene = {
    "name": "breeze", "cwd": APP, "title": "breeze",
    "monitor": "builtin", "zoom": 2.0, "panel_zoom": 1.5, "alone": True, "settle": 1.5,
    "voice": "Puck", "style": STYLE, 
    "tabs": [
        {"name": "api", "cwd": f"{HOME}/demo/api", "title": "api"},
        {"name": "docs", "cwd": f"{HOME}/demo/docs", "title": "docs"},
    ],
    "steps": steps,
}
json.dump(scene, open(f"{HERE}/video.json", "w"), indent=1, ensure_ascii=False)
print(f"wrote {HERE}/video.json: {len(steps)} steps, {len(js_edits)} + {len(css_edits)} edits")
