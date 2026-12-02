use eframe::egui::{self, Align2, Rect, Vec2};

use super::{Editor, COMPACT_PANEL_TOP, TWO_ROW_TOOLBAR_WIDTH};

const EDGE: f32 = 14.0;
const TRANSPORT_ROOM: f32 = 146.0;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Panel {
    Scene,
    Properties,
    Source,
    Timeline,
}

impl Panel {
    pub(super) const ALL: [Self; 4] = [Self::Scene, Self::Properties, Self::Source, Self::Timeline];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Scene => "Scene",
            Self::Properties => "Properties",
            Self::Source => "Source",
            Self::Timeline => "Timeline",
        }
    }

    fn compact(screen: Rect) -> bool {
        screen.width() < 800.0 || screen.height() < 540.0
    }

    fn placement(self, screen: Rect, paired: bool) -> (Rect, Align2) {
        let two_toolbars = screen.width() < TWO_ROW_TOOLBAR_WIDTH;
        let top = if two_toolbars {
            COMPACT_PANEL_TOP
        } else {
            80.0
        };
        let mut slot = screen.shrink2(Vec2::new(EDGE, 0.0));
        slot.min.y += top;
        slot.max.y = (slot.bottom() - TRANSPORT_ROOM).max(slot.top() + 72.0);
        if Self::compact(screen) {
            slot.max.x = slot.right().min(slot.left() + 360.0);
            return (slot, Align2::LEFT_TOP);
        }

        let left = matches!(self, Self::Scene | Self::Timeline);
        let upper = matches!(self, Self::Scene | Self::Properties);
        if left {
            slot.max.x = screen.center().x - 64.0;
        } else {
            slot.min.x = screen.center().x + 64.0;
        }
        if paired {
            let middle = slot.center().y;
            if upper {
                slot.max.y = middle - EDGE / 2.0;
            } else {
                slot.min.y = middle + EDGE / 2.0;
            }
        }
        let anchor = match (left, upper) {
            (true, true) => Align2::LEFT_TOP,
            (false, true) => Align2::RIGHT_TOP,
            (true, false) => Align2::LEFT_BOTTOM,
            (false, false) => Align2::RIGHT_BOTTOM,
        };
        (slot, anchor)
    }

    fn pair(self) -> Self {
        match self {
            Self::Scene => Self::Timeline,
            Self::Properties => Self::Source,
            Self::Source => Self::Properties,
            Self::Timeline => Self::Scene,
        }
    }
}

impl Editor {
    pub(super) fn panel_available(&self, panel: Panel, ctx: &egui::Context) -> bool {
        !self.focus_canvas
            && (!self.preview_open()
                || (panel == Panel::Source && !Panel::compact(ctx.content_rect())))
    }

    pub(super) fn panel_open(&self, panel: Panel, ctx: &egui::Context) -> bool {
        if Panel::compact(ctx.content_rect()) {
            self.open_panels.last() == Some(&panel)
        } else {
            self.open_panels.contains(&panel)
        }
    }

    pub(super) fn set_panel_open(&mut self, panel: Panel, open: bool, ctx: &egui::Context) {
        if Panel::compact(ctx.content_rect()) {
            self.open_panels.clear();
        } else {
            self.open_panels.retain(|shown| *shown != panel);
        }
        if open {
            self.open_panels.push(panel);
        }
        if !self.panel_open(Panel::Scene, ctx) {
            self.rename = None;
        }
    }

    pub(super) fn panels(&mut self, ctx: &egui::Context) {
        if !self.panel_open(Panel::Scene, ctx) {
            self.rename = None;
        }
        for panel in Panel::ALL {
            if !self.panel_open(panel, ctx) || !self.panel_available(panel, ctx) {
                continue;
            }
            let editing =
                self.group_draft.is_some() || self.point_edit.is_some() || self.label.is_some();
            if panel == Panel::Timeline && (editing || self.motion.endpoint.is_some()) {
                continue;
            }
            let (slot, anchor) =
                panel.placement(ctx.content_rect(), self.panel_open(panel.pair(), ctx));
            let (title, width, height) = match panel {
                Panel::Scene => ("Scene", 200.0, 300.0),
                Panel::Properties => ("Properties", 226.0, 180.0),
                Panel::Source => ("Generated Python", 360.0, 300.0),
                Panel::Timeline => ("Timeline", 236.0, 360.0),
            };
            let mut open = true;
            egui::Window::new(title)
                .open(&mut open)
                .constrain_to(slot)
                .anchor(anchor, Vec2::ZERO)
                .collapsible(false)
                .default_size([width, height])
                .vscroll(matches!(panel, Panel::Properties | Panel::Timeline))
                .show(ctx, |ui| match panel {
                    Panel::Scene => {
                        ui.add_enabled_ui(self.label.is_none(), |ui| self.scene_panel(ui));
                    }
                    Panel::Properties => {
                        ui.add_enabled_ui(!editing, |ui| self.properties(ui));
                    }
                    Panel::Source => self.source(ui),
                    Panel::Timeline => self.timeline(ui),
                });
            if !open {
                self.set_panel_open(panel, false, ctx);
            }
        }
    }
}
