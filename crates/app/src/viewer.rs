//! Only the scene, for a page inside the conversation with an AI client. It shows what the server of
//! `slicerin-mcp` sends, and changes nothing. It has no document, so that it stays small.

use std::sync::Arc;

use eframe::egui::{self, Ui};
use eframe::egui_wgpu::RenderState;
use slicerin_engine::{Bounds3, Point3, Rotation3, Scene, Vec3};

use crate::job::{Sliced, Summary};
use crate::language::{Language, tr};
use crate::theme;
use crate::ui::{
    Room,
    result::{Focus, ResultPage},
};
use crate::view::{Fixed, Layers, Shape, View};

/// The interface of the page.
pub struct Viewer {
    view: View,
    controls: ResultPage,
    fixed: Option<Arc<Fixed>>,
    sliced: Option<Arc<Sliced>>,
}

impl Viewer {
    /// Creates it without a scene.
    pub fn new(context: &egui::Context, graphics: Option<&RenderState>) -> Self {
        theme::apply(context);
        Self {
            view: View::new(graphics),
            controls: ResultPage::default(),
            fixed: None,
            sliced: None,
        }
    }

    /// Uses the language of a tag such as `es-ES`, or English.
    pub fn speak(&mut self, tag: &str) {
        Language::from_tag(tag).unwrap_or_default().select();
    }

    /// Shows a scene. Returns whether the data is one.
    pub fn load(&mut self, data: &[u8]) -> bool {
        let Some(scene) = Scene::from_bytes(data) else {
            return false;
        };
        let parts = scene.parts.into_iter().map(|part| Shape {
            triangles: part.triangles,
            place: part.place,
            rotation: Rotation3::IDENTITY,
            color: theme::MUTED,
        });
        self.fixed = Some(Arc::new(Fixed {
            machine: scene.machine,
            parts: parts.collect(),
        }));
        self.sliced = scene.plan.map(|plan| {
            Arc::new(Sliced {
                summary: Summary {
                    plan: plan.summary,
                    report: plan.report,
                    problem: None,
                },
                preview: plan.preview,
                occurrences: plan.occurrences,
                gcode: Vec::new(),
            })
        });
        if let Some(sliced) = &self.sliced {
            self.controls.reset(sliced);
        }
        self.fit();
        true
    }

    /// Sees all parts.
    fn fit(&mut self) {
        let parts = self.fixed.iter().flat_map(|fixed| &fixed.parts);
        let boxes = parts.filter_map(|part| {
            let shift = part.place - Point3::ORIGIN;
            let corners = part.triangles.iter().flatten();
            let boxes = corners.map(|corner| Bounds3::from_point(*corner + shift));
            boxes.reduce(Bounds3::union)
        });
        if let Some(all) = boxes.reduce(Bounds3::union) {
            self.view.focus(all.center(), 0.6 * all.size().norm());
        }
    }

    /// Draws everything.
    pub fn show(&mut self, ui: &mut Ui) {
        let Some(fixed) = self.fixed.clone() else {
            return;
        };
        let room = Room::of(ui.available_size());
        if let Some(sliced) = &self.sliced {
            egui::Panel::bottom("layers")
                .frame(theme::bar_in(room))
                .show(ui, |ui| {
                    self.controls.navigate(ui, sliced, room);
                    if room != Room::Wide {
                        ui.horizontal_wrapped(|ui| self.controls.model_choice(ui, sliced));
                    }
                });
        }
        let is_all = match self.controls.take_focus() {
            Some(Focus::Place(center, radius)) => {
                self.view.focus(center, radius);
                false
            }
            Some(Focus::Everything) => true,
            None => false,
        };
        let shown = self.sliced.as_ref();
        let shown = shown.map(|sliced| {
            let marks = self.controls.marks(sliced);
            (Arc::clone(sliced), self.controls.visible(sliced), marks)
        });
        let layers = shown.as_ref().map(|(sliced, options, marks)| Layers {
            sliced,
            options: *options,
            marks,
        });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let (response, pointed) = self.view.show_fixed(ui, &fixed, layers);
            if let (Some(place), Some((sliced, ..))) = (pointed, &shown) {
                if response.clicked() {
                    self.controls.reveal(place, sliced);
                    ui.ctx().request_repaint();
                }
                let explain = |ui: &mut Ui| crate::ui::result::explain(ui, place, sliced);
                response.clone().on_hover_ui_at_pointer(explain);
            }
            let is_all = self.directions(ui, response.rect) || is_all;
            if is_all || response.double_clicked() {
                self.fit();
                ui.ctx().request_repaint();
            }
        });
    }

    /// The buttons over the scene. Returns whether the user wants to see everything.
    fn directions(&mut self, ui: &mut Ui, scene: egui::Rect) -> bool {
        let mut is_all = false;
        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(scene.shrink(12.0)));
        over.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding.x = 10.0;
            is_all = ui.button(tr("Fit")).clicked();
            for (name, from) in [("Top", Vec3::Z), ("Front", -Vec3::Y), ("Side", Vec3::X)] {
                if ui.button(tr(name)).clicked() {
                    self.view.look(from);
                }
            }
        });
        is_all
    }
}
