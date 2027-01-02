#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use std::collections::BTreeSet;

use eframe::egui::{self, FontFamily, FontId};

use super::*;

/// The files with texts for the user.
const APP: &[&str] = &[
    include_str!("../lib.rs"),
    include_str!("../studio.rs"),
    include_str!("../photos.rs"),
    include_str!("../chat.rs"),
    include_str!("../claude.rs"),
    include_str!("../web.rs"),
    include_str!("../native.rs"),
    include_str!("../ui/mod.rs"),
    include_str!("../ui/chat.rs"),
    include_str!("../ui/model.rs"),
    include_str!("../ui/photos.rs"),
    include_str!("../ui/printer.rs"),
    include_str!("../ui/result.rs"),
    include_str!("../ui/saved.rs"),
    include_str!("../ui/selection.rs"),
    include_str!("../ui/settings.rs"),
    include_str!("../ui/shapes.rs"),
    include_str!("../ui/tools.rs"),
    include_str!("../view/mod.rs"),
];

/// The files with errors that may reach the user.
const BELOW: &[&str] = &[
    include_str!("../../../engine/src/error.rs"),
    include_str!("../../../engine/src/firmware.rs"),
    include_str!("../../../engine/src/template.rs"),
    include_str!("../../../engine/src/operations/photos.rs"),
    include_str!("../../../engine/src/recipe/expression.rs"),
    include_str!("../../../cut/src/plan.rs"),
    include_str!("../../../mill/src/plan.rs"),
    include_str!("../../../formats/src/drawing.rs"),
    include_str!("../../../formats/src/dxf.rs"),
    include_str!("../../../formats/src/svg.rs"),
    include_str!("../../../formats/src/lib.rs"),
    include_str!("../../../formats/src/ply.rs"),
    include_str!("../../../formats/src/photo.rs"),
    include_str!("../../../formats/src/stl.rs"),
    include_str!("../../../formats/src/three_mf.rs"),
    include_str!("../../../formats/src/xyz.rs"),
    include_str!("../../../reconstruct/src/lib.rs"),
    include_str!("../../../reconstruct/src/photos/object.rs"),
    include_str!("../../../cam/src/planar.rs"),
    include_str!("../../../fdm/src/plan.rs"),
    include_str!("../../../fdm/src/settings.rs"),
    include_str!("../../../motion/src/verify.rs"),
    include_str!("../../../kernel/src/geometry/solid.rs"),
    include_str!("../../../gcode/src/rehearse.rs"),
    include_str!("../../../gcode/src/stream.rs"),
    include_str!("../../../gcode/src/stream/grbl.rs"),
    include_str!("../../../gcode/src/stream/printhor.rs"),
    include_str!("../../../gcode/src/stream/report.rs"),
];

/// Where the warnings of a plan are written.
const WARNINGS: &str = include_str!("../../../cam/src/monitor.rs");

/// Texts that are the same in every language, or that only the program reads.
const SAME: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "NotAllowedError",
    "NotFoundError",
    "AbortError",
    "InvalidStateError",
    "Claude",
    "CARGO_PKG_VERSION",
    "JPEG",
    "JPG",
    "JSON",
    "Grbl",
    "Klipper",
    "Marlin",
    "PLY",
    "PNG",
    "Printhor",
    "STL",
    "SVG",
    "DXF",
    "T{}",
    "Version ",
    "Slicerin",
    "sk-ant-…",
    " X, Y",
    " Z",
    "bottom_diameter / 2",
    "diameter / 2",
    "top_diameter / 2",
    "{} · {} cm³",
    "{} µm",
    "{} mm",
    "{} × {} × {} mm",
    "{} · {} × {} mm",
    "X {}  Y {}  Z {} mm",
    // The two names with it are in the list.
    "{} of all",
    "Key(..)",
    "Server(..)",
    "SignIn",
    "Slicerin",
    "X",
    "Y",
    "Z",
    "MachineSettings",
    "MaterialSettings",
    "ProcessSettings",
    "LaserMachine",
    "SheetSettings",
    "CutProcess",
    "MillMachine",
    "StockSettings",
    "CutterSettings",
    "FinisherSettings",
    "DrillSettings",
    "MillProcess",
];

/// The text literals of Rust code without its tests and comments, with `{}` for each gap, and what
/// stands before each one.
fn literals(source: &str) -> Vec<(String, String)> {
    let code = source.split("#[cfg(test)]\nmod tests").next().unwrap();
    let lines = code
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    let code = lines.collect::<Vec<_>>().join("\n");
    let mut found = Vec::new();
    let mut before = String::new();
    let mut letters = code.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter == '\'' && letters.peek() == Some(&'"') {
            letters.next();
            continue;
        }
        if letter != '"' {
            before.push(letter);
            continue;
        }
        let mut text = String::new();
        let mut depth = 0;
        while let Some(letter) = letters.next() {
            match letter {
                '"' => break,
                '\\' => match letters.next() {
                    Some('n') => text.push('\n'),
                    Some('\n') => while letters.next_if(|c| c.is_whitespace()).is_some() {},
                    Some(other) => text.push(other),
                    None => {}
                },
                '{' => {
                    depth += 1;
                    text.push('{');
                }
                '}' => {
                    depth -= 1;
                    text.push('}');
                }
                _ if depth > 0 => {}
                other => text.push(other),
            }
        }
        found.push((std::mem::take(&mut before), text));
    }
    found
}

/// All texts that need a translation.
fn needed() -> BTreeSet<String> {
    let mut needed = BTreeSet::new();
    for source in APP {
        for (before, text) in literals(source) {
            let before = before.trim_end();
            let is_shown = before.ends_with("tr(") || before.ends_with("tr(&format!(");
            let is_sentence = text.starts_with(|c: char| c.is_ascii_uppercase());
            let is_internal = [
                "id_salt(",
                "Id::unique(",
                "Panel::top(",
                "Panel::bottom(",
                "Panel::left(",
                "Panel::right(",
                "HERE: &str =",
                ".expect(",
            ]
            .iter()
            .any(|end| before.ends_with(end))
                || before
                    .rfind("tracing::")
                    .is_some_and(|start| !before[start..].contains(';'))
                || before.ends_with(".ok_or(");
            let has_words = text.replace("{}", "").trim().contains(' ');
            if !is_internal && (is_shown || is_sentence || has_words) {
                needed.insert(text);
            }
        }
    }
    for source in BELOW {
        for (before, text) in literals(source) {
            if before.trim_end().ends_with("#[error(") {
                needed.insert(text);
            }
        }
    }
    let warnings = literals(WARNINGS).into_iter();
    needed.extend(
        warnings
            .map(|(_, text)| text)
            .filter(|text| text.contains(' ')),
    );
    needed.extend(crate::ui::texts());
    let tools = crate::assistant::chat_tools().into_iter();
    needed.extend(tools.map(|tool| tool.name.replace('_', " ")));
    // Codes such as `G28`.
    let is_code = |text: &str| {
        let number = text.strip_prefix(['G', 'M']);
        number.is_some_and(|number| number.parse::<u32>().is_ok())
    };
    needed.retain(|text| {
        let letters = text.replace("{}", "");
        letters.contains(|c: char| c.is_alphabetic())
            && !is_code(text)
            && !SAME.contains(&text.as_str())
    });
    needed
}

#[test]
fn every_text_has_a_translation() {
    let known: BTreeSet<_> = es::TEXTS.iter().map(|(text, _)| *text).collect();
    let needed = needed();
    let missing = needed.iter().filter(|text| !known.contains(text.as_str()));
    let missing: Vec<_> = missing.map(|text| format!("{text:?}")).collect();
    assert!(
        missing.is_empty(),
        "missing in es.rs:\n{}",
        missing.join("\n")
    );
}

#[test]
fn translations_keep_the_gaps_and_have_glyphs() {
    let context = egui::Context::default();
    let mut texts = BTreeSet::new();
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        ui.ctx().fonts_mut(|fonts| {
            for (text, translation) in es::TEXTS {
                assert!(texts.insert(*text), "{text} is there twice");
                let gaps = |text: &str| text.matches("{}").count();
                assert_eq!(gaps(text), gaps(translation), "{text}");
                let font = FontId::new(14.0, FontFamily::Proportional);
                for symbol in translation.chars().filter(|symbol| *symbol != '\n') {
                    assert!(fonts.has_glyph(&font, symbol), "{symbol} in {translation}");
                }
            }
        });
    });
    // Nothing is drawn here.
    output.textures_delta.clear();
}

#[test]
fn texts_inside_others_are_translated_and_names_are_not() {
    Language::Spanish.select();
    let translated = [
        "Slice",
        "3 parts on the bed",
        "of 12",
        "step.stl is on the bed.",
        "photo of a cat.stl is on the bed.",
        "a.stl: cannot read the STL file: the file has more than 5 triangles, the maximum allowed",
        "something new",
    ]
    .map(tr);
    Language::English.select();
    assert_eq!(
        translated,
        [
            "Laminar",
            "3 piezas en la cama",
            "de 12",
            "step.stl está en la cama.",
            "photo of a cat.stl está en la cama.",
            "a.stl: no se puede leer el archivo STL: el archivo tiene más de 5 triángulos, el máximo permitido",
            "something new",
        ]
    );
    assert_eq!(tr("Slice"), "Slice");
}

#[test]
fn a_tag_gives_the_language() {
    for (tag, language) in [
        ("es", Some(Language::Spanish)),
        ("es-419", Some(Language::Spanish)),
        ("es_ES.UTF-8", Some(Language::Spanish)),
        ("EN-gb", Some(Language::English)),
        ("est", None),
        ("fr-FR", None),
        ("", None),
    ] {
        assert_eq!(Language::from_tag(tag), language, "{tag}");
    }
}
