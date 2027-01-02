//! Files of models and scans, in both directions, and the names of objects.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::f64::consts::PI;
use std::fmt::Write as _;
use std::sync::Arc;

use serde_json::{Value, json};
use slicerin_engine::{
    Bytes, ExportFailure, ExportModel, ImportModel, JobFile, JobKind, ListObjects, ModelFormat,
    NamedFile, ObjectId, OpenJob, OperationError, PlaceObject, Placement, PlanObjects,
    RemoveObject, RenameObject, SaveJob, Session, Settings, UndoChange, WriteGcode, scan_surface,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const PLATE: &[u8] = include_bytes!("../../../fixtures/plate.stl");
const TRIO: &[u8] = include_bytes!("../../../fixtures/trio.3mf");

fn call(session: &mut Session, name: &str, request: Value) -> Value {
    let answer = session.call(name, request, &());
    answer.unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn import(session: &mut Session, name: &str, content: &[u8]) {
    let request = ImportModel {
        name: name.to_owned(),
        content: Bytes(content.to_vec()),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap();
}

fn measure(session: &mut Session, object: u32) -> Value {
    call(session, "inspect_object", json!({ "object": object }))
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap()
}

/// Points on an ellipsoid, spread like the seeds of a sunflower, where `is_seen` allows it.
fn ellipsoid(scale: f64, is_seen: impl Fn([f64; 3]) -> bool) -> Vec<u8> {
    const COUNT: u32 = 3000;
    let mut text = String::from("# x y z\n");
    for index in 0..COUNT {
        let height = 1.0 - (2.0 * f64::from(index) + 1.0) / f64::from(COUNT);
        let angle = f64::from(index) * PI * (3.0 - 5.0_f64.sqrt());
        let round = (1.0 - height * height).sqrt();
        let point = [
            10.0 * round * libm::cos(angle),
            8.0 * round * libm::sin(angle),
            6.0 * height,
        ];
        if is_seen(point) {
            let [x, y, z] = point.map(|side| side * scale);
            writeln!(text, "{x} {y} {z}").unwrap();
        }
    }
    text.into_bytes()
}

const VOLUME: f64 = 4.0 / 3.0 * PI * 10.0 * 8.0 * 6.0;

#[test]
fn objects_get_other_names() {
    let mut session = Session::default();
    import(&mut session, "trio.3mf", TRIO);
    let rename = |session: &mut Session, name: &str| {
        let (object, name) = (ObjectId(2), name.to_owned());
        session.run(&RenameObject { object, name }, &())
    };
    let name = |session: &mut Session| {
        let list = call(session, "list_objects", json!({}));
        list["objects"][1]["name"].as_str().unwrap().to_owned()
    };
    let before = name(&mut session);
    rename(&mut session, "  Soporte ñ ").unwrap();
    assert_eq!(name(&mut session), "Soporte ñ");
    // A job keeps it, although the object is still that of its file.
    let job = session.run(&SaveJob {}, &()).unwrap();
    assert_eq!(job.objects[1].name, "trio.3mf");
    let text = serde_json::to_string(&job).unwrap();
    let job: JobFile = serde_json::from_str(&text).unwrap();
    let files = vec![Bytes(TRIO.to_vec())];
    let mut other = Session::default();
    other.run(&OpenJob { job, files }, &()).unwrap();
    assert_eq!(name(&mut other), "Soporte ñ");

    session.run(&UndoChange {}, &()).unwrap();
    assert_eq!(name(&mut session), before);
    for wrong in ["", "  ", &"x".repeat(201)] {
        let error = rename(&mut session, wrong).unwrap_err();
        assert!(matches!(error, OperationError::Name { .. }), "{error}");
    }
    assert_eq!(session.depth(), (1, 1)); // Only the import, and the name that was undone.
}

#[test]
fn imported_and_changed_objects_are_written_and_read_again() {
    let mut session = Session::default();
    import(&mut session, "plate.stl", PLATE);
    let hole = json!({ "name": "hole", "do": { "remove": {
        "shape": { "cylinder": { "radius_mm": 2, "height_mm": 40 } }, "at_mm": [6, 6, -20] } } });
    let changed = call(
        &mut session,
        "edit_object",
        json!({ "object": 1, "steps": [{ "put": { "step": hole } }] }),
    );
    assert!(number(&changed["steps"][1]["volume_change_mm3"]) < -1.0);
    let place = json!({ "object": 1, "placement": { "offset_mm": [30, 0], "scale": [1, 2, 1.5] } });
    call(&mut session, "place_object", place);
    let named = json!({ "object": 1, "name": "Plate <with> \"hole\" & ñ" });
    call(&mut session, "rename_object", named);
    let copy = json!({ "object": 1 });
    call(&mut session, "copy_object", copy);
    let before = measure(&mut session, 1);

    for format in [ModelFormat::ThreeMf, ModelFormat::Stl] {
        let export = |session: &mut Session, objects: Vec<ObjectId>| {
            session.run(&ExportModel { objects, format }, &()).unwrap()
        };
        let one = export(&mut session, vec![ObjectId(1)]);
        assert_eq!(one.triangles as f64, number(&before["triangles"]));
        let name = format!("part.{}", format.extension());
        assert_eq!(ModelFormat::of_file(&name.to_uppercase()), Some(format));
        let mut other = Session::default();
        import(&mut other, &name, &one.content.0);
        let after = measure(&mut other, 1);
        assert_eq!(after["is_closed"], true);
        assert_eq!(after["defects"], json!([]));
        for index in 0..3 {
            let [size, expected] = [&after, &before].map(|found| number(&found["size_mm"][index]));
            assert!((size - expected).abs() < 1e-4, "{size} {expected}");
        }
        let [volume, expected] = [&after, &before].map(|found| number(&found["volume_mm3"]));
        assert!((volume / expected - 1.0).abs() < 1e-5);

        // Without a choice, all of them.
        let all = export(&mut session, Vec::new());
        assert_eq!(all.objects, [ObjectId(1), ObjectId(2)]);
        assert_eq!(all.triangles, 2 * one.triangles);
        let mut other = Session::default();
        import(&mut other, &name, &all.content.0);
        let list = call(&mut other, "list_objects", json!({}));
        let names = list["objects"].as_array().unwrap().iter();
        let names: Vec<_> = names.map(|object| object["name"].clone()).collect();
        if format == ModelFormat::ThreeMf {
            assert_eq!(names[0], "Plate <with> \"hole\" & ñ");
            assert_eq!(names.len(), 2);
        } else {
            assert_eq!(names, ["part.stl"]);
        }
    }
    let nothing = Session::default().run(&ExportModel::default(), &());
    assert_eq!(nothing, Err(OperationError::NoObjects));
}

#[test]
fn a_scan_becomes_an_object_that_can_be_changed() {
    let mut session = Session::default();
    // In metres, which is noticed.
    import(&mut session, "stone.xyz", &ellipsoid(0.001, |_| true));
    let found = measure(&mut session, 1);
    assert_eq!(found["is_closed"], true);
    assert!((number(&found["volume_mm3"]) / VOLUME - 1.0).abs() < 0.02);
    let scan = &found["scans"][0];
    assert_eq!(
        (&scan["points"], &scan["guessed"]),
        (&json!(3000), &json!(0.0))
    );
    assert!(number(&scan["largest_distance_mm"]) < 0.2);

    // Its recipe can be changed like any other one: twice as large, with a flat side.
    let mut recipe = call(&mut session, "get_recipe", json!({ "object": 1 }));
    let mut step = recipe["recipe"]["steps"][0].take();
    step["do"]["add"]["shape"]["scan"]["scale"] = json!({ "unit": 2000 });
    let cut = json!({ "name": "flat side", "do": { "remove": {
        "shape": { "box": { "size_mm": [60, 60, 20] } }, "at_mm": [0, 0, -20] } } });
    let steps = json!([{ "put": { "step": step } }, { "put": { "step": cut } }]);
    let request = json!({ "object": 1, "steps": steps });
    let made = call(&mut session, "edit_object", request);
    let volume = number(&made["measurements"]["volume_mm3"]);
    assert!((volume / (4.0 * VOLUME) - 1.0).abs() < 0.03, "{volume}");

    // The job repeats it exactly, also with the surface from somewhere else.
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let gcode = session.run(&WriteGcode { plan }, &()).unwrap().text;
    let job = session.run(&SaveJob {}, &()).unwrap();
    let files = vec![Bytes(ellipsoid(0.001, |_| true))];
    let open = OpenJob { job, files };
    let mut repeated = Session::default();
    repeated.defer_scans();
    for surface in session.scan_surfaces().unwrap() {
        repeated.add_scan(&surface).unwrap();
    }
    // The part has more steps, which are somebody else's work too.
    let Err(OperationError::NeedsScan(job)) = repeated.run(&open, &()) else {
        panic!("it should not wait");
    };
    assert_eq!(job.kind(), JobKind::Part);
    let part = scan_surface(&job.request(), &job.files(), &()).unwrap();
    repeated.add_scan(&part).unwrap();
    repeated.run(&open, &()).unwrap();
    let plan = repeated.run(&PlanObjects::default(), &()).unwrap().plan;
    assert_eq!(repeated.run(&WriteGcode { plan }, &()).unwrap().text, gcode);
}

#[test]
fn views_from_several_sides_are_joined() {
    let front = ellipsoid(1.0, |[x, _, _]| x > -4.0);
    // The other one was measured from another place.
    let back = ellipsoid(1.0, |[x, _, _]| x < 4.0);
    let back: String =
        String::from_utf8(back)
            .unwrap()
            .lines()
            .skip(1)
            .fold(String::new(), |mut text, line| {
                let mut numbers = line.split(' ').map(|word| word.parse::<f64>().unwrap());
                let [x, y, z] = [(); 3].map(|()| numbers.next().unwrap());
                let (sin, cos) = (libm::sin(0.1), libm::cos(0.1));
                let (x, y) = (cos * x - sin * y + 0.8, sin * x + cos * y - 0.5);
                writeln!(text, "{x} {y} {z}").unwrap();
                text
            });
    let mut together = Session::default();
    let request = ImportModel {
        name: "front.xyz".to_owned(),
        content: Bytes(front.clone()),
        others: vec![NamedFile {
            name: "back.xyz".to_owned(),
            content: Bytes(back.clone().into_bytes()),
        }],
        ..ImportModel::default()
    };
    together.run(&request, &()).unwrap();
    let found = measure(&mut together, 1);
    assert!((number(&found["volume_mm3"]) / VOLUME - 1.0).abs() < 0.03);
    let joined = &found["scans"][0]["alignments"][0];
    assert_eq!(joined["file"], "back.xyz");
    assert!(number(&joined["error_mm"]) < 0.1, "{joined}");

    // One after another gives the same, and says what was missing before.
    let mut later = Session::default();
    import(&mut later, "front.xyz", &front);
    let half = measure(&mut later, 1);
    assert!(number(&half["scans"][0]["guessed"]) > 0.1, "{half}");
    assert!(!half["scans"][0]["gaps"].as_array().unwrap().is_empty());
    let request = ImportModel {
        name: "back.xyz".to_owned(),
        content: Bytes(back.into_bytes()),
        joins: Some(ObjectId(1)),
        ..ImportModel::default()
    };
    later.run(&request, &()).unwrap();
    assert_eq!(measure(&mut later, 1), found);
}

#[test]
fn something_else_can_calculate_the_surface() {
    let content = ellipsoid(1.0, |_| true);
    let request = ImportModel {
        name: "stone.xyz".to_owned(),
        content: Bytes(content.clone()),
        ..ImportModel::default()
    };
    let mut direct = Session::default();
    direct.run(&request, &()).unwrap();
    let mut session = Session::default();
    session.defer_scans();
    let Err(OperationError::NeedsScan(job)) = session.run(&request, &()) else {
        panic!("it should not wait");
    };
    assert!(session.is_untouched());
    let files: Vec<Arc<[u8]>> = job.files();
    let surface = scan_surface(&job.request(), &files, &()).unwrap();
    assert!(scan_surface(&job.request(), &[], &()).is_err());
    for damaged in [&surface[..surface.len() / 2], &[]] {
        let error = session.add_scan(damaged).unwrap_err();
        assert_eq!(error, OperationError::DamagedScan);
    }
    session.add_scan(&surface).unwrap();
    session.run(&request, &()).unwrap();
    assert_eq!(measure(&mut session, 1), measure(&mut direct, 1));
}

#[test]
fn something_else_can_make_a_surface_smooth() {
    let recipe = serde_json::json!({ "name": "stone", "recipe": { "steps": [
        { "name": "stone", "do": { "add": { "shape": { "sphere": { "radius_mm": 8 } } } } },
        { "name": "rough", "do": { "texture": { "pattern": "rough", "size_mm": 2, "depth_mm": 0.2,
            "on": { "around": {} } } } },
        { "name": "smooth", "do": { "smooth": { "size_mm": 3 } } },
    ] } });
    let mut direct = Session::default();
    direct.call("create_object", recipe.clone(), &()).unwrap();
    let mut session = Session::default();
    session.defer_scans();
    let request = serde_json::from_value::<slicerin_engine::CreateObject>(recipe).unwrap();
    let Err(OperationError::NeedsScan(job)) = session.run(&request, &()) else {
        panic!("it should not wait");
    };
    assert!(job.kind() == JobKind::Part && job.files().is_empty());
    let surface = scan_surface(&job.request(), &[], &()).unwrap();
    assert!(session.add_scan(&surface[..surface.len() / 2]).is_err());
    session.add_scan(&surface).unwrap();
    session.run(&request, &()).unwrap();
    assert_eq!(measure(&mut session, 1), measure(&mut direct, 1));
    // Slicing gets the part too, and needs nothing else.
    let job = session.run(&SaveJob {}, &()).unwrap();
    let mut other = Session::default();
    other.defer_scans();
    for known in session.scan_surfaces().unwrap() {
        other.add_scan(&known).unwrap();
    }
    let files = Vec::new();
    other.run(&OpenJob { job, files }, &()).unwrap();
    assert_eq!(measure(&mut other, 1), measure(&mut direct, 1));
}

#[test]
fn a_scan_that_cannot_be_used_is_explained() {
    let mut session = Session::default();
    let mut refuse = |request: ImportModel| session.run(&request, &()).unwrap_err().to_string();
    let request = |name: &str, content: &[u8]| ImportModel {
        name: name.to_owned(),
        content: Bytes(content.to_vec()),
        ..ImportModel::default()
    };
    let few = refuse(request("few.xyz", b"0 0 0\n1 0 0\n0 1 0\n"));
    assert!(few.contains("points"), "{few}");
    let table = refuse(request("table.csv", b"name;price\nnut;3\n"));
    assert!(table.contains("list of points"), "{table}");
    let unit = refuse(ImportModel {
        unit_mm: Some(25.4),
        ..request("plate.stl", PLATE)
    });
    assert!(unit.contains("plate.stl"), "{unit}");
    let photo = include_bytes!("../../../fixtures/photos/00.jpg");
    let lonely = refuse(request("one.jpg", photo));
    assert!(lonely.contains("only 1 of 1 photos"), "{lonely}");
    let phone = refuse(request("one.heic", b"\0\0\0\x18ftypheic\0\0\0\0"));
    assert!(phone.contains("save them as JPEG"), "{phone}");
    let mixed = refuse(ImportModel {
        others: vec![NamedFile {
            name: "plate.stl".to_owned(),
            content: Bytes(PLATE.to_vec()),
        }],
        ..request("one.jpg", photo)
    });
    assert!(mixed.contains("only photos or only points"), "{mixed}");
    let object = refuse(ImportModel {
        joins: Some(ObjectId(3)),
        ..request("stone.xyz", &ellipsoid(1.0, |_| true))
    });
    assert!(object.contains("no object 3"), "{object}");
}

/// Two parts, of which only the skirt around one leaves the bed.
#[test]
fn a_failure_becomes_a_small_case() {
    let mut session = Session::default();
    let bed = session.settings().work_space();
    for (name, content, x) in [
        (
            "plate.stl",
            &include_bytes!("../../../fixtures/plate.stl")[..],
            0.0,
        ),
        (
            "step.stl",
            &include_bytes!("../../../fixtures/step.stl")[..],
            bed.width / 2.0 - 7.0,
        ),
    ] {
        let content = Bytes(content.to_vec());
        let name = name.to_owned();
        let import = ImportModel {
            name,
            content,
            ..ImportModel::default()
        };
        let object = session
            .run(&import, &())
            .unwrap()
            .objects
            .last()
            .unwrap()
            .object;
        let placement = Placement {
            offset_mm: [x, 0.0],
            ..Placement::default()
        };
        let place = PlaceObject { object, placement };
        session.run(&place, &()).unwrap();
    }
    let case = session.run(&ExportFailure {}, &()).unwrap();
    assert!(
        case.is_repeated && case.problem.contains("not safe"),
        "{}",
        case.problem
    );
    // The other part has nothing to do with it, and not all of this one is needed.
    let [width, depth, height] = case.size_mm;
    assert!(
        width < 6.0 && depth < 4.0 && height < 2.4,
        "{:?}",
        case.size_mm
    );

    // Who gets the file finds the same.
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&case.content.0)).unwrap();
    let mut read = |name: &str| {
        let mut content = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_name(name).unwrap(), &mut content).unwrap();
        content
    };
    let job: JobFile = serde_json::from_slice(&read("job.json")).unwrap();
    let settings: Settings = serde_json::from_slice(&read("settings.json")).unwrap();
    assert_eq!(settings, *session.settings());
    assert_eq!(job.settings, settings);
    assert!(
        String::from_utf8(read("readme.txt"))
            .unwrap()
            .contains(&case.problem)
    );
    let files = job
        .files()
        .iter()
        .map(|file| Bytes(read(&file.name)))
        .collect();
    let mut other = Session::default();
    other.run(&OpenJob { job, files }, &()).unwrap();
    let plan = other.run(&PlanObjects::default(), &()).unwrap().plan;
    let error = other
        .run(&WriteGcode { plan }, &())
        .unwrap_err()
        .to_string();
    assert!(error.contains("not safe"), "{error}");

    // Without a failure there is nothing to export.
    let object = session.run(&ListObjects {}, &()).unwrap().objects[1].object;
    session.run(&RemoveObject { object }, &()).unwrap();
    let nothing = session.run(&ExportFailure {}, &());
    assert!(matches!(nothing, Err(OperationError::NoFailure)));
}
