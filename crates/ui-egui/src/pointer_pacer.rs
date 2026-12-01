//! Gives egui a press, the moves that follow it and the release in frames of their own.
//!
//! The events of a frame happened, to egui, all at once. A press that comes with a quick move in the same frame belongs to the
//! widget under the pointer where the frame *ended*, not to the one that was pressed (the item a drag was to carry away is not
//! even looked at), and a drag decided in the frame its button comes up is no drag at all (egui: "a press-release in the same
//! frame is NOT considered a drag"). A frame that takes long enough (a busy project, a decode, a repaint of the whole window)
//! holds a whole quick gesture, and then a clip dragged from the Project panel to the Timeline is lost: it takes a second try,
//! and a third. Scripted input is already given one event per frame for this reason; this does the same for the mouse, and only
//! where it matters, so everything else keeps the frame its events came in:
//!
//! - after the press of the primary button, the rest of the frame's events wait for the next frame;
//! - a release that follows the moves which first carried the pointer away from where it was pressed waits one more frame, so
//!   the drag has been seen before the button comes up.

use std::collections::VecDeque;

use egui::{Event, PointerButton, Pos2};

/// How far (points) the pointer must have gone from where the button went down for the movement to be a drag.
const APART: f32 = 4.0;

/// The events held back for a later frame, and where the primary button went down.
#[derive(Default)]
pub struct PointerPacer {
    waiting: VecDeque<Event>,
    /// The primary button is down: where it went down.
    pressed_at: Option<Pos2>,
    /// An earlier frame moved the pointer away from `pressed_at`.
    carried_away: bool,
}

fn primary(e: &Event, down: bool) -> Option<Pos2> {
    match e {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } if *pressed == down => Some(*pos),
        _ => None,
    }
}

impl PointerPacer {
    /// Whether events are being held for a later frame (which has to be drawn for them to be given).
    pub fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Replaces the events of a frame with the ones egui is to see now; the rest come in the frames after it, before anything newer.
    pub fn pace(&mut self, events: &mut Vec<Event>) {
        let mut all = std::mem::take(&mut self.waiting);
        all.extend(events.drain(..));
        let mut out: Vec<Event> = Vec::with_capacity(all.len());
        // the pointer was carried away from the press in this frame (the release has to wait for the next one)
        let mut carried_now = false;
        while let Some(e) = all.pop_front() {
            if let Some(at) = primary(&e, true) {
                out.push(e);
                self.pressed_at = Some(at);
                self.carried_away = false;
                break;
            }
            if primary(&e, false).is_some() {
                if self.pressed_at.is_some() && carried_now {
                    all.push_front(e);
                    break;
                }
                self.pressed_at = None;
                self.carried_away = false;
                carried_now = false;
                out.push(e);
                continue;
            }
            if let (Event::PointerMoved(p), Some(at), false) = (&e, self.pressed_at, self.carried_away) {
                carried_now |= at.distance(*p) > APART;
            }
            out.push(e);
        }
        if carried_now {
            self.carried_away = true;
        }
        self.waiting = all;
        *events = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, pos2};

    fn button(x: f32, pressed: bool) -> Event {
        Event::PointerButton { pos: pos2(x, 0.0), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    fn moved(x: f32) -> Event {
        Event::PointerMoved(pos2(x, 0.0))
    }

    /// The frames a gesture arrives in, as the pacer hands them on (more frames are asked for while events are held).
    fn frames(pacer: &mut PointerPacer, arriving: Vec<Vec<Event>>) -> Vec<Vec<Event>> {
        let mut given = Vec::new();
        for mut frame in arriving {
            pacer.pace(&mut frame);
            given.push(frame);
        }
        while pacer.waiting() {
            let mut frame = Vec::new();
            pacer.pace(&mut frame);
            given.push(frame);
        }
        given
    }

    /// The press, the drag's moves and the release in one frame: three frames, in order, nothing lost.
    #[test]
    fn a_whole_gesture_in_one_frame_is_given_press_then_moves_then_release() {
        let mut p = PointerPacer::default();
        let gesture = vec![moved(10.0), button(10.0, true), moved(60.0), moved(300.0), button(300.0, false)];
        let given = frames(&mut p, vec![gesture.clone()]);
        assert_eq!(given.len(), 3, "{given:?}");
        assert_eq!(given[0], vec![moved(10.0), button(10.0, true)]);
        assert_eq!(given[1], vec![moved(60.0), moved(300.0)]);
        assert_eq!(given[2], vec![button(300.0, false)]);
        assert_eq!(given.concat(), gesture);
    }

    /// Moves and the release that arrive together once the press has been given: the release waits a frame.
    #[test]
    fn the_moves_that_start_a_drag_are_given_before_its_release() {
        let mut p = PointerPacer::default();
        let given = frames(&mut p, vec![vec![button(10.0, true)], vec![moved(200.0), button(200.0, false)]]);
        assert_eq!(given, vec![vec![button(10.0, true)], vec![moved(200.0)], vec![button(200.0, false)]]);
    }

    /// A drag that an earlier frame already began is let go in the frame the release comes in; so is a click, and so is anything
    /// that is not the primary button.
    #[test]
    fn nothing_else_is_held_back() {
        let mut p = PointerPacer::default();
        let given = frames(&mut p, vec![vec![button(10.0, true)], vec![moved(200.0)], vec![moved(250.0), button(250.0, false)]]);
        assert_eq!(given.len(), 3, "{given:?}");
        assert_eq!(given[2], vec![moved(250.0), button(250.0, false)]);
        // a click: press, a tiny wobble and release
        let given = frames(&mut p, vec![vec![button(10.0, true)], vec![moved(12.0), button(12.0, false)]]);
        assert_eq!(given, vec![vec![button(10.0, true)], vec![moved(12.0), button(12.0, false)]]);
        // plain pointer movement and other buttons pass through at once
        let other = Event::PointerButton { pos: pos2(5.0, 0.0), button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE };
        let frame = vec![moved(1.0), moved(900.0), other, moved(5.0)];
        let given = frames(&mut p, vec![frame.clone()]);
        assert_eq!(given, vec![frame]);
        assert!(!p.waiting());
    }

    /// Events that are not the pointer's keep their place in the order.
    #[test]
    fn other_events_stay_in_order() {
        let mut p = PointerPacer::default();
        let key = Event::Text("a".into());
        let given = frames(&mut p, vec![vec![button(1.0, true), key.clone(), moved(90.0), button(90.0, false)]]);
        assert_eq!(given.concat(), vec![button(1.0, true), key, moved(90.0), button(90.0, false)]);
        assert_eq!(given.len(), 3);
    }
}
