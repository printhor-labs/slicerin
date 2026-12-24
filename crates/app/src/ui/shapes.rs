//! New parts from basic shapes, and the dimensions of the selected one.

use eframe::egui::{DragValue, RichText, Ui};
use serde_json::{Value, json};
use slicerin_engine::{Dimension, Recipe};

use super::card;
use super::help::muted;
use super::settings::tidy;
use crate::language::tr;
use crate::studio::Studio;
use crate::theme;

/// The shapes that the user can start with. An assistant can make any other part.
fn shapes() -> [(&'static str, Value); 5] {
    let recipe = |parameters: Value, name: &str, shape: Value, at: Value| {
        let step = json!({ "name": name, "do": { "add": { "shape": shape, "at_mm": at } } });
        json!({ "parameters": parameters, "steps": [step] })
    };
    let flat = json!([0, 0, 0]);
    let round = |sides: Value| json!({ "extrusion": { "outline": sides, "height_mm": "height" } });
    [
        (
            "Box",
            recipe(
                json!({ "width": 20, "depth": 20, "height": 20 }),
                "box",
                json!({ "box": { "size_mm": ["width", "depth", "height"] } }),
                flat.clone(),
            ),
        ),
        (
            "Cylinder",
            recipe(
                json!({ "diameter": 20, "height": 20 }),
                "cylinder",
                json!({ "cylinder": { "radius_mm": "diameter / 2", "height_mm": "height" } }),
                flat.clone(),
            ),
        ),
        (
            "Cone",
            recipe(
                json!({ "bottom_diameter": 20, "top_diameter": 5, "height": 20 }),
                "cone",
                json!({ "cone": {
                    "bottom_radius_mm": "bottom_diameter / 2",
                    "top_radius_mm": "top_diameter / 2",
                    "height_mm": "height"
                } }),
                flat.clone(),
            ),
        ),
        (
            "Sphere",
            recipe(
                json!({ "diameter": 20 }),
                "sphere",
                json!({ "sphere": { "radius_mm": "diameter / 2" } }),
                json!([0, 0, "diameter / 2"]),
            ),
        ),
        (
            "Prism",
            recipe(
                json!({ "sides": 6, "diameter": 20, "height": 10 }),
                "prism",
                round(
                    json!({ "regular_polygon": { "sides": "sides", "radius_mm": "diameter / 2" } }),
                ),
                flat,
            ),
        ),
    ]
}

/// Buttons for new parts.
pub fn create(ui: &mut Ui, studio: &mut Studio) {
    card(ui, "Make a part", |ui| {
        ui.label(tr("Start with a basic shape and change its dimensions."));
        ui.horizontal_wrapped(|ui| {
            for (name, recipe) in shapes() {
                if ui.button(tr(name)).clicked()
                    && let Ok(recipe) = serde_json::from_value::<Recipe>(recipe)
                {
                    studio.create(&tr(name), recipe);
                }
            }
        });
        muted(ui, "Claude can make any other part in the chat.");
    });
}

/// The dimensions of the selected part. It has none if it comes from a file.
pub fn dimensions(ui: &mut Ui, studio: &mut Studio) {
    let Some(recipe) = studio.recipe() else {
        return;
    };
    card(ui, "Dimensions", |ui| {
        for (name, dimension) in &recipe.parameters {
            let label = tr(&name.replace('_', " "));
            ui.horizontal(|ui| match dimension {
                Dimension::Number(before) => {
                    let label = ui.label(RichText::new(label).color(theme::MUTED));
                    let mut value = *before;
                    // Making the part again takes time, so it waits for the end of the change.
                    let id = ui.scope_id().with(name);
                    if let Some(draft) = ui.data(|data| data.get_temp::<f64>(id)) {
                        value = draft;
                    }
                    let widget = DragValue::new(&mut value)
                        .speed(0.2)
                        .max_decimals(3)
                        .custom_formatter(|value, _| tidy(value).to_string())
                        .update_while_editing(false);
                    let response = ui.add_sized([82.0, 30.0], widget).labelled_by(label.id);
                    let is_done =
                        response.changed() && !response.dragged() || response.drag_stopped();
                    if is_done {
                        ui.data_mut(|data| data.remove_temp::<f64>(id));
                        if value != *before {
                            studio.resize(name, value);
                        }
                    } else if response.changed() {
                        ui.data_mut(|data| data.insert_temp(id, value));
                    }
                }
                Dimension::Calculation(text) => {
                    ui.label(RichText::new(label).color(theme::MUTED));
                    ui.label(format!("= {text}"));
                }
            });
        }
    });
}
