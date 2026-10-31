# Framing: aspect-ratio bars, the timeline timecode and scene labels

The Framing track is one row on every sequence's Timeline, between the ruler and the tracks. It draws aspect-ratio bars
(a 2.35:1 letterbox on a 16:9 picture, a 1:1 pillarbox, any ratio) and the timeline timecode over the finished picture,
in the Program monitor and, unless the export switches it off, baked into the exported file. It replaces a premade bar
picture on a video track: the bars are worked out from the output size, so they are exact at any resolution.

## In the app
- **Row:** `FR` badge and eye (shows or hides the whole track), then the controls. A sequence has one bar set at a time.
  - **Switch:** bars on or off.
  - **Aspect ratio drop-down:** 1.33, 1.66, 1.85, 2.00, 2.20, 2.35, 2.39, 2.40, 2.76, 1:1, 4:5, 9:16, or any ratio typed in
    "Other" (`2.35`, `2.35:1`, `16:9`). Picking one replaces the bars. Wider than the frame is bars above and below,
    narrower is bars at the sides. The ratio and colour picked while the bars are off are saved with the project.
  - **Colour drop-down:** eight quick colours, and a picker with opacity for any other.
  - **TC:** the timeline timecode (it counts from the sequence's start timecode): show it, six positions (top or
    bottom, left, centre or right), centre it in the bar when there is one, size, colour, dark box.
- **Captions:** the Captions tab has Up/down (distance from the edge) and Bars: Free, In (centred in the bar on the
  anchored side) or Above (just above the bar).
- **Export:** the Framing section has "Include framing bars and timecode" (on by default).

Draw order over the picture: bars, timecode, scene labels, captions.

**Nested sequences.** A sequence nested in another shows its own framing as part of its picture: its bars and timecode
(counting the inner sequence's time) are drawn inside the nest clip, move and scale with it, and the outer sequence's own
framing, if switched on, goes over the top as well. Nothing is copied between the two. The inner sequence's eye hides its
framing in every nest. The export option "Include framing bars and timecode" governs the exported sequence's own framing only;
a nest's framing is its picture, like a nest's captions.

## Scene labels
A scene label track names stretches of the sequence ("Scene 3 - Kitchen"). It is a caption track with the Scene labels
role, so it is edited like captions (the Text panel's Captions tab, the Timeline's caption lanes, move, trim, split,
copy) and styled like them (font, size, colour, box, outline, up/down, Bars Free / In / Above).
- **Add one:** Sequence ▸ Captions ▸ Add Scene Label Track, or the track picker in the Captions tab ▸ New scene label
  track. A sequence can have several; each shows in an amber lane.
- **Place names:** at the playhead with the Captions tab's + button, then trim the block's ends on the Timeline. Names can
  differ along the sequence, with gaps between them.
- **Where they are drawn:** over the picture and the bars, after the bars and the timecode and before the captions.
  The default style puts them in the middle of the top bar (above the picture when there is no bar) with an outline and no
  box. Change Bars to "Above" to sit on the picture's top edge, or "Free" to place them anywhere on the frame.
- **With the framing:** they follow the track's eye on its own lane and the export
  option "Include framing bars and timecode" (captions stay under "Burn in captions"). A nested sequence's labels show
  through in the sequence it is nested in, like its bars and timecode.
- **Not captions:** they are left out of caption files and of Export Captions, and they never make the sequence longer.

Commands: `captions.newSceneTrack {name?}`, then `captions.add {track, text, seconds, durationSeconds}` and the rest of the
`captions.*` set with `track` naming the scene track; the track's `role` is `sceneLabels`.

## Commands
`framing.setBar {enabled?, ratio | preset?, color?}`, `framing.setVisible {visible?}` (no parameter toggles),
`framing.setTimecode {enabled?, position?, insideBars?, size?, color?, background?}`, `framing.inspect`.
`captions.setStyle {framing: free | insideBars | aboveBars, margin}`. `file.exportMedia {burnFraming}`.

## Where it lives
`crates/project/src/framing.rs` (data), `crates/render/src/framing.rs` (drawing, one `picture_overlays` step shared by the
CPU render, the GPU plan and the monitor), `crates/captions/src/burn.rs` (`track_overlay_framed`),
`crates/engine/src/framing.rs` (commands), `crates/ui-egui/src/panels/timeline_framing.rs` (the row).
Tested through a real H.264 export on the GPU path: bars, timecode and captions found at the expected rows.
