# Framing: aspect-ratio bars, the timeline timecode and scene labels

The Framing track is one row on every sequence's Timeline, between the ruler and the tracks. It draws aspect-ratio bars
(a 2.35:1 letterbox on a 16:9 picture, a 1:1 pillarbox, any ratio) over the finished picture, in the Program monitor and,
unless the export switches it off, baked into the exported file. The timeline timecode is a track of its own, the Timecode row
under it, drawn and exported the same way. It replaces a premade bar
picture on a video track: the bars are worked out from the output size, so they are exact at any resolution.

## In the app
- **Row:** `FR` badge and eye (shows or hides the bars), then the controls. A sequence has one bar set at a time.
  - **Switch:** bars on or off.
  - **Aspect ratio drop-down:** 1.33, 1.66, 1.85, 2.00, 2.20, 2.35, 2.39, 2.40, 2.76, 1:1, 4:5, 9:16, or any ratio typed in
    "Other" (`2.35`, `2.35:1`, `16:9`). Picking one replaces the bars. Wider than the frame is bars above and below,
    narrower is bars at the sides. The ratio and colour picked while the bars are off are saved with the project.
  - **Colour drop-down:** eight quick colours, and a picker with opacity for any other.
- **Timecode row:** `TC` badge with an eye of its own (hides the timecode without switching it off; the Framing eye does not
  touch it), a switch that turns it on and off, and a `TC` button that picks it (it counts from the sequence's start timecode),
  turning it on if it was off, as a click picks a clip.
  - The timecode's controls are in Effect Controls (or Properties), laid out as a clip's: **Motion** (Position, Scale,
    Rotation), **Opacity**, **Text** (font, size, fill colour, box, outline and its colour) and **Placement** (top or bottom, left,
    centre or right; centre it in the bar when there is one). Show or hide it with the checkbox at the top. Picking a clip, a
    caption or a transition lets go of it.
  - **Defaults:** the timecode and the scene labels start out as a pair: both at the bottom, the scene label on the left and
    the timecode on the right, in Arial, the same size (40 at 1080 lines) and level with each other. Projects that already
    store their own timecode or scene-track look keep it.
- **Captions:** the Captions tab has Up/down (distance from the edge) and Bars: Free, In (centred in the bar on the
  anchored side) or Above (just above the bar).
- **Export:** the Framing section has "Include framing bars and timecode" (on by default).

Draw order over the picture: bars, timecode, scene labels, captions.

**Nested sequences.** A sequence nested in another shows its own framing as part of its picture: its bars and timecode
(counting the inner sequence's time) are drawn inside the nest clip, move and scale with it, and the outer sequence's own
framing, if switched on, goes over the top as well. Nothing is copied between the two. The inner sequence's Framing eye hides
its bars in every nest, and its Timecode eye hides its timecode. The export option "Include framing bars and timecode" governs the exported sequence's own framing only;
a nest's framing is its picture, like a nest's captions.

## Scene labels
Every sequence has a Scene row on the Timeline, under the Timecode row (badge `SC`), for naming stretches of the sequence
("Scene 3 - Kitchen"). It is always there; its track in the project is made when the first label is added.
- **Add:** right-click the Scene row ▸ Add Scene Label. The label goes in at the playhead, 5 seconds long (cut short at the next
  label), named "Scene 1", "Scene 2"… and is selected. It cannot start inside another label.
- **Edit:** the selected label is edited in the pane that holds Effect Controls (the left-hand pane of the Edit workspace, when no
  clip is selected): its name, In and Out timecodes, Duration, and a Delete button. Drag a label's body to move it and its ends
  to trim it, as with captions.
- **Delete:** right-click a label ▸ Delete Scene Label, or the Delete button in the editor.
- **Look, per label:** the editor has the same sections as the timecode, for the selected label alone: **Motion** (Position, Scale,
  Rotation), **Opacity**, **Text** (font, size, fill, box, outline) and **Placement** (Position top / middle / bottom, Align left /
  centre / right, Up/down and Bars Free / In / Above). Position is where the middle of the label is on the frame, in pixels; Scale,
  Rotation and Opacity work about that middle. A small arrow at the right of Motion and Opacity puts them back. Only what is changed differs from the
  scene track's style, which the Captions tab's style strip also sets for a scene track picked in its track list. The default puts
  each name at the left of the bottom bar (at the bottom of the picture when there is no bar) with an outline and no box, in the
  timecode's font and size.
- **Drawn:** over the picture, after the bars and the timecode and before the captions. They follow the track's eye and the
  export option "Include framing bars and timecode" (captions stay under "Burn in captions"). A nested sequence's labels show
  through in the sequence it is nested in, like its bars and timecode.
- **Not captions:** they are left out of caption files and Export Captions, are not counted as caption tracks, and never make the
  sequence longer.

Commands: `scenes.add {text?, time?, seconds?, durationSeconds=5}` (Sequence ▸ Captions ▸ Add Scene Label at Playhead); then the
`captions.*` set with `caption` naming the label (`captions.setText`, `captions.setTimes`, `captions.move`, `captions.trim`,
`captions.setCaptionStyle {caption?, font?, size?, color?, background?, backgroundColor?, align?, anchor?, framing?, margin?, outline?,
outlineColor?, offset? [across, down as fractions of the frame], scale? %, rotation? degrees, opacity? %, reset?}`, where `null` for a setting goes back to the track's),
`captions.delete`). The track's `role` is `sceneLabels` in `captions.list`.

## Commands
`framing.setBar {enabled?, ratio | preset?, color?}`, `framing.setVisible {visible?}` (the Framing track's eye; no parameter toggles),
`framing.setTimecode {enabled?, visible? (the Timecode track's eye), position?, insideBars?, size?, color?, background?, font?, outline?, outlineColor?, offset? [across, down as
fractions of the frame, from where `position` puts it], scale? %, rotation? degrees, opacity? %, resetMotion?}` (picking a `position` also clears
the offset), `framing.inspect`.
`captions.setStyle {framing: free | insideBars | aboveBars, margin}`. `file.exportMedia {burnFraming}`.

## Where it lives
`crates/project/src/framing.rs` (data), `crates/render/src/framing.rs` (drawing, one `picture_overlays` step shared by the
CPU render, the GPU plan and the monitor), `crates/captions/src/burn.rs` (`track_overlay_framed`),
`crates/engine/src/framing.rs` (commands), `crates/ui-egui/src/panels/timeline_framing.rs` (the row).
Tested through a real H.264 export on the GPU path: bars, timecode and captions found at the expected rows.
