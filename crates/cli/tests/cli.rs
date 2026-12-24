//! Runs the compiled `slicerin` binary as a user would.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn slicerin(args: &[&str], rust_log: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicerin"))
        .args(args)
        .env("RUST_LOG", rust_log)
        .output()
        .expect("the slicerin binary should start")
}

#[test]
fn version_is_printed_to_stdout() {
    let output = slicerin(&["--version"], "off");
    let expected = format!("slicerin {}\n", env!("CARGO_PKG_VERSION"));

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn logs_go_to_stderr_only() {
    let output = slicerin(&[], "debug");
    let message = "no command given";

    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(message));
}

#[test]
fn unknown_arguments_are_rejected() {
    assert!(!slicerin(&["--nonsense"], "off").status.success());
}

const PLATE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/plate.stl");

/// What a successful command prints.
fn printed(args: &[&str]) -> String {
    let output = slicerin(args, "warn");
    let errors = String::from_utf8_lossy(&output.stderr);
    // The test parts are small, so some layers cannot cool. Nothing else may be wrong.
    let mut others = errors
        .lines()
        .filter(|line| !line.contains("less time to cool"));
    assert!(
        output.status.success() && others.next().is_none(),
        "{errors}"
    );
    String::from_utf8(output.stdout).expect("the output is text")
}

#[test]
fn inspect_describes_a_model() {
    let text = printed(&["inspect", PLATE]);
    for line in [
        "size       40.000 x 20.000 x 10.000 mm",
        "triangles  32",
        "vertices   16",
        "volume     7000.000 mm³",
        "closed     yes",
    ] {
        assert!(text.contains(line), "{line} is not in\n{text}");
    }
    assert!(!text.contains("defect"), "{text}");
}

#[test]
fn section_describes_or_draws_a_layer() {
    let args = ["section", PLATE, "--layer", "50"];
    let text = printed(&args);
    for line in [
        "layer      50 of 50",
        "area       700.000 mm²",
        "holes      1",
    ] {
        assert!(text.contains(line), "{line} is not in\n{text}");
    }
    let svg = printed(&[&args[..], &["--svg"]].concat());
    assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
}

#[test]
fn errors_explain_the_problem() {
    let message = |args: &[&str]| {
        let output = slicerin(args, "warn");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    let missing = message(&["section", PLATE, "--layer", "51"]);
    assert!(
        missing.contains("no layer 51: the model has 50"),
        "{missing}"
    );
    let not_a_model = message(&[
        "inspect",
        concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
    ]);
    assert!(
        not_a_model.contains("Cargo.toml: cannot read the STL"),
        "{not_a_model}"
    );
    assert!(message(&["inspect", "nothing.stl"]).contains("cannot open nothing.stl"));
}

const STEP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/step.stl");

/// An empty folder for one test.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&folder); // From an earlier run, if any.
    std::fs::create_dir_all(&folder).expect("the folder can be created");
    folder
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).expect("the file exists")
}

#[test]
fn slice_writes_gcode() {
    let folder = folder("slice");
    let file = |name: &str| folder.join(name);
    let path = |name: &str| file(name).display().to_string();
    let (gcode, job) = (path("part.gcode"), path("part.json"));
    let report = printed(&["slice", STEP, "-o", &gcode, "--save-job", &job]);
    assert!(report.contains("layers     24"), "{report}");
    let written = text(&file("part.gcode"));
    assert!(written.contains("\nG28\n"));
    // Without a file, it goes to standard output.
    assert_eq!(printed(&["slice", STEP]), written);

    // The model is not next to the job, so it must be given.
    let missing = slicerin(&["slice", "--job", &job], "off");
    let message = String::from_utf8_lossy(&missing.stderr).into_owned();
    assert!(message.contains("cannot open") && message.contains("step.stl"));
    assert_eq!(printed(&["slice", "--job", &job, STEP]), written);
    std::fs::copy(STEP, file("step.stl")).expect("the model can be copied");
    assert_eq!(printed(&["slice", "--job", &job]), written);
}

#[test]
fn slice_uses_settings() {
    let folder = folder("settings");
    let path = folder.join("settings.json");
    let settings = path.display().to_string();
    let slice = |content: &str| {
        std::fs::write(&path, content).expect("the settings can be written");
        slicerin(&["slice", STEP, "--settings", &settings], "off")
    };
    let default = printed(&["slice", STEP]);
    let complete = printed(&["settings"]);
    assert_eq!(String::from_utf8_lossy(&slice(&complete).stdout), default);
    let changed = slice(r#"{ "process": { "walls": 3 } }"#);
    assert!(changed.status.success());
    assert_ne!(String::from_utf8_lossy(&changed.stdout), default);
    for (content, expected) in [
        (r#"{ "process": { "wals": 3 } }"#, "unknown field `wals`"),
        (r#"{ "process": { "infill_density": 20 } }"#, "from 0 to 1"),
    ] {
        let output = slice(content);
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && message.contains(expected),
            "{message}"
        );
    }
    assert!(printed(&["settings", "--schema"]).contains("layer_height_mm"));
}

#[test]
fn slice_dumps_its_stages() {
    let folder = folder("dump");
    let path = folder.display().to_string();
    printed(&["slice", STEP, "--dump", &path, "--layer", "3"]);
    let files = std::fs::read_dir(&folder).expect("the folder exists");
    assert_eq!(files.count(), 14);
    assert!(text(&folder.join("layer-0003-walls.svg")).starts_with("<svg"));
    let motion = text(&folder.join("layer-0003-motion.json"));
    assert!(motion.contains("outer_wall"));
}

const TRIO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/trio.3mf");

#[test]
fn a_file_may_have_several_objects() {
    let text = printed(&["inspect", TRIO]);
    for line in [
        "object     1 (Block)",
        "object     2 (Disc)",
        "size       6.000 x 8.000 x 2.000 mm",
    ] {
        assert!(text.contains(line), "{line} is not in\n{text}");
    }
    let section = ["section", TRIO, "--layer", "1", "--object"];
    let text = printed(&[&section[..], &["3"]].concat());
    assert!(text.contains("area       48.000 mm²"), "{text}");
    let output = slicerin(&[&section[..], &["4"]].concat(), "off");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("no object 4: the file has 3"), "{message}");
}

#[test]
fn several_files_are_printed_together() {
    let folder = folder("several");
    let path = |name: &str| folder.join(name).display().to_string();
    let (gcode, job) = (path("all.gcode"), path("all.json"));
    let args = ["slice", STEP, TRIO, PLATE, "-o", &gcode, "--save-job", &job];
    let report = printed(&args);
    assert!(report.contains("layers     50"), "{report}");
    let written = text(&folder.join("all.gcode"));
    // The order of the files does not matter, because they have their names.
    assert_eq!(
        printed(&["slice", "--job", &job, PLATE, STEP, TRIO]),
        written
    );
    let wrong = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/cube.stl");
    let output = slicerin(&["slice", "--job", &job, PLATE, STEP, TRIO, wrong], "off");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("cube.stl is not one of the models"),
        "{message}"
    );
}

#[test]
fn a_part_is_made_from_a_recipe_and_sliced() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("make");
    std::fs::create_dir_all(&folder).expect("the folder can be made");
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let (recipe, job, gcode) = (path("block.json"), path("job.json"), path("block.gcode"));
    let text = r#"{ "parameters": { "width": 20 }, "steps": [
        { "name": "block", "do": { "add": { "shape": { "box": { "size_mm": ["width", 10, 5] } } } } }
    ] }"#;
    std::fs::write(&recipe, text).expect("the recipe can be written");
    let args = ["make", &recipe, "--set", "width=15 * 2", "--save-job", &job];
    let text = printed(&args);
    assert!(text.contains("step       block: +1500.000 mm³"), "{text}");
    assert!(
        text.contains("size       30.000 x 10.000 x 5.000 mm"),
        "{text}"
    );
    printed(&["slice", "--job", &job, "-o", &gcode]);
    let gcode = std::fs::read_to_string(gcode).expect("the G-code was written");
    assert!(gcode.contains("\nG28"));
    assert!(
        !slicerin(&["make", &recipe, "--set", "width"], "off")
            .status
            .success()
    );
}

#[test]
fn models_and_jobs_are_written_for_other_programs() {
    let folder = folder("export");
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let size = |name: &str| {
        let text = printed(&["inspect", &path(name)]);
        text.lines().next().unwrap_or_default().to_owned()
    };
    let (plate, job) = (path("plate.3mf"), path("part.json"));
    let text = printed(&["export", PLATE, "--output", &plate]);
    assert!(text.contains("triangles  32"), "{text}");
    assert_eq!(size("plate.3mf"), "size       40.000 x 20.000 x 10.000 mm");

    let recipe = path("recipe.json");
    let block = r#"{ "parameters": { "width": 30 }, "steps": [
        { "name": "block", "do": { "add": { "shape": { "box": { "size_mm": ["width", 20, 10] } } } } }
    ] }"#;
    std::fs::write(&recipe, block).expect("the folder can be written");
    let direct = path("direct.stl");
    printed(&[
        "make",
        &recipe,
        "--set",
        "width=35",
        "--save-job",
        &job,
        "--export",
        &direct,
    ]);
    printed(&["export", "--job", &job, "-o", &path("job.stl")]);
    assert_eq!(size("direct.stl"), "size       35.000 x 20.000 x 10.000 mm");
    assert_eq!(size("job.stl"), size("direct.stl"));

    let output = slicerin(&["export", PLATE, "-o", &path("plate.obj")], "off");
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !output.status.success() && error.contains(".3mf or .stl"),
        "{error}"
    );
}
