//! The scene: the printer, and either the parts or their layers.

mod camera;
mod milling;
mod render;
mod tool;
mod turn;

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, CursorIcon, PointerButton, Rect, Response, Sense, Ui, pos2, vec2};
use eframe::egui_wgpu::RenderState;
use slicerin_engine::{
    Affine3, Bounds3, InfiniteLine, Intersection, Point3, Rotation3, Severity, Vec3, WorkSpace,
};

use crate::job::Sliced;
use crate::language::tr;
use crate::studio::{Part, Studio, on_bed};
use crate::theme;
use camera::Camera;
use milling::Milling;
pub use render::Shape;
pub use render::{BeadOptions, MUCH};
use render::{Content, Material, Renderer, Seen, has_model};
use turn::{Rings, Turning, stand};

/// The scene and how the user looks at it.
pub struct View {
    camera: Option<Camera>,
    /// The machine that the camera looked at.
    machine: Option<WorkSpace>,
    renderer: Option<Renderer>,
    /// The selected part follows the pointer.
    drag: Option<Drag>,
    /// The selected part turns with the pointer.
    turning: Option<Turning>,
    /// The material of a milling program.
    milling: Option<Milling>,
    /// The ring below the pointer.
    pointed_ring: Option<usize>,
    /// Whether the selected part has rings that turn it.
    pub has_rings: bool,
    /// The next click chooses the face that goes to the bed.
    pub is_choosing_face: bool,
}

/// A movement of the part that has not ended.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// The point where it was taken.
    grip: Point3,
    /// The offset when it was taken.
    start: [f64; 2],
    offset: [f64; 2],
}

/// Which layers of a result are visible.
#[derive(Debug, Clone, Copy)]
pub struct Layers<'a> {
    /// The result.
    pub sliced: &'a Arc<Sliced>,
    /// How it is shown.
    pub options: BeadOptions,
    /// Places that the user should look at.
    pub marks: &'a [Mark],
}

/// A scene that nobody can change here.
#[derive(Debug, Clone)]
pub struct Fixed {
    /// The machine.
    pub machine: WorkSpace,
    /// The parts on it.
    pub parts: Vec<Shape>,
}

/// Which diagnostic of a result: its position in [`Sliced::occurrences`].
pub type OccurrenceId = usize;

/// A sign in the scene at the place of a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    /// The diagnostic.
    pub id: OccurrenceId,
    /// Where it is on the machine.
    pub point: Point3,
    /// How much it matters.
    pub severity: Severity,
    /// Whether the user looks at it.
    pub is_selected: bool,
}

impl Mark {
    /// Its radius on the screen, in points. It does not depend on the distance.
    fn radius(&self) -> f32 {
        if self.is_selected { 12.0 } else { 8.0 }
    }

    /// Draws it: a ring around the place, so that the place itself stays visible.
    fn draw(&self, painter: &egui::Painter, center: egui::Pos2) {
        let (radius, color) = (self.radius(), theme::severity(self.severity));
        // A dark ring behind it, to stand out from beads of any colour.
        let width = if self.is_selected { 3.0 } else { 2.0 };
        painter.circle_stroke(center, radius, (width + 3.0, theme::ON_ACCENT));
        painter.circle_stroke(center, radius, (width, color));
    }
}

/// What is drawn of a milling program at a moment.
struct Milled {
    tool: Vec<Shape>,
    /// The material, in one of these two forms.
    surface: Vec<Shape>,
    material: Option<Material>,
    /// From the coordinates of the preview to where the machine has the part.
    place: Affine3,
}

impl View {
    /// Creates a view that draws with a graphics card, if there is one.
    pub fn new(state: Option<&RenderState>) -> Self {
        Self {
            camera: None,
            machine: None,
            renderer: state.map(Renderer::new),
            drag: None,
            turning: None,
            milling: None,
            pointed_ring: None,
            has_rings: false,
            is_choosing_face: false,
        }
    }

    /// Sees all parts, or the bed if there is none.
    pub fn fit(&mut self, studio: &Studio) {
        let (center, radius) = room(studio);
        match &mut self.camera {
            Some(camera) => camera.fit(center, radius),
            None => self.camera = Some(Camera::new(center, radius)),
        }
    }

    /// Sees a point and some mm around it, from the same direction.
    pub fn focus(&mut self, center: Point3, radius: f64) {
        match &mut self.camera {
            Some(camera) => camera.fit(center, radius),
            None => self.camera = Some(Camera::new(center, radius)),
        }
    }

    /// Looks from another direction.
    pub fn look(&mut self, from: Vec3) {
        if let Some(camera) = &mut self.camera {
            camera.look(from);
        }
    }

    /// Draws the scene in all the space there is. Without layers it shows the parts, which
    /// the user can move. Returns the scene and the mark below the pointer.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        studio: &mut Studio,
        layers: Option<Layers>,
    ) -> (Response, Option<OccurrenceId>) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Image, true, tr("Scene of the machine"))
        });
        let is_drawn = layers.is_some();
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(describe(studio, layers));
        });
        let machine = studio.settings().work_space();
        // The parts are in the middle of the bed, so with another bed they are somewhere else.
        if self.machine.replace(machine) != Some(machine) {
            self.fit(studio);
        }
        self.use_keys(ui, &response);
        self.interact(ui, &response, studio, !is_drawn);
        let machine = studio.settings().work_space();
        let (content, has_tool, place) = match layers {
            Some(layers) => self.layers(ui, layers, || models(studio)),
            None => {
                let parts = Content::Parts(self.shapes(studio, &machine));
                (parts, false, Affine3::IDENTITY)
            }
        };
        self.paint(ui, rect, &machine, &content, place);
        if let Some(camera) = &self.camera {
            let painter = ui.painter().with_clip_rect(rect);
            if let Some(turning) = &self.turning {
                turning.draw(&painter, camera, rect);
            } else if let Some(rings) = self.rings(studio, !is_drawn, rect) {
                rings.draw(&painter, camera, rect, self.pointed_ring);
            }
        }
        let marks = layers.map_or(&[][..], |layers| layers.marks);
        let pointed = self.show_marks(ui, &response, marks, place);
        if let Some(layers) = layers.filter(|_| !has_tool) {
            self.show_nozzle(ui, rect, layers, place);
        }
        show_focus(ui, &response);
        (response, pointed)
    }

    /// Draws a scene that nobody can change, in all the space there is. Returns the scene and the mark
    /// below the pointer.
    pub fn show_fixed(
        &mut self,
        ui: &mut Ui,
        fixed: &Fixed,
        layers: Option<Layers>,
    ) -> (Response, Option<OccurrenceId>) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Image, true, tr("Scene of the machine"))
        });
        self.use_keys(ui, &response);
        if let Some(mut camera) = self.camera {
            if !with_fingers(&mut camera, ui, rect) {
                with_pointer(&mut camera, ui, &response, true);
            }
            self.camera = Some(camera);
        }
        let (content, has_tool, place) = match layers {
            Some(layers) => self.layers(ui, layers, || fixed.parts.clone()),
            None => {
                let colored = |shape: &Shape| Shape {
                    color: theme::ACCENT,
                    ..shape.clone()
                };
                (
                    Content::Parts(fixed.parts.iter().map(colored).collect()),
                    false,
                    Affine3::IDENTITY,
                )
            }
        };
        self.paint(ui, rect, &fixed.machine, &content, place);
        let marks = layers.map_or(&[][..], |layers| layers.marks);
        let pointed = self.show_marks(ui, &response, marks, place);
        if let Some(layers) = layers.filter(|_| !has_tool) {
            self.show_nozzle(ui, rect, layers, place);
        }
        show_focus(ui, &response);
        (response, pointed)
    }

    /// What is drawn of a result, whether a tool is among it, and how the machine has turned all of it. `models` are the parts that it was made
    /// from.
    fn layers(
        &mut self,
        ui: &Ui,
        layers: Layers,
        models: impl FnOnce() -> Vec<Shape>,
    ) -> (Content, bool, Affine3) {
        let milling = self.follow_milling(ui, layers);
        let place = milling
            .as_ref()
            .map_or(Affine3::IDENTITY, |milled| milled.place);
        let has_tool = milling
            .as_ref()
            .is_some_and(|milled| !milled.tool.is_empty());
        let Layers {
            sliced, options, ..
        } = layers;
        let is_visible = has_model(&sliced.preview, &options);
        let (models, material) = match milling {
            Some(mut milled) => {
                if is_visible {
                    milled.tool.append(&mut milled.surface);
                }
                (milled.tool, milled.material.filter(|_| is_visible))
            }
            None if is_visible => (models(), None),
            None => (Vec::new(), None),
        };
        let content = Content::Beads {
            preview: Arc::clone(sliced),
            options,
            models,
            material,
        };
        (content, has_tool, place)
    }

    /// Draws the scene with the graphics card, if there is one. `place` moves everything but the machine.
    fn paint(
        &mut self,
        ui: &Ui,
        rect: Rect,
        machine: &WorkSpace,
        content: &Content,
        place: Affine3,
    ) {
        if let (Some(renderer), Some(camera)) = (&mut self.renderer, &self.camera) {
            let scale = ui.pixels_per_point();
            let size = [rect.width(), rect.height()].map(|side| (side * scale).round() as u32);
            let projection = camera.matrix(aspect(rect));
            let seen = Seen {
                projection,
                place,
                eye: camera.position(),
                light: camera.light(),
                // A line of the grid is one pixel wide, but on a fine screen arrows need more.
                unit: f64::from((1.0 / scale).max(0.5))
                    * Camera::point_size(f64::from(rect.height())),
                point: Camera::point_size(f64::from(rect.height())),
            };
            let picture = renderer.draw(size, &seen, machine, content);
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let white = egui::Color32::WHITE;
            ui.painter().image(picture, rect, whole, white);
        }
    }

    /// Draws the tip of the nozzle where the user follows it, always of the same size.
    fn show_nozzle(&self, ui: &Ui, rect: Rect, layers: Layers, place: Affine3) {
        let Layers {
            sliced, options, ..
        } = layers;
        let moment = options.moment.or(options.nozzle);
        let point = moment.and_then(|at| sliced.preview.position(at));
        if let (Some(point), Some(camera)) = (point, &self.camera)
            && let Some([x, y]) = camera.project(place * point, aspect(rect))
        {
            let from_center = vec2(x as f32, -y as f32) * rect.size() / 2.0;
            let tip = rect.center() + from_center;
            let painter = ui.painter().with_clip_rect(rect);
            painter.circle(tip, 5.0, theme::ACCENT_SOFT, (2.0, theme::TEXT));
        }
    }

    /// The tool and the material of a milling program at the moment that is visible.
    fn follow_milling(&mut self, ui: &Ui, layers: Layers) -> Option<Milled> {
        let Layers {
            sliced, options, ..
        } = layers;
        if self.milling.as_ref().is_none_or(|old| !old.is_of(sliced)) {
            self.milling = Milling::new(sliced);
        }
        let milling = self.milling.as_mut()?;
        // Each frame is drawn as a whole, which takes long without a graphics card. Then it also does more work, so that
        // the material does not need minutes.
        let frame = ui.input(|input| input.unstable_dt);
        let time = Duration::from_secs_f32((0.5 * frame).clamp(0.01, 0.1));
        if options.shows_model && !milling.follow(&options, time) {
            ui.ctx().request_repaint();
        }
        let tool = options.moment.map(|moment| milling.tool(moment));
        let turned = sliced.preview.turned.as_ref();
        let moment = options.moment.or(options.nozzle);
        let place = turned.zip(moment).map(|(turned, at)| turned.place(at));
        Some(Milled {
            tool: tool.unwrap_or_default(),
            place: place.unwrap_or(Affine3::IDENTITY),
            surface: milling.surface(),
            material: milling.material(),
        })
    }

    /// Draws the marks over the scene, also those behind the part. Returns the one below the
    /// pointer.
    fn show_marks(
        &self,
        ui: &Ui,
        response: &Response,
        marks: &[Mark],
        place: Affine3,
    ) -> Option<OccurrenceId> {
        let (rect, camera) = (response.rect, self.camera.as_ref()?);
        let painter = ui.painter().with_clip_rect(rect);
        let placed = marks.iter().filter_map(|mark| {
            let [x, y] = camera.project(place * mark.point, aspect(rect))?;
            let from_center = vec2(x as f32, -y as f32) * rect.size() / 2.0;
            Some((mark, rect.center() + from_center))
        });
        let mut placed: Vec<_> = placed.collect();
        // The selected one is drawn over the others.
        placed.sort_by_key(|(mark, _)| mark.is_selected);
        for (mark, center) in &placed {
            mark.draw(&painter, *center);
        }
        let pointer = response.hover_pos()?;
        let reached = placed.iter().filter_map(|(mark, center)| {
            let distance = center.distance(pointer);
            (distance <= mark.radius() + 4.0).then_some((mark, distance))
        });
        let (mark, _) = reached.min_by(|a, b| a.1.total_cmp(&b.1))?;
        ui.set_cursor_icon(CursorIcon::PointingHand);
        Some(mark.id)
    }

    /// Turns the scene with the arrows and zooms with plus and minus, while it has the focus.
    fn use_keys(&mut self, ui: &Ui, response: &Response) {
        if !response.has_focus() {
            return;
        }
        // Otherwise the arrows would go to the next widget.
        let arrows = egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..egui::EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, arrows));
        /// How far an arrow turns the scene, as a movement of the pointer in points.
        const STEP: f64 = 24.0;
        /// One press zooms by two to the power of this.
        const CLOSER: f64 = 0.25;
        let count = |key| {
            let count = |input: &mut egui::InputState| {
                input.count_and_consume_key(egui::Modifiers::NONE, key)
            };
            ui.input_mut(count) as f64
        };
        let right = count(egui::Key::ArrowRight) - count(egui::Key::ArrowLeft);
        let down = count(egui::Key::ArrowDown) - count(egui::Key::ArrowUp);
        let closer = count(egui::Key::Plus) + count(egui::Key::Equals) - count(egui::Key::Minus);
        if let Some(camera) = &mut self.camera {
            if right != 0.0 || down != 0.0 {
                camera.orbit(right * STEP, down * STEP);
            }
            if closer != 0.0 {
                camera.zoom((closer * CLOSER).exp2());
            }
        }
    }

    /// What is drawn of all parts.
    fn shapes(&self, studio: &Studio, machine: &WorkSpace) -> Vec<Shape> {
        let selected = studio.part().map(|part| part.summary.object);
        let shapes = studio.parts().iter().map(|part| {
            let is_selected = Some(part.summary.object) == selected;
            let place = self.place(part, is_selected, machine);
            let turning = self.turning.as_ref();
            let turning = turning.filter(|turning| turning.object == part.summary.object);
            Shape {
                triangles: Arc::clone(&part.triangles),
                place: turning.map_or(place, |turning| place + turning.shift),
                rotation: turning.map_or(Rotation3::IDENTITY, Turning::rotation),
                color: match (part.measurements.is_inside_machine, is_selected) {
                    (false, _) => theme::ERROR,
                    (true, true) => theme::ACCENT,
                    (true, false) => theme::MUTED,
                },
            }
        });
        shapes.collect()
    }

    /// Where the origin of a part is, also while it is being moved.
    fn place(&self, part: &Part, is_selected: bool, machine: &WorkSpace) -> Point3 {
        let drag = self.drag.filter(|_| is_selected);
        let offset = drag.map_or(part.summary.placement.offset_mm, |drag| drag.offset);
        on_bed(machine, offset)
    }

    /// The rings of the selected part, if it can be turned now.
    fn rings(&self, studio: &Studio, can_edit: bool, rect: Rect) -> Option<Rings> {
        let can_turn = self.has_rings && can_edit && !self.is_choosing_face && self.drag.is_none();
        let part = studio.part().filter(|_| can_turn)?;
        let [width, depth, height] = part.measurements.size_mm;
        let machine = studio.settings().work_space();
        let up = Vec3::new(0.0, 0.0, height / 2.0);
        let center = self.place(part, true, &machine) + up;
        let size = Vec3::new(width, depth, height);
        let camera = self.camera.as_ref()?;
        Some(Rings::new(center, size, camera, f64::from(rect.height())))
    }

    fn interact(&mut self, ui: &Ui, response: &Response, studio: &mut Studio, can_edit: bool) {
        let rect = response.rect;
        let Some(mut camera) = self.camera else {
            return;
        };
        let pointer = response.interact_pointer_pos();
        let hovered = response.hover_pos();
        let ray = |at: egui::Pos2| {
            let from_center = (at - rect.center()) / (rect.size() / 2.0);
            let point = [f64::from(from_center.x), -f64::from(from_center.y)];
            camera.ray(point, aspect(rect))
        };
        self.is_choosing_face &= can_edit && studio.part().is_some();
        let machine = studio.settings().work_space();
        let rings = self.rings(studio, can_edit, rect);
        let ring_at = |at| {
            let rings = rings?;
            Some((rings, rings.pointed(at, &camera, rect)?))
        };
        self.pointed_ring = hovered.and_then(ring_at).map(|(_, axis)| axis);
        // The nearest part below the pointer.
        let hit = |studio: &Studio, at| {
            let ray = ray(at);
            let hits = studio.parts().iter().filter_map(|part| {
                let hit = pick(part, self.place(part, false, &machine), ray)?;
                Some((part.summary.object, hit))
            });
            let (object, hit) = hits.min_by(|a, b| a.1.position.total_cmp(&b.1.position))?;
            Some((object, hit))
        };

        if self.is_choosing_face {
            // Only the selected part, because the page is about it.
            let selected = studio.part().map(|part| part.summary.object);
            if let Some((object, Hit { normal, .. })) = hovered.and_then(|at| hit(studio, at))
                && Some(object) == selected
            {
                ui.set_cursor_icon(CursorIcon::PointingHand);
                if response.clicked() {
                    studio.lay(normal);
                    self.is_choosing_face = false;
                }
            }
        } else if can_edit {
            if response.drag_started_by(PointerButton::Primary) {
                let origin = ui.input(|input| input.pointer.press_origin());
                let origin = origin.or(pointer);
                let ring = origin.and_then(|at| ring_at(at).zip(Some(ray(at))));
                let object = studio.part().map(|part| part.summary.object);
                let turning = ring
                    .zip(object)
                    .and_then(|(((rings, axis), ray), object)| rings.take(axis, object, ray));
                let is_part = turning.is_none();
                let found = origin.filter(|_| is_part).and_then(|at| hit(studio, at));
                if let Some((object, _)) = found {
                    studio.select(object);
                }
                let grip = found.map(|(_, hit)| hit.point);
                let start = studio.part().map(|part| part.summary.placement.offset_mm);
                self.turning = turning;
                self.drag = grip.zip(start).map(|(grip, start)| Drag {
                    grip,
                    start,
                    offset: start,
                });
            } else if self.pointed_ring.is_some() {
                ui.set_cursor_icon(CursorIcon::Grab);
            } else if let Some((object, _)) = hovered.and_then(|at| hit(studio, at)) {
                ui.set_cursor_icon(CursorIcon::Grab);
                if response.clicked() {
                    studio.select(object);
                }
            }
        }
        if let (Some(drag), Some(at)) = (&mut self.drag, pointer) {
            ui.set_cursor_icon(CursorIcon::Grabbing);
            let plane = camera.sliding_plane(drag.grip);
            let point = plane.map(|plane| plane.intersection(ray(at), 1e-9));
            if let Some(Intersection::Point(point)) = point {
                let shift = point - drag.grip;
                // Whole tenths, because nobody needs more digits.
                let round = |value: f64| (value * 10.0).round() / 10.0;
                let [x, y] = drag.start;
                let offset = [round(x + shift.x), round(y + shift.y)];
                let is_near = |value: &f64| value.abs() < 5000.0;
                if offset.iter().all(is_near) {
                    drag.offset = offset;
                }
            }
        }
        if response.drag_stopped()
            && let Some(drag) = self.drag.take()
            && let Some(part) = studio.part()
        {
            let mut placement = part.summary.placement;
            placement.offset_mm = drag.offset;
            studio.place(placement);
        }

        if let (Some(turning), Some(at)) = (&mut self.turning, pointer) {
            ui.set_cursor_icon(CursorIcon::Grabbing);
            let mut parts = studio.parts().iter();
            if turning.follow(ray(at))
                && let Some(part) = parts.find(|part| part.summary.object == turning.object)
            {
                turning.shift = stand(&part.triangles, turning.rotation());
            }
        }
        if response.drag_stopped()
            && let Some(turning) = self.turning.take()
            && turning.degrees != 0.0
            && let Some(part) = studio.part()
            && part.summary.object == turning.object
        {
            let mut placement = part.summary.placement;
            let before = placement.rotation().unwrap_or(Rotation3::IDENTITY);
            placement.rotation = (turning.rotation() * before).quaternion();
            studio.place(placement);
        }
        if !response.is_pointer_button_down_on() {
            self.turning = None;
        }

        if with_fingers(&mut camera, ui, rect) {
            self.drag = None;
            self.turning = None;
            self.camera = Some(camera);
            return;
        }
        let is_free = self.drag.is_none() && self.turning.is_none();
        with_pointer(&mut camera, ui, response, is_free);
        self.camera = Some(camera);
        if response.double_clicked() {
            self.fit(studio);
        }
    }
}

/// Two fingers move and zoom the scene, and never turn it or take a part. Returns whether they do.
fn with_fingers(camera: &mut Camera, ui: &Ui, rect: Rect) -> bool {
    let touch = ui.input(|input| input.multi_touch());
    let Some(touch) = touch.filter(|touch| rect.contains(touch.center_pos)) else {
        return false;
    };
    let (right, down) = (touch.translation_delta.x, touch.translation_delta.y);
    camera.pan(f64::from(right), f64::from(down), f64::from(rect.height()));
    camera.zoom(f64::from(touch.zoom_delta));
    true
}

/// Turns, moves and zooms the scene with the pointer. It only turns or moves if nothing else follows the
/// pointer.
fn with_pointer(camera: &mut Camera, ui: &Ui, response: &Response, is_free: bool) {
    let moved = response.drag_delta();
    let (right, down) = (f64::from(moved.x), f64::from(moved.y));
    if moved != vec2(0.0, 0.0) && is_free {
        let shift = ui.input(|input| input.modifiers.shift);
        if response.dragged_by(PointerButton::Primary) && !shift {
            camera.orbit(right, down);
        } else {
            camera.pan(right, down, f64::from(response.rect.height()));
        }
    }
    if response.hovered() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
        camera.zoom(f64::from((scroll * 0.003).exp() * pinch));
    }
}

/// Draws a frame around the scene while the keys go to it.
fn show_focus(ui: &Ui, response: &Response) {
    if response.has_focus() {
        let stroke = egui::Stroke::new(2.0, theme::ACCENT);
        let inside = egui::StrokeKind::Inside;
        let rect = response.rect;
        ui.painter().rect_stroke(rect, 0.0, stroke, inside);
    }
}

/// The parts as they were sliced.
fn models(studio: &Studio) -> Vec<Shape> {
    let models = studio.sliced_models().iter().map(|model| Shape {
        triangles: Arc::clone(&model.triangles),
        place: model.place,
        rotation: Rotation3::IDENTITY,
        color: theme::MUTED,
    });
    models.collect()
}

/// The scene in words, for people who do not see it.
fn describe(studio: &Studio, layers: Option<Layers>) -> String {
    if let Some(Layers {
        sliced, options, ..
    }) = layers
    {
        let [first, last] = options.layers.map(|layer| layer + 1);
        let count = sliced.preview.layers.len();
        return tr(&format!("layers {first} to {last} of {count}"));
    }
    if studio.parts().is_empty() {
        return tr("the empty bed of the machine");
    }
    let parts = studio.parts().iter().map(|part| {
        let name = &part.summary.name;
        let [width, depth, height] = part.measurements.size_mm;
        let [x, y] = part.summary.placement.offset_mm;
        let text = format!(
            "{name} is {width:.1} mm wide, {depth:.1} mm deep and {height:.1} mm high, at X {x:.1} and Y {y:.1} mm"
        );
        tr(&text)
    });
    parts.collect::<Vec<_>>().join("; ")
}

fn aspect(rect: Rect) -> f64 {
    f64::from((rect.width() / rect.height().max(1.0)).max(1e-3))
}

/// A ball around what matters: the parts, or the bed.
fn room(studio: &Studio) -> (Point3, f64) {
    let machine = studio.settings().work_space();
    let [x, y] = [machine.width / 2.0, machine.depth / 2.0];
    let boxes = studio.parts().iter().map(|part| {
        let [dx, dy] = part.summary.placement.offset_mm;
        let [width, depth, height] = part.measurements.size_mm;
        let low = Point3::new(x + dx - width / 2.0, y + dy - depth / 2.0, 0.0);
        let high = low + Vec3::new(width, depth, height);
        Bounds3::from_point(low).union(Bounds3::from_point(high))
    });
    match boxes.reduce(Bounds3::union) {
        Some(all) => (all.center(), 0.7 * all.size().norm()),
        None => (Point3::new(x, y, 0.0), 1.1 * x.max(y)),
    }
}

/// Where a line meets a part.
#[derive(Debug, Clone, Copy)]
struct Hit {
    /// Along the line.
    position: f64,
    point: Point3,
    normal: Vec3,
}

/// The first triangle of the part that a line meets.
///
/// All triangles are tried. That takes about a millisecond for 100,000 of them.
fn pick(part: &Part, place: Point3, ray: InfiniteLine<Point3>) -> Option<Hit> {
    let shift = place - Point3::ORIGIN;
    let line = InfiniteLine::new(ray.origin() - shift, ray.direction())?;
    let hits = part.triangles.iter().filter_map(|corners| {
        let position = line.triangle_crossing(*corners)?;
        (position > 0.0).then_some((position, corners))
    });
    let (position, [a, b, c]) = hits.min_by(|a, b| a.0.total_cmp(&b.0))?;
    let normal = (*b - *a).cross(*c - *a).normalized()?;
    Some(Hit {
        position,
        point: ray.point_at(position),
        normal,
    })
}

#[cfg(test)]
mod tests {
    use slicerin_engine::{Profile, Settings};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn another_machine_stays_in_view() {
        let context = egui::Context::default();
        let (mut view, mut studio) = (View::new(None), Studio::new(Settings::default()));
        for profile in Profile::ALL {
            studio.draft.profile = profile;
            studio.commit_draft();
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                view.show(ui, &mut studio, None);
            });
            output.textures_delta.clear(); // Nothing is drawn here.
            let bed = on_bed(&studio.settings().work_space(), [0.0, 0.0]);
            let [x, y] = view.camera.unwrap().project(bed, 1.0).unwrap();
            assert!(x.abs() < 0.01 && y.abs() < 0.01, "{profile:?}: {x} {y}");
        }
    }
}
