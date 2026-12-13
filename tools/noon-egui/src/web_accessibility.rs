use std::{cell::RefCell, collections::HashMap, rc::Rc};

use eframe::egui::{
    self,
    accesskit::{Action, ActionData, ActionRequest, NodeId, Role, Toggled, TreeId, TreeUpdate},
};
use wasm_bindgen::prelude::*;
use web_sys::{
    Document, Event, HtmlButtonElement, HtmlCanvasElement, HtmlElement, HtmlInputElement,
    KeyboardEvent,
};

use crate::editor::{file_shortcut, Editor};

#[derive(Clone, Debug, PartialEq)]
struct Control {
    id: NodeId,
    name: String,
    shortcut: Option<String>,
    description: Option<String>,
    checked: Option<Toggled>,
    range: Option<[f64; 3]>,
    role: Role,
    disabled: bool,
}

impl Control {
    fn action(&self) -> Action {
        if text_input(self.role) {
            Action::Focus
        } else {
            Action::Click
        }
    }

    fn publish(&self, button: &HtmlButtonElement) -> Result<(), JsValue> {
        button.set_text_content(Some(&self.name));
        button.set_disabled(self.disabled);
        let role = match self.role {
            Role::CheckBox => Some("checkbox"),
            Role::RadioButton => Some("radio"),
            Role::Slider => Some("slider"),
            _ => None,
        };
        set_attribute(button, "role", role)?;
        // A slider's descendants are presentational in browser accessibility trees.
        set_attribute(
            button,
            "aria-label",
            (self.role == Role::Slider).then_some(self.name.as_str()),
        )?;
        let checked = self.checked.map(|checked| match checked {
            Toggled::True => "true",
            Toggled::False => "false",
            Toggled::Mixed => "mixed",
        });
        set_attribute(button, "aria-checked", role.and(checked))?;
        set_attribute(
            button,
            "aria-pressed",
            if role.is_none() { checked } else { None },
        )?;
        set_attribute(button, "aria-keyshortcuts", self.shortcut.as_deref())?;
        set_attribute(button, "aria-description", self.description.as_deref())?;
        for (attribute, index) in [
            ("aria-valuemin", 0),
            ("aria-valuemax", 1),
            ("aria-valuenow", 2),
        ] {
            let value = self.range.map(|range| range[index].to_string());
            set_attribute(button, attribute, value.as_deref())?;
        }
        set_attribute(
            button,
            "data-edit",
            (self.action() == Action::Focus).then_some(""),
        )?;
        Ok(())
    }
}

fn text_input(role: Role) -> bool {
    matches!(role, Role::TextInput | Role::MultilineTextInput)
}

fn set_attribute(
    element: &HtmlButtonElement,
    name: &str,
    value: Option<&str>,
) -> Result<(), JsValue> {
    if let Some(value) = value {
        element.set_attribute(name, value)
    } else {
        element.remove_attribute(name)
    }
}

fn controls(update: &TreeUpdate, root: NodeId) -> Vec<Control> {
    let nodes: HashMap<_, _> = update.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let mut pending = vec![root];
    let mut result = vec![];
    while let Some(id) = pending.pop() {
        let Some(node) = nodes.get(&id).filter(|node| !node.is_hidden()) else {
            continue;
        };
        pending.extend(node.children().iter().rev().copied());
        // Labels remain available through labelled_by without becoming tab stops.
        let actionable = match node.role() {
            Role::Button | Role::CheckBox | Role::ComboBox | Role::RadioButton => {
                node.supports_action(Action::Click)
            }
            role if text_input(role) => !node.is_read_only() && node.supports_action(Action::Focus),
            Role::Slider => node.supports_action(Action::SetValue),
            _ => false,
        };
        if !actionable {
            continue;
        }
        let label = node
            .label()
            .or_else(|| {
                node.labelled_by()
                    .iter()
                    .find_map(|label| nodes.get(label).and_then(|node| node.value()))
            })
            .or_else(|| node.placeholder())
            .or_else(|| node.value());
        let Some(name) = label.filter(|label| !label.is_empty()) else {
            continue;
        };
        result.push(Control {
            id,
            name: if text_input(node.role()) {
                format!("Edit {name}")
            } else {
                name.to_owned()
            },
            shortcut: node.keyboard_shortcut().map(str::to_owned),
            description: if text_input(node.role()) || node.role() == Role::ComboBox {
                node.value().map(str::to_owned)
            } else {
                node.description().map(str::to_owned)
            },
            checked: node.toggled(),
            range: node
                .min_numeric_value()
                .zip(node.max_numeric_value())
                .zip(node.numeric_value())
                .map(|((min, max), current)| [min, max, current]),
            role: node.role(),
            disabled: node.is_disabled(),
        });
    }
    result
}

const INPUT_EVENTS: [&str; 4] = ["focusin", "click", "keydown", "keyup"];

fn action_request(id: NodeId, action: Action) -> egui::Event {
    egui::Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: id,
        data: None,
    })
}

fn slider_key(
    id: NodeId,
    control: &HtmlButtonElement,
    event: &KeyboardEvent,
) -> Option<egui::Event> {
    if control.get_attribute("role").as_deref() != Some("slider")
        || event.alt_key()
        || event.ctrl_key()
        || event.meta_key()
        || event.shift_key()
    {
        return None;
    }
    let (action, data) = match event.key().as_str() {
        "ArrowLeft" | "ArrowDown" => (Action::Decrement, None),
        "ArrowRight" | "ArrowUp" => (Action::Increment, None),
        key @ ("Home" | "End") => {
            let bound = if key == "Home" {
                "aria-valuemin"
            } else {
                "aria-valuemax"
            };
            let value = control.get_attribute(bound)?.parse().ok()?;
            (Action::SetValue, Some(ActionData::NumericValue(value)))
        }
        _ => return None,
    };
    event.prevent_default();
    event.stop_propagation();
    Some(egui::Event::AccessKitActionRequest(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: id,
        data,
    }))
}

fn focus_controls(region: &HtmlElement, from: Option<&HtmlButtonElement>, key: &KeyboardEvent) {
    if key.key() != "Tab" || key.alt_key() || key.ctrl_key() || key.meta_key() {
        return;
    }
    let reverse = key.shift_key();
    let mut next = match (from, reverse) {
        (Some(button), true) => button.previous_element_sibling(),
        (Some(button), false) => button.next_element_sibling(),
        (None, true) => region.last_element_child(),
        (None, false) => region.first_element_child(),
    };
    while let Some(element) = next {
        if let Some(button) = element.dyn_ref::<HtmlButtonElement>() {
            if !button.disabled() && button.focus().is_ok() {
                key.prevent_default();
                key.stop_propagation();
                return;
            }
        }
        next = if reverse {
            element.previous_element_sibling()
        } else {
            element.next_element_sibling()
        };
    }
    if from.is_some() && region.has_attribute("aria-modal") {
        focus_controls(region, None, key);
    }
}

fn control_key(
    button: &HtmlButtonElement,
    event: &KeyboardEvent,
    pressed: bool,
) -> Option<egui::Event> {
    let modifiers = egui::Modifiers {
        alt: event.alt_key(),
        ctrl: event.ctrl_key(),
        shift: event.shift_key(),
        mac_cmd: event.meta_key(),
        command: event.ctrl_key() || event.meta_key(),
    };
    let key = match event.key().as_str() {
        "Escape" if modifiers == egui::Modifiers::NONE => egui::Key::Escape,
        "z" | "Z" if modifiers.command && !modifiers.alt => egui::Key::Z,
        "d" | "D" if modifiers == egui::Modifiers::SHIFT => egui::Key::D,
        "ArrowLeft" if modifiers == egui::Modifiers::NONE => egui::Key::ArrowLeft,
        "ArrowRight" if modifiers == egui::Modifiers::NONE => egui::Key::ArrowRight,
        "ArrowUp" if modifiers == egui::Modifiers::NONE => egui::Key::ArrowUp,
        "ArrowDown" if modifiers == egui::Modifiers::NONE => egui::Key::ArrowDown,
        " " if modifiers == egui::Modifiers::NONE
            && button.get_attribute("role").as_deref() == Some("slider")
            && button.get_attribute("aria-keyshortcuts").as_deref() == Some("Space") =>
        {
            egui::Key::Space
        }
        key @ ("Home" | "End" | "Delete" | "Backspace")
            if modifiers == egui::Modifiers::NONE
                && button
                    .get_attribute("aria-keyshortcuts")
                    .is_some_and(|shortcuts| {
                        shortcuts
                            .split_ascii_whitespace()
                            .any(|shortcut| shortcut == key)
                    }) =>
        {
            egui::Key::from_name(key)?
        }
        key => file_shortcut(egui::Key::from_name(key)?, modifiers)?.logical_key,
    };
    event.prevent_default();
    event.stop_propagation();
    Some(egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: event.repeat(),
        modifiers,
    })
}

pub(crate) struct CanvasAccessibility {
    canvas: HtmlCanvasElement,
    document: Document,
    region: HtmlElement,
    rendered: Vec<(Control, HtmlButtonElement)>,
    events: Rc<RefCell<Vec<egui::Event>>>,
    listener: Closure<dyn Fn(Event)>,
}

impl CanvasAccessibility {
    pub(crate) fn new(canvas: HtmlCanvasElement, ctx: egui::Context) -> Result<Self, JsValue> {
        let document = canvas
            .owner_document()
            .ok_or("Sketch canvas has no owner document")?;
        // Canvas fallback children are exposed to assistive technology while
        // the same editor continues to paint the visible controls on the canvas.
        let region: HtmlElement = document.create_element("div")?.dyn_into()?;
        region.set_attribute("role", "group")?;
        region.set_attribute("aria-label", "Noon Sketch controls")?;
        canvas.append_child(&region)?;

        ctx.enable_accesskit();
        let events = Rc::new(RefCell::new(Vec::new()));
        let listener = {
            let canvas = canvas.clone();
            let region = region.clone();
            let events = events.clone();
            Closure::<dyn Fn(Event)>::new(move |event: Event| {
                let Some(target) = event.target() else {
                    return;
                };
                if target.dyn_ref::<HtmlCanvasElement>() == Some(&canvas) {
                    if event.type_() == "keydown" {
                        if let Some(key) = event.dyn_ref::<KeyboardEvent>() {
                            focus_controls(&region, None, key);
                        }
                    }
                    return;
                }
                let Some(button) = target.dyn_ref::<HtmlButtonElement>() else {
                    return;
                };
                let Some(id) = button
                    .get_attribute("data-node")
                    .and_then(|id| id.parse::<u64>().ok())
                else {
                    return;
                };
                let input = match event.type_().as_str() {
                    "focusin" => action_request(NodeId(id), Action::Focus),
                    "click" if button.has_attribute("data-edit") => {
                        // Give the existing eframe text agent browser focus
                        // for typing, composition and clipboard input.
                        let _ = canvas.focus();
                        action_request(NodeId(id), Action::Focus)
                    }
                    "click" if button.get_attribute("role").as_deref() == Some("slider") => {
                        action_request(NodeId(id), Action::Focus)
                    }
                    "click" => {
                        let name = button.text_content();
                        if crate::document::LabelKind::ALL
                            .iter()
                            .any(|kind| Some(kind.edit_action()) == name.as_deref())
                        {
                            // Give eframe focus before it opens the text agent.
                            let _ = canvas.focus();
                        }
                        action_request(NodeId(id), Action::Click)
                    }
                    kind => {
                        let Some(key) = event.dyn_ref::<KeyboardEvent>() else {
                            return;
                        };
                        if key.key() == "Tab" && kind == "keydown" {
                            focus_controls(&region, Some(button), key);
                        }
                        let pressed = kind == "keydown";
                        let sample = pressed
                            .then(|| slider_key(NodeId(id), button, key))
                            .flatten();
                        let Some(input) = sample.or_else(|| control_key(button, key, pressed))
                        else {
                            return;
                        };
                        input
                    }
                };
                events.borrow_mut().push(input);
                ctx.request_repaint();
            })
        };
        for event in INPUT_EVENTS {
            canvas.add_event_listener_with_callback_and_bool(
                event,
                listener.as_ref().unchecked_ref(),
                true,
            )?;
        }
        Ok(Self {
            canvas,
            document,
            region,
            rendered: Vec::new(),
            events,
            listener,
        })
    }

    fn active_button(&self) -> Option<HtmlButtonElement> {
        self.document
            .active_element()
            .filter(|element| self.region.contains(Some(element)))
            .and_then(|element| element.dyn_into().ok())
    }

    pub(crate) fn receive(&self, input: &mut egui::RawInput) {
        let editor_focused = self.document.active_element().is_some_and(|element| {
            element.dyn_ref::<HtmlCanvasElement>() == Some(&self.canvas)
                || self.region.contains(Some(&element))
        });
        if editor_focused && self.document.has_focus().unwrap_or(false) {
            // The canvas and its controls share one editor focus boundary.
            input.focused = true;
            input
                .events
                .retain(|event| !matches!(event, egui::Event::WindowFocused(false)));
        }
        input.events.append(&mut self.events.borrow_mut());
    }

    pub(crate) fn update(&mut self, update: &TreeUpdate) -> Result<(), JsValue> {
        // egui supplies a complete snapshot on each pass. Stay out of the DOM
        // when pointer movement leaves the named controls unchanged.
        let Some(tree) = &update.tree else {
            return Ok(());
        };
        let modal = update
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Dialog && node.is_modal() && !node.is_hidden());
        let label = modal
            .and_then(|(_, node)| node.label())
            .unwrap_or("Noon Sketch controls");
        let changed_region = self.region.get_attribute("aria-label").as_deref() != Some(label);
        if changed_region {
            self.region.set_attribute("aria-label", label)?;
            if modal.is_some() {
                self.region.set_attribute("role", "dialog")?;
                self.region.set_attribute("aria-modal", "true")?;
            } else {
                self.region.set_attribute("role", "group")?;
                self.region.remove_attribute("aria-modal")?;
            }
        }
        let next = controls(update, modal.map_or(tree.root, |(id, _)| *id));
        if self.rendered.iter().map(|(control, _)| control).eq(&next) {
            return Ok(());
        }
        let focused = self.active_button();
        let mut previous: HashMap<_, _> = self
            .rendered
            .drain(..)
            .map(|(control, button)| (control.id, (control, button)))
            .collect();
        let mut sibling = self.region.first_element_child();
        for control in next {
            let button = if let Some((old, button)) = previous.remove(&control.id) {
                if old != control {
                    control.publish(&button)?;
                }
                button
            } else {
                let button: HtmlButtonElement =
                    self.document.create_element("button")?.dyn_into()?;
                button.set_type("button");
                button.set_attribute("data-node", &control.id.0.to_string())?;
                control.publish(&button)?;
                button
            };
            if sibling.as_ref() != Some(button.as_ref()) {
                self.region
                    .insert_before(&button, sibling.as_ref().map(AsRef::as_ref))?;
            }
            sibling = button.next_element_sibling();
            self.rendered.push((control, button));
        }
        for (_, button) in previous.into_values() {
            button.remove();
        }
        if let Some(focused) = focused {
            if self.region.contains(Some(&focused)) && !focused.disabled() {
                if self.active_button().as_ref() != Some(&focused) {
                    focused.focus()?;
                }
            } else {
                self.focus_after_output(self.canvas.clone().unchecked_into(), None);
            }
        }
        if changed_region && modal.is_some() {
            if let Some((_, button)) = self.rendered.iter().find(|(control, _)| !control.disabled) {
                self.focus_after_output(button.clone().unchecked_into(), self.active_button());
            }
        }
        Ok(())
    }

    fn enabled_control(&self, id: NodeId) -> Option<&(Control, HtmlButtonElement)> {
        self.rendered
            .iter()
            .find(|(control, _)| control.id == id && !control.disabled)
    }

    pub(crate) fn follow_focus_from_text_agent(&self, id: NodeId) {
        // eframe inserts its text agent directly after the canvas.
        let text_agent_focused = self.canvas.next_element_sibling().is_some_and(|element| {
            element.is_instance_of::<HtmlInputElement>()
                && self.document.active_element().as_ref() == Some(&element)
        });
        if !text_agent_focused {
            return;
        }
        let Some((control, button)) = self.enabled_control(id) else {
            return;
        };
        if !text_input(control.role) {
            self.focus_after_output(button.clone().unchecked_into(), None);
        }
    }

    pub(crate) fn apply_focus_request(&self, ctx: &egui::Context) -> bool {
        let Some(id) = ctx.data_mut(|data| {
            data.remove_temp::<Option<egui::Id>>(focus_request_id())
                .flatten()
        }) else {
            return false;
        };
        let from = self.active_button();
        let target = if id == Editor::canvas_id() {
            self.canvas.clone().unchecked_into()
        } else {
            let Some((_, button)) = self.enabled_control(id.accesskit_id()) else {
                return false;
            };
            button.clone().unchecked_into()
        };
        self.focus_after_output(target, from);
        true
    }

    fn focus_after_output(&self, target: HtmlElement, from: Option<HtmlButtonElement>) {
        let Some(window) = self.document.default_view() else {
            return;
        };
        let (canvas, document) = (self.canvas.clone(), self.document.clone());
        // Wait until eframe has released the runner before dispatching focus.
        let focus = Closure::once_into_js(move || {
            if target.is_connected()
                && document.active_element().is_none_or(|element| {
                    element.tag_name() == "BODY"
                        || element.dyn_ref::<HtmlCanvasElement>() == Some(&canvas)
                        || from.as_ref().is_some_and(|button| {
                            element.dyn_ref::<HtmlButtonElement>() == Some(button)
                        })
                })
            {
                if let Err(error) = target.focus() {
                    web_sys::console::error_1(&error);
                }
            }
        });
        window.queue_microtask(focus.unchecked_ref());
    }
}

fn focus_request_id() -> egui::Id {
    egui::Id::unique("Sketch browser focus")
}

pub(super) fn request_focus(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|data| data.insert_temp(focus_request_id(), Some(id)));
}

impl Drop for CanvasAccessibility {
    fn drop(&mut self) {
        for event in INPUT_EVENTS {
            let _ = self.canvas.remove_event_listener_with_callback_and_bool(
                event,
                self.listener.as_ref().unchecked_ref(),
                true,
            );
        }
        self.region.remove();
    }
}
