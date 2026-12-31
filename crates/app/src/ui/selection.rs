//! The tools that select a part of an object, what can be done with it, and cutting.

use eframe::egui::{self, Button, RichText, Ui, vec2};
use slicerin_engine::{
    CutObject, CutSide, CutTool, HoleName, HoleSummary, Point3, Profile, Rotation3,
    SelectionAction, SelectionEdit, SelectionKind, SelectionSummary, Vec3,
};

use super::form::{self, Number};
use super::help::muted;
use super::{card, fact, warning};
use crate::language::tr;
use crate::studio::{Part, Studio};
use crate::theme;
use crate::view::{Cutting, LayerSteps, View, middle, moved};

/// The tools that need a place, with what the user should click.
const TOOLS: [(SelectionKind, &str, &str); 4] = [
    (
        SelectionKind::Hole,
        "Hole",
        "Click the wall, the bottom or the rim of a hole. Closed cavities are in the list of holes.",
    ),
    (
        SelectionKind::Surface,
        "Surface",
        "Click a surface. It ends at edges that are sharper than the angle.",
    ),
    (
        SelectionKind::Ring,
        "Ring",
        "Click what goes around: the wall of a hole, the side of a pin, or the sides of a box next to an edge that the ring should cross.",
    ),
    (
        SelectionKind::Loop,
        "Loop",
        "Click a surface next to one of its borders, such as the rim of a hole.",
    ),
];

/// Numbers of the actions, as the user last wrote them.
#[derive(Debug, Clone, Copy)]
struct Values {
    clearance: f64,
    distance: f64,
    reach: f64,
    size: f64,
    radius: f64,
    chamfer: f64,
    /// Whether the user has written the radius or the chamfer. Until then they fit to the selection.
    is_chosen: bool,
    /// Whether filling a hole also removes the vertices that nothing needs.
    simplify: bool,
}

impl Values {
    /// Suggests a radius and a chamfer that are not too large for a small part: a tenth of the shortest side.
    fn fit(&mut self, selection: &SelectionSummary) {
        if self.is_chosen {
            return;
        }
        let sides = [0, 1, 2].map(|axis| selection.to_mm[axis] - selection.from_mm[axis]);
        let sides = sides.into_iter().filter(|side| *side > 0.05);
        let shortest = sides.fold(10.0, f64::min);
        let size = ((shortest * 0.1 * 20.0).floor() / 20.0).max(0.05);
        (self.radius, self.chamfer) = (size, size);
    }
}

/// The card with the tools for selecting.
#[derive(Debug, Clone)]
pub struct SelectionCard {
    /// In degrees.
    angle: f64,
    /// A place for those who do not use the pointer, from below the middle of the part, in mm.
    place: [f64; 3],
    values: Values,
    /// The holes of the part whose form is that of `Studio::form_count`.
    holes: Option<(u64, Vec<HoleSummary>)>,
    /// The last selection, to bring a new one into sight.
    shown: Option<SelectionSummary>,
}

impl Default for SelectionCard {
    fn default() -> Self {
        Self {
            angle: 34.0,
            place: [0.0; 3],
            values: Values {
                clearance: 0.0,
                distance: 1.0,
                reach: 0.5,
                size: 3.0,
                radius: 1.0,
                chamfer: 1.0,
                is_chosen: false,
                simplify: true,
            },
            holes: None,
            shown: None,
        }
    }
}

/// What a click in the scene selects, and the tool that cuts. The page is about that. It is over the scene, or on the page if the scene
/// is small.
pub fn scope(ui: &mut Ui, studio: &mut Studio, view: &mut View) {
    let Some(part) = studio.part() else {
        return;
    };
    let has_defects = !part.measurements.defects.is_empty();
    let mut middle = half(part.measurements.size_mm);
    if let Some(layers) = layer_steps(studio) {
        middle[2] = layers.snap(middle[2]);
    }
    let is_printer = studio.settings().profile == Profile::Printer;
    let current = view.picking.map(|picking| picking.what);
    // The assistant may also select something.
    let current = current.or(studio.selection().map(|selection| selection.what));
    ui.horizontal_wrapped(|ui| {
        crate::ui::landmark(ui, egui::Role::Group, &tr("What a click selects"));
        let mut chosen = None;
        let is_whole = current.is_none() && view.cutting.is_none() && !view.is_supporting;
        let whole = ui.add(theme::choice(&tr("Whole part"), is_whole));
        if whole.on_hover_text(tr("What a click selects")).clicked() {
            chosen = Some(None);
        }
        for (kind, name, help) in TOOLS {
            let button = ui.add(theme::choice(&tr(name), current == Some(kind)));
            if button.on_hover_text(tr(help)).clicked() {
                chosen = Some(Some(kind));
            }
        }
        if let Some(what) = chosen {
            view.pick(what);
            studio.clear_selection();
        }
        let is_active = current == Some(SelectionKind::Defects);
        if has_defects && ui.add(theme::choice(&tr("Defects"), is_active)).clicked() {
            view.pick(None);
            studio.select_there(SelectionKind::Defects, None, None);
        }
        if is_printer {
            let supports = ui.add(theme::choice(&tr("Supports"), view.is_supporting));
            let help = tr("Chooses which overhangs get supports");
            if supports.on_hover_text(help).clicked() {
                view.pick(None);
                studio.clear_selection();
                view.is_supporting = true;
            }
        }
        let cut = ui.add(theme::choice(&tr("Cut"), view.cutting.is_some()));
        let cut = cut.on_hover_text(tr("Divides the part with a plane or a box"));
        if cut.clicked() && view.cutting.is_none() {
            view.pick(None);
            studio.clear_selection();
            // The card of the cut gives it its direction.
            view.cutting = Some(Cutting::new(CutTool::Plane {
                at_mm: middle,
                normal: [1.0, 0.0, 0.0],
            }));
        }
    });
}

impl SelectionCard {
    /// Whether the page is about a detail of the part, and not about all of it.
    pub fn is_open(studio: &Studio, view: &View) -> bool {
        view.picking.is_some() || studio.selection().is_some()
    }

    /// Draws the context of a detail: how to select it, or what is selected and what can be done with it.
    pub fn show(&mut self, ui: &mut Ui, studio: &mut Studio, part: &Part, view: &mut View) {
        let selection = studio.selection().cloned();
        if let Some(selection) = &selection {
            if self.shown.as_ref() != Some(selection) {
                self.values.fit(selection);
            }
            let name = &selection.name;
            let title = match selection.what {
                SelectionKind::Hole => format!("Hole of {name}"),
                SelectionKind::Surface => format!("Surface of {name}"),
                SelectionKind::Ring => format!("Ring of {name}"),
                SelectionKind::Loop => format!("Loop of {name}"),
                SelectionKind::Defects => format!("Defects of {name}"),
            };
            let content =
                ui.scope(|ui| card(ui, &title, |ui| self.selected(ui, studio, selection)));
            if self.shown.as_ref() != Some(selection) {
                content.response.scroll_to_me(None);
            }
        }
        self.shown = selection;
        if view.picking.is_some() {
            let title = match self.shown {
                Some(_) => "Select something else",
                None => "Select",
            };
            card(ui, title, |ui| self.tools(ui, studio, part, view));
        }
    }

    fn tools(&mut self, ui: &mut Ui, studio: &mut Studio, _: &Part, view: &mut View) {
        let Some(picking) = &mut view.picking else {
            return;
        };
        if let Some((_, _, help)) = TOOLS.iter().find(|(kind, _, _)| *kind == picking.what) {
            ui.label(RichText::new(tr(help)).color(theme::ACCENT_STRONG));
        }
        if picking.what == SelectionKind::Hole {
            self.holes(ui, studio);
            return;
        }
        self.angle = self.angle.clamp(0.0, 180.0);
        let angle = Number::new(&mut self.angle, "°", 0.5);
        form::number(ui, "Angle of edges", angle);
        picking.angle = Some(self.angle.clamp(0.0, 180.0));
        ui.collapsing(tr("Without the pointer"), |ui| {
            muted(
                ui,
                "The nearest place of the part to a point, from the bed below its middle.",
            );
            let [x, y, z] = self
                .place
                .each_mut()
                .map(|value| Number::new(value, " mm", 0.2));
            form::numbers(ui, [("X", true, x), ("Y", true, y), ("Z", true, z)]);
            if ui.button(tr("Select there")).clicked() {
                let [x, y, z] = self.place;
                studio.select_there(picking.what, Some(Point3::new(x, y, z)), picking.angle);
            }
        });
    }

    /// The list of the holes, which also has those that cannot be seen.
    fn holes(&mut self, ui: &mut Ui, studio: &mut Studio) {
        let now = studio.form_count();
        let is_current = self.holes.as_ref().is_some_and(|(form, _)| *form == now);
        if !is_current {
            self.holes = None;
            if ui.button(tr("List the holes")).clicked() {
                self.holes = studio.holes().map(|holes| (now, holes));
            }
            return;
        }
        let Some((_, holes)) = &self.holes else {
            return;
        };
        if holes.is_empty() {
            muted(ui, "The part has no holes with edges around them.");
        }
        for (index, hole) in holes.iter().enumerate() {
            let name = format!("{}. {}", index + 1, describe(hole));
            if ui.add(Button::new(name).truncate()).clicked() {
                studio.select_hole(hole.at_mm);
            }
        }
    }

    /// What is selected, and what can be done with it.
    fn selected(&mut self, ui: &mut Ui, studio: &mut Studio, selection: &SelectionSummary) {
        if let Some(hole) = &selection.hole {
            fact(ui, "Kind", kind(hole.kind));
            if hole.volume_mm3 > 0.0 {
                fact(ui, "Volume", format!("{:.2} cm³", hole.volume_mm3 / 1000.0));
            }
        }
        if let Some(radius) = selection.radius_mm {
            fact(ui, "Diameter", format!("{:.2} mm", 2.0 * radius));
        }
        if selection.hole.is_none() && selection.area_mm2 > 0.0 {
            fact(ui, "Area", format!("{:.2} mm²", selection.area_mm2));
        }
        if selection.what == SelectionKind::Loop {
            fact(ui, "Length", format!("{:.2} mm", selection.border_mm));
        }
        ui.separator();
        ui.label(RichText::new(tr("What you can do with it")).color(theme::MUTED));
        let mut wanted = None;
        for (index, action) in selection.actions.iter().enumerate() {
            ui.push_id(index, |ui| {
                if let Some(edit) = self.action(ui, *action, selection) {
                    wanted = Some(edit);
                }
            });
        }
        if ui.button(tr("Clear the selection")).clicked() {
            studio.clear_selection();
        }
        muted(
            ui,
            "Claude also sees what is selected: ask for other changes of it in the chat.",
        );
        if let Some(edit) = wanted {
            studio.edit_selection(edit);
        }
    }

    fn action(
        &mut self,
        ui: &mut Ui,
        action: SelectionAction,
        selection: &SelectionSummary,
    ) -> Option<SelectionEdit> {
        let values = &mut self.values;
        let is_hollow = selection.hole.is_some();
        let mm = |value| Number::new(value, " mm", 0.05);
        match action {
            SelectionAction::Fill => {
                let (is_filled, _) = form::action(ui, "Fill the hole", None);
                let name = tr("Remove vertices that are not needed");
                ui.checkbox(&mut values.simplify, name).on_hover_text(tr(
                    "The filling leaves no vertices within flat areas and on straight edges. The form stays the same, and the surface stays closed.",
                ));
                is_filled.then_some(SelectionEdit::Fill {
                    simplify: values.simplify,
                })
            }
            SelectionAction::Plug => {
                let gap = Number::new(&mut values.clearance, " mm", 0.01);
                let wanted = Some(("Gap to the walls", gap));
                let (is_wanted, _) = form::action(ui, "Make a part that fits", wanted);
                values.clearance = values.clearance.max(0.0);
                is_wanted.then_some(SelectionEdit::Plug {
                    clearance_mm: values.clearance,
                    name: None,
                })
            }
            SelectionAction::Repair => {
                let (is_wanted, _) = form::action(ui, "Repair the part", None);
                is_wanted.then_some(SelectionEdit::Repair {})
            }
            SelectionAction::Move => {
                let (name, sign) = if is_hollow {
                    ("Widen the hole", -1.0)
                } else {
                    ("Push or pull", 1.0)
                };
                let (is_wanted, _) = form::action(ui, name, Some(("By", mm(&mut values.distance))));
                is_wanted.then_some(SelectionEdit::Move {
                    distance_mm: sign * values.distance,
                })
            }
            SelectionAction::Flatten => {
                let wanted = Some(("Reach", mm(&mut values.reach)));
                let (is_wanted, _) = form::action(ui, "Make it flat", wanted);
                is_wanted.then_some(SelectionEdit::Flatten {
                    reach_mm: values.reach,
                })
            }
            SelectionAction::Smooth => {
                let wanted = Some(("Smallest detail", mm(&mut values.size)));
                let (is_wanted, _) = form::action(ui, "Make it smooth", wanted);
                is_wanted.then_some(SelectionEdit::Smooth {
                    size_mm: values.size,
                })
            }
            SelectionAction::Round => {
                let wanted = Some(("Radius", mm(&mut values.radius)));
                let (is_wanted, is_changed) = form::action(ui, "Round the edges", wanted);
                values.is_chosen |= is_changed;
                is_wanted.then_some(SelectionEdit::Round {
                    radius_mm: values.radius,
                })
            }
            SelectionAction::Chamfer => {
                let wanted = Some(("Width", mm(&mut values.chamfer)));
                let (is_wanted, is_changed) = form::action(ui, "Chamfer the edges", wanted);
                values.is_chosen |= is_changed;
                is_wanted.then_some(SelectionEdit::Chamfer {
                    distance_mm: values.chamfer,
                })
            }
        }
    }
}

fn kind(hole: HoleName) -> String {
    tr(match hole {
        HoleName::Through => "Through the part",
        HoleName::Blind => "Pocket",
        HoleName::Cavity => "Closed cavity",
        HoleName::Opening => "Missing surface",
    })
}

fn describe(hole: &HoleSummary) -> String {
    let kind = kind(hole.kind);
    match hole.radius_mm {
        Some(radius) => format!("{kind}, Ø {:.2} mm", 2.0 * radius),
        None => {
            let size = [0, 1, 2].map(|axis| hole.to_mm[axis] - hole.from_mm[axis]);
            let [x, y, z] = size;
            format!("{kind}, {x:.1} × {y:.1} × {z:.1} mm")
        }
    }
}

/// The card that cuts the part.
#[derive(Debug, Clone, Default)]
pub struct CutCard {
    keep: CutSide,
    /// The axis across the plane, and its inclinations, in degrees.
    axis: usize,
    tilt: [f64; 2],
}

const NAMES: [&str; 3] = ["X", "Y", "Z"];

impl CutCard {
    fn plane(&self, at_mm: [f64; 3]) -> CutTool {
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let mut normal = axes[self.axis];
        for (index, tilt) in self.tilt.iter().enumerate() {
            let axis = axes[(self.axis + index + 1) % 3];
            let turn = Rotation3::from_axis_angle(axis, tilt.to_radians());
            normal = turn.map_or(normal, |turn| turn * normal);
        }
        CutTool::Plane {
            at_mm,
            normal: [normal.x, normal.y, normal.z],
        }
    }

    /// Draws the context of a cut. The scene shows where it would be, and can move it too.
    pub fn show(&mut self, ui: &mut Ui, studio: &mut Studio, part: &Part, view: &mut View) {
        let Some(cutting) = &mut view.cutting else {
            return;
        };
        cutting.layers = layer_steps(studio);
        let size = part.measurements.size_mm;
        let title = format!("Cut {}", part.summary.name);
        let is_over = card(ui, &title, |ui| {
            form::row(ui, "Cut", |ui| {
                let is_box = matches!(cutting.tool, CutTool::Box { .. });
                if ui
                    .add(theme::choice(&tr("With a plane"), !is_box))
                    .clicked()
                    && is_box
                {
                    cutting.tool = self.plane(middle(&cutting.tool));
                }
                if ui.add(theme::choice(&tr("With a box"), is_box)).clicked() && !is_box {
                    let at = middle(&cutting.tool);
                    let quarter = size.map(|side| side / 4.0);
                    cutting.tool = CutTool::Box {
                        from_mm: [0, 1, 2].map(|axis| at[axis] - quarter[axis]),
                        to_mm: [0, 1, 2].map(|axis| at[axis] + quarter[axis]),
                    };
                }
            });
            if let CutTool::Plane { at_mm, .. } = cutting.tool {
                self.direct(ui);
                cutting.tool = self.plane(at_mm);
            }
            place(ui, cutting);
            self.sides(ui, matches!(cutting.tool, CutTool::Box { .. }));
            let marks = cutting.tool.outline(&part.triangles, corner(size));
            if marks.is_empty() {
                warning(ui, "The cut does not touch the part. Move it.");
            }
            ui.horizontal_wrapped(|ui| {
                let name = tr("Cut here");
                let cut = theme::primary(&name).min_size(vec2(96.0, 0.0));
                let is_cut = ui.add_enabled(!marks.is_empty(), cut).clicked();
                if is_cut {
                    studio.cut(CutObject {
                        object: part.summary.object,
                        with: cutting.tool,
                        keep: self.keep,
                    });
                }
                is_cut || ui.button(tr("Do not cut")).clicked()
            })
            .inner
        });
        if is_over {
            view.cutting = None;
        }
    }

    /// The direction of the plane.
    fn direct(&mut self, ui: &mut Ui) {
        form::row(ui, "Across the axis", |ui| {
            for (axis, name) in NAMES.into_iter().enumerate() {
                let is_chosen = self.axis == axis;
                let button = ui.add(theme::choice(name, is_chosen));
                let button = button.on_hover_text(tr(ACROSS[axis]));
                button.widget_info(|| {
                    let spoken = tr(&format!("Across the axis {name}"));
                    egui::WidgetInfo::selected(egui::Role::Button, true, is_chosen, spoken)
                });
                if button.clicked() {
                    self.axis = axis;
                }
            }
        });
        let names = [1, 2].map(|index| format!("Tilt about {}", NAMES[(self.axis + index) % 3]));
        let [first, second] = self.tilt.each_mut().map(|tilt| Number::new(tilt, "°", 0.5));
        form::numbers(ui, [(&names[0], true, first), (&names[1], true, second)]);
    }

    /// What remains.
    fn sides(&mut self, ui: &mut Ui, is_box: bool) {
        form::row(ui, "Keep", |ui| {
            let names = if is_box {
                ["Both parts", "The inside", "The outside"]
            } else {
                ["Both parts", "This side", "The far side"]
            };
            let sides = [CutSide::Both, CutSide::Inside, CutSide::Outside];
            for (name, side) in names.into_iter().zip(sides) {
                let is_kept = self.keep == side;
                if ui.add(theme::choice(&tr(name), is_kept)).clicked() {
                    self.keep = side;
                }
            }
        });
    }
}

/// What the buttons for the direction of a plane mean.
const ACROSS: [&str; 3] = [
    "Divides the part into left and right",
    "Divides the part into front and back",
    "Divides the part into bottom and top",
];

/// The layers of a printer. Other machines have none that a cut should follow.
fn layer_steps(studio: &Studio) -> Option<LayerSteps> {
    let settings = studio.settings();
    let process = &settings.process;
    (settings.profile == Profile::Printer).then_some(LayerSteps {
        first: process.first_layer_height_mm,
        other: process.layer_height_mm,
    })
}

fn half(size: [f64; 3]) -> [f64; 3] {
    size.map(|side| side / 2.0)
}

/// The left, front and lower corner of a part, in the coordinates of its triangles.
fn corner([width, depth, _]: [f64; 3]) -> Point3 {
    Point3::new(-width / 2.0, -depth / 2.0, 0.0)
}

/// Where the tool of a cut is, how large a box is, and along which axis the pointer moves it.
fn place(ui: &mut Ui, cutting: &mut Cutting) {
    form::row(ui, "Move along", |ui| {
        let axes = [None, Some(0), Some(1), Some(2)];
        for axis in axes {
            // The other buttons with these names choose the direction of the plane.
            let name = axis.map_or(tr("All axes"), |axis| tr(&format!("Only {}", NAMES[axis])));
            if ui.add(theme::choice(&name, cutting.only == axis)).clicked() {
                cutting.only = axis;
            }
        }
    });
    muted(
        ui,
        "The middle of the cut, from the left, front and lower corner of the part.",
    );
    if cutting.layers.is_some() {
        muted(
            ui,
            "Moving it up or down goes from the middle of one layer to that of the next. Write a number for any other height.",
        );
    }
    let before = middle(&cutting.tool);
    let mut at = before;
    let is_free = |axis: usize| cutting.only.is_none_or(|only| only == axis);
    let [x, y, z] = at.each_mut().map(|value| Number::new(value, " mm", 0.1));
    // The middle of a thin layer has three decimals.
    let z = Number { decimals: 3, ..z };
    let fields = [
        (NAMES[0], is_free(0), x),
        (NAMES[1], is_free(1), y),
        (NAMES[2], is_free(2), z),
    ];
    let answers = form::numbers(ui, fields);
    if answers.iter().any(egui::Response::changed) {
        let by = [0, 1, 2].map(|axis| at[axis] - before[axis]);
        cutting.tool = moved(&cutting.tool, by);
        // Whoever writes a number wants just that one.
        if let Some(layers) = cutting.layers.filter(|_| answers[2].dragged()) {
            cutting.tool = layers.align(&cutting.tool);
        }
    }
    if let CutTool::Box { from_mm, to_mm } = &mut cutting.tool {
        let middles = [0, 1, 2].map(|axis| f64::midpoint(from_mm[axis], to_mm[axis]));
        let mut size = [0, 1, 2].map(|axis| to_mm[axis] - from_mm[axis]);
        let [width, depth, height] = size.each_mut().map(|value| Number::new(value, " mm", 0.1));
        let fields = [
            ("Width", true, width),
            ("Depth", true, depth),
            ("Height", true, height),
        ];
        let answers = form::numbers(ui, fields);
        for (axis, answer) in answers.iter().enumerate() {
            if answer.changed() {
                let half = size[axis].max(0.1) / 2.0;
                (from_mm[axis], to_mm[axis]) = (middles[axis] - half, middles[axis] + half);
            }
        }
    }
}
