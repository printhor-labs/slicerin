//! How the options of all tools are laid out: names in one column, fields of equal width, and numbers that are easy to read.

use eframe::egui::{self, Align, DragValue, Label, Layout, Response, RichText, Ui, vec2};

use super::settings::tidy;
use crate::language::tr;
use crate::theme;

/// The width of the column with the names, in points.
const NAMES: f32 = 96.0;
/// The width of a field next to its name, in points.
const FIELD: f32 = 92.0;
/// Decimals that people need to see. More only come from calculations.
pub const DECIMALS: usize = 2;

/// A number with its unit.
#[derive(Debug)]
pub struct Number<'a> {
    pub value: &'a mut f64,
    pub unit: &'static str,
    /// How much it changes when the pointer moves by a point.
    pub speed: f64,
    /// The most decimals that are visible.
    pub decimals: usize,
    /// Whether it already changes while it is written.
    pub is_live: bool,
}

impl<'a> Number<'a> {
    pub fn new(value: &'a mut f64, unit: &'static str, speed: f64) -> Self {
        Self {
            value,
            unit,
            speed,
            decimals: DECIMALS,
            is_live: true,
        }
    }

    fn show(self, ui: &mut Ui, width: f32) -> Response {
        let Self {
            value,
            unit,
            speed,
            decimals,
            is_live,
        } = self;
        let before = *value;
        let widget = DragValue::new(value)
            .max_decimals(decimals)
            .custom_formatter(move |value, _| rounded(value, decimals).to_string())
            .update_while_editing(is_live)
            .suffix(unit);
        let response = theme::number(ui, width, speed, widget);
        // Who only looks at the field, and leaves it, does not want to lose the decimals that are not visible.
        if *value != before && *value == rounded(before, decimals) && !response.dragged() {
            *value = before;
        }
        response
    }
}

/// A number as it is shown, without zeros at its end.
fn rounded(value: f64, decimals: usize) -> f64 {
    let unit = [1.0, 10.0, 100.0, 1000.0][decimals.min(3)];
    let rounded = (value * unit).round() / unit;
    // Not "-0".
    if rounded.is_finite() {
        tidy(rounded) + 0.0
    } else {
        value
    }
}

fn name(text: &str) -> RichText {
    RichText::new(tr(text)).color(theme::MUTED)
}

/// Some options with their name on the left. They take more lines if they need them, but stay on the right.
pub fn row<R>(ui: &mut Ui, title: &str, options: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let height = ui.spacing().interact_size.y;
        let layout = Layout::left_to_right(Align::Center);
        ui.allocate_ui_with_layout(vec2(NAMES, height), layout, |ui| {
            ui.set_min_width(NAMES);
            ui.add(Label::new(name(title)).wrap());
        });
        ui.vertical(|ui| ui.horizontal_wrapped(options).inner).inner
    })
    .inner
}

/// A number with its name on the left.
pub fn number(ui: &mut Ui, title: &str, number: Number) -> Response {
    ui.horizontal(|ui| {
        let height = ui.spacing().interact_size.y;
        let layout = Layout::left_to_right(Align::Center);
        let label = ui.allocate_ui_with_layout(vec2(NAMES, height), layout, |ui| {
            ui.set_min_width(NAMES);
            ui.add(Label::new(name(title)).wrap())
        });
        number.show(ui, FIELD).labelled_by(label.inner.id)
    })
    .inner
}

/// Numbers that belong together, side by side and equally wide, with their names above or, if they are only letters, beside. Returns the answer of each one.
pub fn numbers<const N: usize>(ui: &mut Ui, fields: [(&str, bool, Number); N]) -> [Response; N] {
    ui.columns_const(|columns: &mut [Ui; N]| {
        let mut columns = columns.iter_mut();
        fields.map(|(title, is_enabled, number)| {
            // There are as many columns as fields.
            let ui = columns.next().unwrap_or_else(|| unreachable!());
            ui.spacing_mut().item_spacing.y = 2.0;
            let field = ui.add_enabled_ui(is_enabled, |ui| {
                // A letter needs no line of its own.
                if title.len() < 3 {
                    let inline = ui.horizontal(|ui| {
                        let label = ui.label(name(title));
                        let width = ui.available_width();
                        number.show(ui, width).labelled_by(label.id)
                    });
                    return inline.inner;
                }
                let label = ui.add(Label::new(name(title).small()).truncate());
                let width = ui.available_width();
                number.show(ui, width).labelled_by(label.id)
            });
            field.inner
        })
    })
}

/// A button that does something, with the number that it needs at the end of the line.
pub fn action(ui: &mut Ui, text: &str, wanted: Option<(&str, Number)>) -> (bool, bool) {
    let height = ui.spacing().interact_size.y;
    let button = |ui: &mut Ui| {
        let size = vec2((ui.available_width() * 0.48).min(180.0), height);
        let button = egui::Button::new(tr(text)).truncate();
        ui.add_sized(size, button).clicked()
    };
    ui.horizontal(|ui| {
        let is_wanted = button(ui);
        let Some((title, number)) = wanted else {
            return (is_wanted, false);
        };
        let layout = Layout::right_to_left(Align::Center);
        let is_changed = ui.with_layout(layout, |ui| {
            let field = number.show(ui, FIELD);
            let label = ui.add(Label::new(name(title)).truncate());
            field.labelled_by(label.id).changed()
        });
        (is_wanted, is_changed.inner)
    })
    .inner
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn numbers_have_few_decimals() {
        for (value, text) in [
            (31.007_123_456, "31.01"),
            (0.1 + 0.2, "0.3"),
            (-0.001, "0"),
            (12.0, "12"),
        ] {
            assert_eq!(rounded(value, DECIMALS).to_string(), text);
        }
        assert_eq!(rounded(0.075, 3).to_string(), "0.075");
    }
}
