use eframe::egui::{Context, Event, PointerButton, RawInput, TouchPhase};

use crate::Editor;

#[derive(Default)]
pub(crate) struct CanvasPointer {
    pending: Vec<Event>,
}

impl CanvasPointer {
    pub(crate) fn receive(&mut self, ctx: &Context, input: &mut RawInput) {
        let replaying_release = matches!(
            self.pending.first(),
            Some(Event::PointerButton { pressed: false, .. })
        );
        if !self.pending.is_empty() {
            self.pending.append(&mut input.events);
            std::mem::swap(&mut self.pending, &mut input.events);
        }

        if !input.focused
            || input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::WindowFocused(false)
                        | Event::Touch {
                            phase: TouchPhase::Cancel,
                            ..
                        }
                )
            })
        {
            return;
        }

        let boundary = if replaying_release {
            // Keep the touch cleanup with its release. A following press,
            // move, or shortcut must not change an unfinished gesture.
            input
                .events
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(index, event)| {
                    (!matches!(
                        event,
                        Event::PointerGone
                            | Event::Touch {
                                phase: TouchPhase::End,
                                ..
                            }
                    ))
                    .then_some(index)
                })
        } else {
            split_quick_drag(ctx, &mut input.events)
        };
        if let Some(index) = boundary {
            self.pending = input.events.split_off(index);
            ctx.request_repaint();
        }
    }
}

fn pointer_boundary(events: &[Event]) -> Option<usize> {
    events
        .iter()
        .position(|event| matches!(event, Event::PointerButton { .. } | Event::PointerGone))
}

fn split_quick_drag(ctx: &Context, events: &mut Vec<Event>) -> Option<usize> {
    let index = pointer_boundary(events)?;
    let Event::PointerButton {
        button: button @ (PointerButton::Primary | PointerButton::Middle),
        pos,
        pressed,
        ..
    } = events[index]
    else {
        return None;
    };
    if ctx.dragged_id().is_some() {
        return None;
    }
    let (origin, motion_start, release) = if pressed {
        if ctx.input(|input| input.pointer.any_down()) {
            return None;
        }
        let after_press = index + 1;
        let release = after_press + pointer_boundary(&events[after_press..])?;
        (pos, after_press, release)
    } else {
        if !Editor::canvas_has_pointer_capture(ctx) {
            return None;
        }
        let origin = ctx.input(|input| {
            input
                .pointer
                .press_origin()
                .filter(|_| input.pointer.button_down(button))
        })?;
        (origin, 0, index)
    };
    let Event::PointerButton {
        pos: end,
        button: released,
        pressed: false,
        ..
    } = events[release]
    else {
        return None;
    };
    if released != button {
        return None;
    }

    let max_click_dist = ctx.options(|options| options.input_options.max_click_dist);
    let travel = &events[motion_start..release];
    if travel.iter().any(
        |event| matches!(event, Event::PointerMoved(pos) if origin.distance(*pos) > max_click_dist),
    ) {
        // Hit-test the press before motion, then allow a frame for the canvas
        // to start the drag before egui processes its release.
        return if pressed {
            travel
                .iter()
                .position(|event| matches!(event, Event::PointerMoved(_)))
                .map(|offset| motion_start + offset)
        } else {
            Some(release)
        };
    }

    if origin.distance(end) > max_click_dist {
        // The release may be the first sample beyond the click threshold.
        // Feed its position while the button is still held so egui can drag.
        events.insert(release, Event::PointerMoved(end));
        return Some(if pressed { release } else { release + 1 });
    }
    None
}
