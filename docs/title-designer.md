# Legacy Title Designer

A title is a graphic clip on the Timeline. The designer (Graphics and Titles ▸ Legacy Title Designer…, or a double-click on a
title on the Timeline) is the only place its text and shapes are edited. On the Timeline, in Effect Controls and on the Program
monitor a title is one layer like any other: it moves, scales, fades and takes effects as a whole, and none of that changes how the
objects are laid out inside it. The designer shows the title as laid out, not as moved on the Timeline.

## Layout (after Premiere's Legacy Titler)
- **Top:** Title type (Still, Roll, Crawl left, Crawl right) and New from template, and below them the title's name with Save to project
  (Rename once it is in the Project panel).
- **Left:** the tools (Select, Text, Vertical, Rectangle, Ellipse, Pen), Safe margins, + Text, + Box, then Premiere's three groups:
  **Align** (left, top, horizontal centers, vertical centers, right, bottom), **Center** (horizontally, vertically in the picture)
  and **Distribute** (left, top, horizontal centers, vertical centers, right, bottom edges, and equal horizontal and vertical gaps).
  Align works on the picked objects (one object lines up with the picture), Distribute needs three. Shift-click adds to the picked
  objects.
- **Right:** Legacy Title Properties for the picked object: Transform (Opacity, X and Y Position, Width, Height, Rotation),
  Properties (Text, Font Family, Font Style, Font Size, Leading, Kerning, Tracking, Baseline Shift, Slant, Capitals, Underline,
  Alignment; for a shape: Shape, Corner Radius, Sides), Fill, Strokes (Inner and Outer, Add and Delete), Shadow, Background.
  Premiere's Aspect, Distort, Sheen, Texture, Small Caps Size and Repeat have no counterpart yet. Shadow Size is the blur.
- **Bottom:** Title styles.

## Objects on the picture
Click picks an object, Shift-click adds, a double-click edits its text. Deleting, duplicating and stacking are done on the picture:
- **Delete** (or Backspace) removes the picked object, **Ctrl+D** duplicates it (the copy sits just above, a little down and right).
- **Ctrl+]** and **Ctrl+[** move it forward and back, with Shift to the front and the back.
- **Right-click** an object: Duplicate, Delete, Select (First Object Above, Next Object Above, Next Object Below, Last Object
  Below), Arrange (Bring to Front, Bring Forward, Send Backward, Send to Back), Position (Horizontal Center, Vertical Center, Lower
  Third: the bottom edge on the bottom of the title-safe margin).

## Commands
`graphics.duplicateLayer`, `graphics.distribute {axis, by: start|center|end|space}`, `graphics.align {align: …|lowerThird, to}`,
`graphics.arrangeLayer`, `graphics.deleteLayer`, `graphics.selectLayer`. Automation ids: `titler.align.*`, `titler.center.*`,
`titler.distribute.*`, `titler.menu.*`, `titler.text`, `titler.picture`, and `program.layer.<clip>.<layer>` for the objects.

## Opening it, and the eye
- Graphics and Titles ▸ Legacy Title Designer…, a double-click on a title on the Timeline, or a double-click on a title in the
  Project panel. A title in the Project panel is edited through a clip of it: the one under the playhead (else the first), and one
  is placed at the playhead when the sequence has none.
- The **eye** in the corner of the designer's picture hides the Timeline's picture behind the title (and the bars, timecode,
  scene labels and captions): the title alone on the transparency grid. Shut the eye again to see it over the film.
