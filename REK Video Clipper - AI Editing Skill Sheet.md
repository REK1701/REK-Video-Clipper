---
name: rek-video-clipper-editing
description: How to edit video with REK Video Clipper 1.16 by driving it through its local control port. Read all of section 1 and 2 before the first command.
---

# REK Video Clipper: editing skill sheet for an AI

REK Video Clipper is a Windows video editor with a project bin, sequences (timelines), video and audio
tracks, titles, effects and export. **Everything it can do is a command** with an id such as
`timeline.place` or `export.quick`. You send commands as JSON to the running program. You do not need
to move the mouse.

Installed program: `C:\Program Files\REK Video Clipper\REK Video Clipper.exe`
There is no separate command-line tool or MCP server in the installed app. The control port is the way in.

## 1. Rules for working safely

1. **Source footage is read-only.** Never write, rename, move or delete anything where the user keeps
   their originals. Work only in the project folder. Ask before importing from a drive they call a master.
2. Ask before downloading anything (speech models, voices, web video) and before overwriting a file
   that already exists.
3. If the user already has the program open, do not close it. Ask them to save and close it, then
   start it with the control port.
4. Save after each block of work (`file.save`). Do not quit while `jobs.list` shows an unfinished job.
5. Say what you actually checked. After an export, confirm the job finished and the file exists.

## 2. The five things that go wrong on a first edit

**A. Times.** A key named `time` or `delta` must be a **whole number of ticks**:
254,016,000,000 ticks = 1 second. Where a command's parameter list shows `seconds`, `frame` or
`timecode`, you may use those instead, **as their own keys**.

```
RIGHT  {"item": 3, "track": "V1", "seconds": 4}
RIGHT  {"item": 3, "track": "V1", "time": 1016064000000}
WRONG  {"item": 3, "track": "V1", "time": {"seconds": 4}}
```

The program refuses the wrong form with an error that gives the ticks to write instead. (Builds
from before this was added ignored it without a word, acted at the playhead and could overwrite
clips. If the app is not the latest 1.16 setup, look at the timeline after every timed command.)
The one place an object is right is `sourceIn` and `duration` of `timeline.place`:
`"sourceIn": {"seconds": 5}`.

`graphics.newText` is different again: there `seconds` is how long the title lasts, and `time`
(ticks) is where it starts.

| Frame rate | Ticks in one frame |
|---|---|
| 23.976 | 10594584000 |
| 24 | 10584000000 |
| 25 | 10160640000 |
| 29.97 | 8475667200 |
| 30 | 8467200000 |
| 59.94 | 4237833600 |
| 60 | 4233600000 |

**B. Misspelled parameter names are still ignored.** Only the times above are checked. Copy names
from `engine.commands`, and look at the timeline after each edit.

**C. Two kinds of id.** `item` = a file in the project bin. `clip` = a piece on the timeline. Cuts,
inserts and overwrites make new clip ids, so read `sequence.inspect` again before using one.

**D. Sync lock.** Ripple deletes and insert edits shift **every sync-locked track**, and an insert
cuts whatever it lands in, titles included. A ripple delete is refused if a long music clip is in the
way. For a music bed, turn its sync lock off first:
`timeline.setTrack {"track": "A2", "syncLock": false}`

**E. Long jobs.** A reply is waited for only 60 seconds. Export with `"wait": false` and check
`jobs.list` until the job shows `"finished": true`.

## 3. Connecting

Save this as `rek.py` somewhere outside the user's footage. It needs Python 3 and nothing else.
It starts the program if needed and sends one command per call.

```python
import json, os, secrets, socket, subprocess, sys, tempfile, time

EXE = os.environ.get("REK_EXE", r"C:\Program Files\REK Video Clipper\REK Video Clipper.exe")
PORT = int(os.environ.get("REK_PORT", "9876"))
TOKEN_FILE = os.path.join(tempfile.gettempdir(), f"rek-clipper-{PORT}.token")

def connect():
    return socket.create_connection(("127.0.0.1", PORT), timeout=90)

def start():
    token = secrets.token_hex(32)                       # new for each session, keep it private
    with open(TOKEN_FILE, "w") as f:
        f.write(token)
    subprocess.Popen([EXE, "--control", str(PORT)], env=dict(os.environ, FILMCRAFT_CONTROL_TOKEN=token))
    for _ in range(60):
        time.sleep(1)
        try:
            connect().close()
            return
        except OSError:
            pass
    sys.exit("The program did not open its control port.")

def call(method, params=None):
    with open(TOKEN_FILE) as f:
        token = f.read().strip()
    with connect() as s:
        io = s.makefile("rwb")
        io.write((json.dumps({"id": 1, "token": token, "method": method, "params": params or {}}) + "\n").encode())
        io.flush()
        return json.loads(io.readline())

def run(command, **params):
    reply = call("engine.execute", {"command": command, "params": params})
    if not reply.get("ok"):
        raise RuntimeError(f"{command}: {reply.get('error')}")
    return reply.get("result")

if __name__ == "__main__":
    if sys.argv[1:] == ["start"]:
        start()
    else:                                                # python rek.py <command> <file with JSON params>
        params = {}
        if len(sys.argv) > 2:
            with open(sys.argv[2], encoding="utf-8") as f:
                params = json.load(f)
        print(json.dumps(run(sys.argv[1], **params), indent=1))
```

```
python rek.py start
python rek.py project.inspect
```

It is easiest to import it in your own Python script: `from rek import run, call`.

## 4. A first edit, start to finish

```python
from rek import run, call

# 1. A project folder. It makes "Master Videos", "Finished Videos" and "Project Files" inside.
run("rek.project.new", name="My Edit", parent=r"D:\Edits")      # ask the user where

# 2. Import. The reply lists the new item ids in the same order as the paths.
items = run("file.import", paths=[r"D:\Footage\a.mp4", r"D:\Footage\b.mp4", r"D:\Footage\music.wav"])["items"]
a, b, music = items
run("project.items", recursive=True)          # names, durations, frame size, frame rate

# 3. A sequence. matchSequence on the first clip gives it that clip's frame size and rate.
run("file.newSequence", name="Main")

# 4. Lay down the chosen parts. sourceIn and duration pick the part of the file.
run("timeline.place", item=a, track="V1", seconds=0, sourceIn={"seconds": 5}, duration={"seconds": 8},
    matchSequence=True)
run("timeline.place", item=b, track="V1", seconds=8, sourceIn={"seconds": 0}, duration={"seconds": 6})

# 5. Look. Every clip has: clip (id), name, startFrame, endFrame, sourceIn (ticks).
seq = run("sequence.inspect")
first = seq["video"][0]["items"][0]["clip"]
second = seq["video"][0]["items"][1]["clip"]

# 6. Tighten: take 30 frames off the end of the first clip and close the gap.
run("timeline.trim", clip=first, edge="out", mode="ripple", deltaFrames=-30)

# 7. A dissolve into the second clip.
run("sequence.applyVideoTransition", clip=second, effect="cross_dissolve", frames=20, edge="in")

# 8. A title, 1 second in, for 4 seconds, on a track above.
run("graphics.newText", text="My Title", position=[960, 900], size=110, seconds=4, time=254016000000)
run("graphics.set", layer=0, props={"align": "center", "fill_color": "#ffcc00", "shadow": True})

# 9. Music under it, turned down, fading out.
run("timeline.place", item=music, track="A2", seconds=0, duration={"seconds": 13})
run("timeline.setTrack", track="A2", syncLock=False)
bed = run("sequence.inspect")["audio"][1]["items"][0]["clip"]
run("effects.setParam", clip=bed, effect="volume", param="level", value=-14)     # dB
run("sequence.applyAudioTransition", clip=bed, effect="constant_power", frames=60, edge="out")

# 10. Check the picture at 2 seconds, then open the PNG and look at it.
run("file.exportFrame", path=r"D:\Edits\My Edit\check.png", time=508032000000)

# 11. Save and export. With no path the file goes to "Finished Videos".
run("file.save")
job = run("export.quick", wait=False)
print(job["path"], [j for j in run("jobs.list") if j["id"] == job["job"]])      # repeat until finished
```

To see the whole window: `call("ui.screenshot", {"path": r"D:\Edits\My Edit\screen.png"})`.

## 5. Commands by task

`?` means optional. `clips` is a list of clip ids.

**Project and bin**
- `file.open {path}` opens a `.fcproj`. `file.save {path?}`. `file.saveCopy {path}`.
- `file.import {paths, bin?}`, `file.importFolder {path}`, `file.newBin {name}`
- `project.items {recursive?}`, `project.inspect`, `media.status`
- Missing files: `media.findMissing`, `media.relink {item, path}`
- Choppy 4K playback: `media.createProxies {items}`

**Timeline**
- `timeline.place {item | items, track, seconds | frame | time, sourceIn?, duration?, insert?, video?, audio?, matchSequence?}`
  Overwrites unless `insert` is true. `items` places several back to back.
- Cut: `timeline.razor {clip, seconds}` cuts the clip and its linked sound.
  `timeline.razor {track, seconds}` cuts that one track only. `sequence.addEditAllTracks` cuts all at the playhead.
- Remove: `edit.rippleDelete {clips}` closes the gap; `edit.clear {clips}` leaves it.
- Trim: `timeline.trim {clip, edge: "in"|"out", mode: "regular"|"ripple", deltaFrames}`
- Also `timeline.slip {clip, deltaFrames}`, `timeline.roll {left, right, deltaFrames}`
- Move: `timeline.move {moves: [{clip, track, time}]}` (`time` in ticks)
- Speed: `clip.speedDuration {clips, speed, ripple?}` (speed is percent)
- `playhead.set {seconds | frame | timecode}`, `sequence.closeGap {track, time}`
- `edit.undo`, `edit.redo`, `history.list`

**Picture**
- `effects.list {kind: "Video"|"VideoTransition"|"Audio"|"AudioTransition"}` gives the names.
- `effects.apply {clips, effect}`, for example `"gaussian_blur"`
- `effects.setParam {clip, effect: "motion", param: "scale", value: 120}`
- Frame-size mismatch: `clip.fitToFrame {clips}` or `clip.fillFrame {clips}`
- Colour presets: `lumetri.presets`, `lumetri.applyPreset {name, clips}`
- Letterbox bars over the whole sequence: `framing.setBar {enabled: true, ratio: "2.35:1"}`
- Running timecode on screen: `framing.setTimecode {enabled: true, position: "topCenter"}`

**Titles**
- `graphics.newText {text, position, size?, font?, seconds?, time?}`
- `graphics.setText {clip?, layer?, text}`
- `graphics.set {clip? | clips?, layer, props}`; props include `font`, `font_style`, `size`, `align`,
  `fill_color`, `stroke`, `stroke_width`, `shadow`, `background`, `position`, `opacity`.
  Without `clip` it changes the selected title; a new title is selected.
- `graphics.template.list`, then `graphics.template.apply {template, duration?, values?}`.
  Built in: `builtin:title-centered`, `builtin:title-boxed`, `builtin:lower-third-slab`,
  `builtin:lower-third-rule`, `builtin:callout-pointer`, `builtin:callout-tag`,
  `builtin:ticker-crawl`, `builtin:end-credits-roll`, and title cards
  (`builtin:card-stat`, `-headline`, `-statement`).
- Rolling credits: `graphics.setRoll {clip, mode: "roll"}`
- 3D titles: `graphics.template3d {clip, layer, template}`, `graphics.style3d`, `graphics.animate3d`

**Sound**
- `effects.setParam {clip, effect: "volume", param: "level", value}` (dB)
- `clip.audioGain {clips, mode: "normalizeMax", db: -1}`
- `mixer.setStrip {strip: "A1"|"Mix", volumeDb?, muted?, solo?}`
- `essentialSound.setType {clips, type: "dialogue"|"music"|"sfx"|"ambience"}`, then
  `essentialSound.autoMatch {clips}`; `essentialSound.generateDucking {clips}` lowers music under speech.

**Markers and ranges**
- `markers.add {seconds, name, comment?}`
- `markers.markIn {seconds}`, `markers.markOut {seconds}`, `markers.clearInOut`

**Export**
- `export.quick {path?, preset?, wait}`: H.264 matching the sequence unless you name a preset.
- `export.presets.list` gives preset names.
- `file.exportMedia {path, format?, preset?, range?: "entire"|"inOut"|"custom", startSeconds?, endSeconds?, loudnessLufs?, burnCaptions?, wait}`
- `export.sendToLite {openLite?}` queues the sequence in REK Media Converter Lite. The user presses
  Start there.

## 6. Editing from speech

For talk, interview and podcast footage, edit by words instead of by time. These are in the program's
command list; they were **not** run while writing this sheet, so check each result.

1. `transcript.models`. If no model is installed, ask the user before `transcript.downloadModel`.
2. `transcript.generate {items}`, then watch `jobs.list`.
3. `transcript.inspect` / `transcript.search {query}` to find the words. Words are numbered.
4. `rek.transcript.send {from, to, item, mode: "append"}` puts that passage on the timeline.
5. `transcript.extract {from, to}` cuts words out of the sequence. `transcript.removePauses`,
   `transcript.removeFillers` tidy it.
6. Captions: `transcript.createCaptions`, `captions.applyLook {look}`, `captions.export {path}`.
   An existing subtitle file: `captions.import {path}`.

## 7. Finding anything else

- `call("engine.commands")` returns all ~780 commands with `id`, `label`, `params` and `enabled`.
  Search it for a word before assuming the program cannot do something.
- "command `x` is not available right now: ..." tells you what is missing (no sequence open, nothing
  selected, empty clipboard). Most commands that act on a selection accept `clips` instead.
- "unknown command" means the id is wrong. Look it up.
- `call("ui.inspect")` shows the playhead, selection, open dialog and layout.
  `call("ui.elements")` lists clickable controls, and `call("ui.click", {"id": ...})` clicks one.
  Use this only for something that has no command.
- If `dialog` in `ui.inspect` is not null, a window is waiting for an answer. Screenshot it and ask
  the user if the choice matters.

## 8. A good way to work

1. Ask what the video is for, how long it should be, the frame shape (16:9, vertical) and where the
   footage is.
2. Import, read the durations, and agree the order of shots before cutting.
3. Make the rough cut first. Then trim, then transitions, titles, sound and colour.
4. After each block: `sequence.inspect`, export one or two frames and look at them, save.
5. Export, wait for the job to finish, and tell the user where the file is and what to check by
   watching it. A still frame does not show timing or sound.
