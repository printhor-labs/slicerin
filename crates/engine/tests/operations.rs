//! Operations as a client uses them.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use slicerin_engine::{
    AdjustSettings, Alternative, ArrangeBy, ArrangeObjects, Bytes, ChangeSettings, ChooseSupports,
    CompareAlternatives, CreateDocument, DrawLayer, DrawObjects, Effect, ForgetTool, ImportModel,
    InspectObject, KeepTool, KeptTool, LayObject, ListObjects, ListOverhangs, ListTools,
    Measurements, Monitor, NewPlacement, ObjectId, OpenJob, OperationError, PlaceObject, Placement,
    PlanId, PlanObjects, Point2, Preview, Profile, RedoChange, RemoveObject, SaveJob,
    SectionObject, Session, Settings, SuggestOrientations, SupportChoice, ToolLibrary, ToolPlace,
    TurnObject, UndoChange, UseTool, VerifyPlan, WriteGcode, catalogue,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const STEP: &[u8] = include_bytes!("../../../fixtures/step.stl");
/// Two blocks, one of them turned, and a disc between them.
const TRIO: &[u8] = include_bytes!("../../../fixtures/trio.3mf");

fn import(session: &mut Session, name: &str) -> ObjectId {
    let request = ImportModel {
        name: name.to_owned(),
        content: Bytes(STEP.to_vec()),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap().objects[0].object
}

fn objects(session: &mut Session) -> Vec<(u32, String)> {
    let list = session.run(&ListObjects {}, &()).unwrap().objects;
    list.into_iter().map(|o| (o.object.0, o.name)).collect()
}

fn with_walls(walls: u32) -> ChangeSettings {
    let mut settings = Settings::default();
    settings.process.walls = walls;
    ChangeSettings { settings }
}

#[test]
fn every_operation_is_described() {
    let all = catalogue();
    let names: BTreeSet<_> = all.iter().map(|entry| entry.name).collect();
    assert_eq!(names.len(), all.len());
    for entry in &all {
        assert!(entry.summary.ends_with('.'), "{}", entry.name);
        for schema in [&entry.request, &entry.response] {
            assert_described(entry.name, schema.as_value());
        }
    }
    let effect = |name| all.iter().find(|entry| entry.name == name).unwrap().effect;
    assert_eq!(effect("inspect_object"), Effect::ReadOnly);
    assert_eq!(effect("import_model"), Effect::Undoable);
    assert_eq!(effect("open_job"), Effect::Destructive);
}

/// All fields must have a description, at any depth.
fn assert_described(operation: &str, schema: &serde_json::Value) {
    if let Some(properties) = schema.get("properties").and_then(|p| p.as_object()) {
        for (name, property) in properties {
            // The only property of a choice says which one it is, and is described with it.
            let is_choice = properties.len() == 1 && schema.get("description").is_some();
            let is_described = property.get("description").is_some() || is_choice;
            assert!(is_described, "{operation}: `{name}` has no description");
        }
    }
    match schema {
        serde_json::Value::Object(map) => {
            map.values()
                .for_each(|value| assert_described(operation, value));
        }
        serde_json::Value::Array(list) => {
            list.iter()
                .for_each(|value| assert_described(operation, value));
        }
        _ => {}
    }
}

#[test]
fn changes_can_be_undone_and_repeated() {
    let mut session = Session::default();
    let first = import(&mut session, "a.stl");
    let second = import(&mut session, "b.stl");
    session.run(&with_walls(5), &()).unwrap();
    session.run(&RemoveObject { object: first }, &()).unwrap();
    assert_eq!(objects(&mut session), [(2, "b.stl".to_owned())]);
    let end = session.clone();

    for _ in 0..4 {
        session.run(&UndoChange {}, &()).unwrap();
    }
    assert_eq!(objects(&mut session), []);
    let error = session.run(&UndoChange {}, &()).unwrap_err();
    assert_eq!(error, OperationError::NothingToUndo);
    for _ in 0..4 {
        session.run(&RedoChange {}, &()).unwrap();
    }
    assert_eq!(session, end);
    let error = session.run(&RedoChange {}, &()).unwrap_err();
    assert_eq!(error, OperationError::NothingToRedo);

    // Identifiers are not used again.
    session.run(&RemoveObject { object: second }, &()).unwrap();
    assert_eq!(import(&mut session, "c.stl"), ObjectId(3));
}

#[test]
fn a_new_change_forgets_what_was_undone() {
    let mut session = Session::default();
    session.run(&with_walls(5), &()).unwrap();
    session.run(&UndoChange {}, &()).unwrap();
    session.run(&with_walls(7), &()).unwrap();
    assert!(session.run(&RedoChange {}, &()).is_err());
    // The same settings again are not a change.
    let done = session.run(&with_walls(7), &()).unwrap();
    assert_eq!((done.undoable, done.redoable), (1, 0));
    let done = session.run(&CreateDocument {}, &()).unwrap();
    assert_eq!((done.undoable, session.settings().process.walls), (0, 2));
}

#[test]
fn errors_tell_what_would_be_accepted() {
    let mut session = Session::default();
    let error = session.run(&PlanObjects::default(), &()).unwrap_err();
    assert_eq!(error, OperationError::NoObjects);
    let missing = InspectObject {
        object: ObjectId(9),
    };
    let message = |error: OperationError| error.to_string();
    let error = session.run(&missing, &()).unwrap_err();
    assert_eq!(
        message(error),
        "there is no object 9; the document has none"
    );
    import(&mut session, "a.stl");
    let error = session.run(&missing, &()).unwrap_err();
    assert_eq!(message(error), "there is no object 9; the document has 1");

    let before = session.clone();
    let mut settings = Settings::default();
    settings.process.infill_density = 20.0;
    let error = session.run(&ChangeSettings { settings }, &()).unwrap_err();
    let expected = "`process.infill_density` must be from 0 to 1, but it is 20";
    assert_eq!(message(error), expected);
    assert_eq!(session, before);

    let verify = VerifyPlan { plan: PlanId(1) };
    let error = session.run(&verify, &()).unwrap_err();
    assert_eq!(
        message(error),
        "there is no plan 1: nothing was planned yet"
    );
    for expected in 1..=2 {
        let planned = session.run(&PlanObjects::default(), &()).unwrap();
        assert_eq!(planned.plan, PlanId(expected));
    }
    let error = session.run(&verify, &()).unwrap_err();
    let expected = "there is no plan 1: only the latest one, 2, is kept";
    assert_eq!(message(error), expected);
}

#[test]
fn a_wrong_job_is_rejected() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let job = session.run(&SaveJob {}, &()).unwrap();
    let before = session.clone();
    let good = OpenJob {
        job,
        files: vec![Bytes(STEP.to_vec())],
    };
    let mut open = |change: &dyn Fn(&mut OpenJob)| {
        let mut request = good.clone();
        change(&mut request);
        session.run(&request, &()).unwrap_err()
    };
    let error = open(&|request| request.job.version = 2);
    assert!(matches!(error, OperationError::JobVersion { .. }));
    let error = open(&|request| request.files.clear());
    assert!(matches!(error, OperationError::JobFiles { given: 0, .. }));
    // The header of an STL file does not matter to the shape, but it does here.
    let error = open(&|request| request.files[0].0[0] ^= 1);
    assert!(matches!(error, OperationError::JobContent { .. }));
    let error = open(&|request| {
        request.job.objects.extend_from_within(..);
    });
    assert!(matches!(error, OperationError::JobIdentifier { .. }));
    let error = open(&|request| request.job.objects[0].id = ObjectId(u32::MAX));
    assert!(matches!(error, OperationError::JobIdentifier { .. }));
    assert_eq!(session, before);
}

#[test]
fn an_unsafe_plan_is_not_written() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let mut settings = Settings::default();
    // The part fits, but not the skirt.
    settings.machine.bed_width_mm = 15.0;
    settings.machine.bed_depth_mm = 15.0;
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let error = session.run(&VerifyPlan { plan }, &()).unwrap_err();
    assert!(matches!(error, OperationError::Unsafe(_)), "{error}");
    assert!(error.to_string().contains("cannot reach"), "{error}");
    // Each kind of problem is only told once.
    assert_eq!(error.to_string().lines().count(), 1, "{error}");

    // Nothing moves before the first problem.
    let OperationError::Unsafe(problems) = error else {
        unreachable!()
    };
    let shown = session.preview_until_problem(plan, &problems, &());
    assert!(shown.unwrap().is_none());
    assert!(session.run(&WriteGcode { plan }, &()).is_err());
}

#[test]
fn an_unsafe_plan_is_shown_until_it_fails() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let mut settings = Settings {
        profile: Profile::Mill,
        ..Settings::default()
    };
    // The holder comes down to the material.
    for (length, cutting) in [
        (
            &mut settings.mill.cutter.length_mm,
            &mut settings.mill.cutter.cutting_length_mm,
        ),
        (
            &mut settings.mill.finisher.length_mm,
            &mut settings.mill.finisher.cutting_length_mm,
        ),
    ] {
        (*length, *cutting) = (4.0, 3.0);
    }
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let error = session.run(&VerifyPlan { plan }, &()).unwrap_err();
    let OperationError::Unsafe(problems) = error else {
        panic!("{error}");
    };
    let shown = session.preview_until_problem(plan, &problems, &());
    let (report, preview) = shown.unwrap().unwrap();
    assert!(!preview.is_empty() && report.duration_s > 0.0);
    assert_eq!(preview.layers.last(), Some(&preview.len()));
    let first = problems.iter().filter_map(|one| one.first_step()).min();
    assert!(preview.movements.len() < first.unwrap());
    assert!(session.run(&WriteGcode { plan }, &()).is_err());
}

#[test]
fn a_section_uses_the_settings_unless_told_otherwise() {
    let mut session = Session::default();
    let mut section = SectionObject {
        object: import(&mut session, "a.stl"),
        layer: 1,
        layer_height_mm: None,
        first_layer_height_mm: None,
        draw: false,
    };
    let found = session.run(&section, &()).unwrap();
    assert_eq!((found.layers, found.svg), (24, None));
    assert!((found.area_mm2 - 96.0).abs() < 1e-3);
    section.layer_height_mm = Some(0.4);
    section.first_layer_height_mm = Some(0.4);
    section.layer = 12;
    section.draw = true;
    let found = session.run(&section, &()).unwrap();
    assert_eq!(found.layers, 12);
    assert!((found.area_mm2 - 40.0).abs() < 1e-3);
    assert!(found.svg.unwrap().starts_with("<svg"));
}

#[test]
fn a_cancelled_plan_keeps_the_previous_one() {
    struct Impatient;
    impl Monitor for Impatient {
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let error = session
        .run(&PlanObjects::default(), &Impatient)
        .unwrap_err();
    assert_eq!(error.to_string(), "the job was cancelled");
    assert!(session.run(&VerifyPlan { plan }, &()).is_ok());
}

fn measure(session: &mut Session, object: ObjectId) -> Measurements {
    session.run(&InspectObject { object }, &()).unwrap()
}

#[test]
fn an_object_is_moved_turned_and_scaled() {
    let mut session = Session::default();
    let object = import(&mut session, "a.stl");
    let before = measure(&mut session, object);
    // A quarter turn about X, with a quaternion that is not normalised.
    let placement = Placement {
        offset_mm: [30.0, -20.0],
        rotation: [2.0, 2.0, 0.0, 0.0],
        scale: [2.0, 1.0, 1.0],
    };
    let place = PlaceObject { object, placement };
    let done = session.run(&place, &()).unwrap();
    assert_eq!((done.undoable, done.redoable), (2, 0));
    assert_eq!(session.run(&place, &()).unwrap(), done);
    let after = measure(&mut session, object);
    let [x, y, z] = before.size_mm;
    for (found, expected) in after.size_mm.into_iter().zip([2.0 * x, z, y]) {
        assert!((found - expected).abs() < 1e-9, "{found} {expected}");
    }
    let volumes = [before, after].map(|found| found.volume_mm3.unwrap());
    assert!((volumes[1] - 2.0 * volumes[0]).abs() < 1e-6);

    // It is drawn around its own middle, and printed where it stands.
    let corners = session.triangles(object).unwrap();
    let lowest = corners.as_flattened().iter().map(|corner| corner.z);
    assert_eq!(lowest.fold(f64::INFINITY, f64::min), 0.0);
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    let preview = session.preview(plan.plan).unwrap();
    assert_eq!(preview.layers.len(), plan.layers);
    assert_eq!(preview.layers.last(), Some(&preview.len()));
    // Each layer has the material of its height.
    let mut start = 0;
    for (index, &end) in preview.layers.iter().enumerate() {
        let pieces = preview.pieces.chunks(Preview::STRIDE);
        let layer = pieces.skip(start).take(end as usize - start);
        let mut beads = layer.filter(|piece| piece[9] < Preview::TRAVEL as f32);
        let top = 0.2 * (index + 1) as f32;
        assert!(beads.clone().count() > 0);
        assert!(beads.all(|bead| (bead[5] - top).abs() < 1e-3), "{index}");
        start = end as usize;
    }
    let walls = preview.pieces.chunks(Preview::STRIDE);
    let walls: Vec<_> = walls.filter(|piece| piece[9] == 0.0).collect();
    let middle = |axis: usize| {
        let ends = walls
            .iter()
            .flat_map(|piece| [piece[axis], piece[axis + 3]]);
        let range = ends.fold((f32::MAX, f32::MIN), |(low, high), value| {
            (low.min(value), high.max(value))
        });
        f64::from(range.0 + range.1) / 2.0
    };
    assert!((middle(0) - 140.0).abs() < 1e-3, "{}", middle(0));
    assert!((middle(1) - 90.0).abs() < 1e-3, "{}", middle(1));
}

#[test]
fn a_diagnostic_leads_to_a_bead_of_its_layer() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    let preview = session.preview(plan.plan).unwrap();
    let occurrences = session.occurrences(plan.plan).unwrap();
    // Many layers are too short. That is one place, but each layer has its own occurrence.
    assert_eq!(plan.diagnostics[0].places.len(), 1);
    let place = &plan.diagnostics[0].places[0];
    assert_eq!(occurrences.len(), place.last_layer + 1 - place.first_layer);
    assert!(occurrences.len() > 1);
    let bead = |movement: usize| {
        let piece = preview.movements[movement].pieces as usize - 1;
        let numbers = &preview.pieces[piece * Preview::STRIDE..][..Preview::STRIDE];
        assert!(numbers[9] < Preview::TRAVEL as f32);
        numbers.to_vec()
    };
    for (layer, occurrence) in (place.first_layer - 1..).zip(occurrences) {
        let found = occurrence.diagnostic;
        assert_eq!((found.layer, occurrence.place), (layer, Some(0)));
        assert!(found.evidence.is_some());
        // It is a corner of the outline: the outer wall is the nearest bead.
        let movement = preview.movement_near(&found);
        assert!(preview.movements_of(layer).contains(&movement));
        assert_eq!(bead(movement)[9], 0.0, "layer {layer}");
        let ends = [preview.floor(layer), preview.top(layer)];
        for (end, count) in ends.into_iter().zip(layer..) {
            assert!((end - 0.2 * count as f64).abs() < 1e-5, "{end}");
        }
    }
    // Something else is nearer to the middle, but only the infill is inside.
    let mut found = occurrences[occurrences.len() - 1].diagnostic;
    let mut movements = preview.movements_of(found.layer);
    let infill = movements.find(|movement| {
        let piece = preview.movements[*movement].pieces as usize - 1;
        let kind = preview.pieces[piece * Preview::STRIDE + 9];
        preview.length(*movement) > 0.5 && (kind == 2.0 || kind == 3.0)
    });
    let inside = bead(infill.unwrap());
    let middle = [0, 1].map(|axis| f64::from(inside[axis] + inside[axis + 3]) / 2.0);
    found.position = Point2::new(middle[0], middle[1]);
    found.size = Some([0.02, 0.02]);
    assert_eq!(Some(preview.movement_near(&found)), infill);
}

/// Someone who follows a printer sees the nozzle where the last command took it.
#[test]
fn each_line_of_the_gcode_has_its_place_in_the_preview() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    let (gcode, preview) = session.write_with_preview(plan.plan).unwrap();
    let mut at = [None; 3];
    let mut count = 0;
    for (number, line) in (1..).zip(gcode.text.lines()) {
        let code = line.split(';').next().unwrap();
        if !["G0 ", "G1 "].iter().any(|start| code.starts_with(start)) {
            continue;
        }
        for word in code.split_whitespace() {
            for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                if let Some(value) = word.strip_prefix(name) {
                    at[axis] = Some(value.parse::<f64>().unwrap());
                }
            }
        }
        let [Some(x), Some(y), Some(z)] = at else {
            continue;
        };
        let moment = preview.moment_at(preview.time_after(number));
        let nozzle = preview.position(moment).unwrap();
        let distance = nozzle.distance(slicerin_kernel::Point3::new(x, y, z));
        // Between the lines of the same movement, the place is only estimated.
        let is_end = preview.movements.iter().any(|one| one.lines[1] == number);
        let limit = if is_end { 0.01 } else { 0.1 };
        assert!(
            distance < limit,
            "line {number}: {line}, {distance} mm away"
        );
        count += 1;
    }
    assert!(count > 100);
}

#[test]
fn a_print_can_be_followed() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    let report = session.run(&VerifyPlan { plan: plan.plan }, &()).unwrap();
    let preview = session.preview(plan.plan).unwrap();
    let (gcode, mut same) = session.write_with_preview(plan.plan).unwrap();
    // Without the G-code, its lines are not known.
    assert!(
        same.movements
            .iter()
            .all(|one| one.lines[0] <= one.lines[1])
    );
    for movement in &mut same.movements {
        movement.lines = [0, 0];
    }
    assert_eq!(same, preview);
    assert_eq!(
        gcode,
        session.run(&WriteGcode { plan: plan.plan }, &()).unwrap()
    );
    assert_eq!(preview.clock.duration(), report.duration_s);

    // The layers share out all movements.
    let mut next = 0;
    for layer in 0..plan.layers {
        let range = preview.movements_of(layer);
        assert!(range.start == next && !range.is_empty());
        next = range.end;
    }
    assert_eq!(next, preview.movements.len());

    // No movement is faster than requested, and long ones almost reach that speed.
    let mut fastest: f64 = 0.0;
    for (index, movement) in preview.movements.iter().enumerate() {
        let first = (movement.pieces as usize - 1) * Preview::STRIDE;
        let requested = f64::from(preview.pieces[first + 8]);
        let share = preview.average_speed(index) / requested;
        assert!(share > 0.0 && share < 1.0 + 1e-6, "{index}: {share}");
        fastest = fastest.max(share);
        // At its end, both ways to advance agree.
        let done = preview.moment_after(index + 1);
        let position = preview.position(done).unwrap();
        let late = preview.moment_at(movement.end - 1e-7);
        assert!(
            preview.position(late).unwrap().distance(position) < 1e-3,
            "{index}"
        );
        assert_eq!(late.movement, index);
    }
    assert!(fastest > 0.8, "{fastest}");

    // The nozzle never jumps: the machine allows 200 mm/s on X and Y, and 10 mm/s on Z.
    let step = 0.01;
    let count = (preview.clock.duration() / step) as usize;
    let positions = (0..count).map(|i| preview.moment_at(i as f64 * step));
    let positions: Vec<_> = positions.map(|at| preview.position(at).unwrap()).collect();
    let longest = positions.windows(2).map(|pair| pair[0].distance(pair[1]));
    let longest = longest.fold(0.0, f64::max);
    assert!(longest < 200.0 * 2.0_f64.sqrt() * step, "{longest}");

    // The fan starts with the second layer. Travels with the filament pulled back wait first.
    let second = preview.movements_of(1).start;
    assert_eq!(preview.tools_during(second - 1).fan, 0.0);
    assert_eq!(preview.tools_during(second + 1).fan, 1.0);
    let retraction = preview.changes.iter().rposition(|c| c.tools.is_retracted);
    let last = preview.movements.last().unwrap();
    assert!(
        retraction.is_some()
            && preview
                .tools_during(preview.movements.len() - 1)
                .is_retracted
    );
    assert_eq!(preview.tools_at(last.end).nozzle_c, 0.0);
    let waits = preview
        .changes
        .iter()
        .filter(|change| change.time > 0.0 && preview.moment_at(change.time + 1e-4).is_waiting);
    assert!(waits.count() > 0);
}

#[test]
fn a_job_keeps_the_placement() {
    let mut session = Session::default();
    let object = import(&mut session, "a.stl");
    let job = session.run(&SaveJob {}, &()).unwrap();
    // Jobs of parts that were not moved are as before.
    assert!(!serde_json::to_string(&job).unwrap().contains("placement"));
    let placement = Placement {
        offset_mm: [5.0, 0.0],
        rotation: [0.9, 0.1, 0.3, -0.2],
        scale: [1.1; 3],
    };
    let place = PlaceObject { object, placement };
    session.run(&place, &()).unwrap();
    let write = |session: &mut Session| {
        let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
        session.run(&WriteGcode { plan }, &()).unwrap().text
    };
    let expected = write(&mut session);
    let job = session.run(&SaveJob {}, &()).unwrap();
    let job = serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap();
    let files = vec![Bytes(STEP.to_vec())];
    let mut again = Session::default();
    again.run(&OpenJob { job, files }, &()).unwrap();
    assert_eq!(write(&mut again), expected);
}

#[test]
fn a_side_can_lie_on_the_bed() {
    let mut session = Session::default();
    let object = import(&mut session, "a.stl");
    let [x, y, z] = measure(&mut session, object).size_mm;
    let down = [3.0, 0.0, 0.0];
    session.run(&LayObject { object, down }, &()).unwrap();
    let found = measure(&mut session, object).size_mm;
    for (found, expected) in found.into_iter().zip([z, y, x]) {
        assert!((found - expected).abs() < 1e-9, "{found} {expected}");
    }
    let down = [0.0; 3];
    let error = session.run(&LayObject { object, down }, &()).unwrap_err();
    assert_eq!(error, OperationError::NoDirection);
}

#[test]
fn a_wrong_placement_is_rejected() {
    let mut session = Session::default();
    let object = import(&mut session, "a.stl");
    let before = session.clone();
    let wrong: [fn(&mut Placement); 4] = [
        |placement| placement.scale[1] = 0.0,
        |placement| placement.scale[2] = -1.0,
        |placement| placement.rotation = [0.0; 4],
        |placement| placement.offset_mm[0] = f64::NAN,
    ];
    for change in wrong {
        let mut placement = Placement::default();
        change(&mut placement);
        let place = PlaceObject { object, placement };
        let error = session.run(&place, &()).unwrap_err();
        assert!(matches!(error, OperationError::Settings(_)), "{error}");
        assert_eq!(session, before);
    }
}

#[test]
fn a_part_outside_the_machine_is_noticed() {
    let mut session = Session::default();
    let object = import(&mut session, "a.stl");
    assert!(measure(&mut session, object).is_inside_machine);
    for (offset, scale) in [([200.0, 0.0], 1.0), ([0.0, -200.0], 1.0), ([0.0; 2], 100.0)] {
        let placement = Placement {
            offset_mm: offset,
            scale: [scale; 3],
            ..Placement::default()
        };
        let place = PlaceObject { object, placement };
        session.run(&place, &()).unwrap();
        assert!(!measure(&mut session, object).is_inside_machine);
    }
}

#[test]
fn an_import_can_replace_an_object_in_one_change() {
    let mut session = Session::default();
    let first = import(&mut session, "a.stl");
    let mut request = ImportModel {
        name: "b.stl".to_owned(),
        content: Bytes(STEP.to_vec()),
        replaces: Some(first),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap();
    assert_eq!(objects(&mut session), [(2, "b.stl".to_owned())]);
    session.run(&UndoChange {}, &()).unwrap();
    assert_eq!(objects(&mut session), [(1, "a.stl".to_owned())]);
    request.replaces = Some(ObjectId(7));
    assert!(session.run(&request, &()).is_err());
}

fn import_trio(session: &mut Session) -> Vec<ObjectId> {
    let request = ImportModel {
        name: "trio.3mf".to_owned(),
        content: Bytes(TRIO.to_vec()),
        ..ImportModel::default()
    };
    let added = session.run(&request, &()).unwrap().objects;
    assert!(
        added
            .iter()
            .all(|object| object.file.as_deref() == Some("trio.3mf"))
    );
    added.iter().map(|object| object.object).collect()
}

/// The boxes of all objects on the bed: the middle and the size.
fn boxes(session: &mut Session) -> Vec<([f64; 2], [f64; 2])> {
    let list = session.run(&ListObjects {}, &()).unwrap().objects;
    let boxes = list.into_iter().map(|summary| {
        let [width, depth, _] = measure(session, summary.object).size_mm;
        (summary.placement.offset_mm, [width, depth])
    });
    boxes.collect()
}

/// The smallest distance between two boxes, along one of the axes.
fn smallest_gap(boxes: &[([f64; 2], [f64; 2])]) -> f64 {
    let mut smallest = f64::INFINITY;
    for (index, (a, a_size)) in boxes.iter().enumerate() {
        for (b, b_size) in &boxes[..index] {
            let gap = |i: usize| (a[i] - b[i]).abs() - (a_size[i] + b_size[i]) / 2.0;
            smallest = smallest.min(gap(0).max(gap(1)));
        }
    }
    smallest
}

#[test]
fn the_objects_of_a_file_come_in_one_change() {
    let mut session = Session::default();
    let added = import_trio(&mut session);
    assert_eq!(added, [ObjectId(1), ObjectId(2), ObjectId(3)]);
    // As in the file, with the middle of all of them in the middle of the bed.
    let places: Vec<_> = boxes(&mut session)
        .iter()
        .map(|(place, _)| *place)
        .collect();
    for (found, expected) in places.iter().zip([[-13.0, -0.5], [1.0, -0.5], [14.0, 0.5]]) {
        for axis in 0..2 {
            assert!((found[axis] - expected[axis]).abs() < 1e-4, "{places:?}");
        }
    }
    session.run(&UndoChange {}, &()).unwrap();
    assert_eq!(objects(&mut session), []);
    session.run(&RedoChange {}, &()).unwrap();

    // What comes later does not go where something is.
    import(&mut session, "a.stl");
    import_trio(&mut session);
    let all = boxes(&mut session);
    assert_eq!(all.len(), 7);
    // Inside the file, the smallest distance is 6 mm.
    assert!(smallest_gap(&all) >= 5.0 - 1e-9, "{all:?}");
}

#[test]
fn objects_are_arranged_on_the_bed() {
    let mut session = Session::default();
    for _ in 0..12 {
        import(&mut session, "a.stl");
    }
    let arrange = ArrangeObjects {
        gap_mm: 3.0,
        ..ArrangeObjects::default()
    };
    let done = session.run(&arrange, &()).unwrap();
    let all = boxes(&mut session);
    assert!((smallest_gap(&all) - 3.0).abs() < 1e-9, "{all:?}");
    // They are around the middle, and about as deep as wide.
    let reach = |axis: usize| {
        let ends = all.iter().map(|(place, size)| {
            [
                place[axis] - size[axis] / 2.0,
                place[axis] + size[axis] / 2.0,
            ]
        });
        ends.fold([f64::MAX, f64::MIN], |[low, high], [a, b]| {
            [low.min(a), high.max(b)]
        })
    };
    for axis in 0..2 {
        let [low, high] = reach(axis);
        assert!((low + high).abs() < 1e-9 && high < 40.0, "{low} {high}");
    }
    // Again, nothing changes.
    assert_eq!(session.run(&arrange, &()).unwrap(), done);
    session.run(&UndoChange {}, &()).unwrap();
    assert_ne!(boxes(&mut session), all);
    let wrong = ArrangeObjects {
        gap_mm: -1.0,
        ..ArrangeObjects::default()
    };
    let error = session.run(&wrong, &()).unwrap_err();
    assert!(matches!(error, OperationError::Settings(_)), "{error}");
}

#[test]
fn objects_are_nested_by_their_outlines() {
    let mut session = Session::default();
    for _ in 0..12 {
        import(&mut session, "a.stl");
    }
    let by_boxes = ArrangeObjects {
        gap_mm: 3.0,
        ..ArrangeObjects::default()
    };
    session.run(&by_boxes, &()).unwrap();
    let nest = ArrangeObjects {
        by: ArrangeBy::Outlines,
        ..by_boxes
    };
    let done = session.run(&nest, &()).unwrap();
    // Their boxes are also their outlines, so nothing may be nearer than the gap.
    let all = boxes(&mut session);
    assert!(smallest_gap(&all) >= 3.0 - 1e-9, "{all:?}");
    // Again, nothing changes.
    assert_eq!(session.run(&nest, &()).unwrap(), done);
    assert_eq!(boxes(&mut session), all);

    let huge = ArrangeObjects {
        gap_mm: 200.0,
        ..nest
    };
    let error = session.run(&huge, &()).unwrap_err();
    assert!(
        matches!(error, OperationError::NoRoomToArrange { .. }),
        "{error}"
    );
}

#[test]
fn a_job_needs_each_file_once() {
    let mut session = Session::default();
    let trio = import_trio(&mut session);
    import(&mut session, "a.stl");
    session.run(&RemoveObject { object: trio[0] }, &()).unwrap();
    let job = session.run(&SaveJob {}, &()).unwrap();
    assert_eq!((job.objects.len(), job.files().len()), (3, 2));
    let mut again = Session::default();
    let mut request = OpenJob {
        job,
        files: vec![Bytes(TRIO.to_vec()), Bytes(STEP.to_vec())],
    };
    again.run(&request, &()).unwrap();
    assert_eq!(objects(&mut again), objects(&mut session));
    assert_eq!(boxes(&mut again), boxes(&mut session));
    // An object that the file does not have.
    request.job.objects[0].item = 3;
    let error = again.run(&request, &()).unwrap_err();
    assert!(
        matches!(error, OperationError::JobContent { .. }),
        "{error}"
    );
}

fn adjust(changes: serde_json::Value) -> AdjustSettings {
    let changes = changes.as_object().unwrap().clone();
    AdjustSettings { changes }
}

#[test]
fn some_settings_can_change_alone() {
    let mut session = Session::default();
    session.run(&with_walls(4), &()).unwrap();
    let changes = serde_json::json!({ "process": { "infill_density": 0.3 } });
    session.run(&adjust(changes), &()).unwrap();
    let process = session.settings().process;
    assert_eq!((process.walls, process.infill_density), (4, 0.3));

    let default = serde_json::json!({ "process": { "walls": null } });
    session.run(&adjust(default), &()).unwrap();
    assert_eq!(session.settings().process.walls, 2);

    for (wrong, part) in [
        (serde_json::json!({ "process": { "wall": 3 } }), "wall"),
        (serde_json::json!({ "process": 3 }), "invalid type"),
        (
            serde_json::json!({ "process": { "walls": 0, "infill_density": 7 } }),
            "process.infill_density",
        ),
    ] {
        let before = session.settings().clone();
        let error = session.run(&adjust(wrong), &()).unwrap_err().to_string();
        assert!(error.contains(part), "{error}");
        assert_eq!(*session.settings(), before);
    }
}

#[test]
fn a_limit_of_jerk_changes_the_time_and_not_the_gcode() {
    let mut session = Session::default();
    import(&mut session, "a.stl");
    let mut plan = |firmware: &str, jerk: f64| {
        let changes = serde_json::json!({ "machine": {
            "firmware": firmware, "max_jerk_xy_mm_s3": jerk, "max_jerk_z_mm_s3": jerk,
        } });
        session.run(&adjust(changes), &()).unwrap();
        let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
        session.run(&WriteGcode { plan }, &()).unwrap()
    };
    let [free, smooth, smoother] = [0.0, 20_000.0, 2000.0].map(|jerk| plan("marlin", jerk));
    assert_eq!(free.report.jerk_use, 0.0);
    for limited in [&smooth, &smoother] {
        let used = limited.report.jerk_use;
        assert!(used > 0.5 && used < 1.0 + 1e-6, "{used}");
        assert_eq!(limited.text, free.text);
        assert!(limited.report.acceleration_use < 1.0 + 1e-6);
    }
    assert!(free.report.duration_s < smooth.report.duration_s);
    assert!(smooth.report.duration_s < smoother.report.duration_s);

    // The average jerk of Printhor is two thirds of its largest one.
    let printhor = plan("printhor", 3000.0).report.duration_s;
    let same = smoother.report.duration_s;
    assert!((printhor - same).abs() < 1e-6 * same, "{printhor}, {same}");
}

#[test]
fn an_object_turns_about_an_axis() {
    let mut session = Session::default();
    let object = import(&mut session, "step.stl");
    let before = measure(&mut session, object).size_mm;
    let turn = TurnObject {
        object,
        axis: [2.0, 0.0, 0.0],
        angle_rad: std::f64::consts::FRAC_PI_2,
    };
    session.run(&turn, &()).unwrap();
    let after = measure(&mut session, object).size_mm;
    for (after, before) in after.iter().zip([before[0], before[2], before[1]]) {
        assert!((after - before).abs() < 1e-6);
    }
    let wrong = TurnObject {
        axis: [0.0; 3],
        ..turn
    };
    let error = session.run(&wrong, &()).unwrap_err();
    assert_eq!(error, OperationError::NoDirection);
}

const GATE: &[u8] = include_bytes!("../../../fixtures/gate.stl");

fn import_gate(session: &mut Session) -> ObjectId {
    let request = ImportModel {
        name: "gate.stl".to_owned(),
        content: Bytes(GATE.to_vec()),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap().objects[0].object
}

#[test]
fn a_gate_should_lie_on_its_side() {
    let mut session = Session::default();
    let object = import_gate(&mut session);
    let request = SuggestOrientations { object, count: 24 };
    let found = session.run(&request, &()).unwrap();
    // The beam of the gate hangs between its posts.
    assert!(found.current.overhang_mm2 > 1.0);
    let best = found.suggestions[0];
    assert_eq!(best.support_space_mm3, 0.0);
    assert!(best.contact_mm2 > found.current.contact_mm2);
    assert_eq!(session.depth().0, 1, "only the import");

    // What it says is what happens.
    for suggestion in &found.suggestions {
        let placement = suggestion.placement;
        let request = PlaceObject { object, placement };
        session.run(&request, &()).unwrap();
        let height = measure(&mut session, object).size_mm[2];
        assert!((height - suggestion.height_mm).abs() < 1e-6);
        let request = SuggestOrientations { object, count: 1 };
        let current = session.run(&request, &()).unwrap().current;
        assert!((current.contact_mm2 - suggestion.contact_mm2).abs() < 1e-3);
        assert!((current.support_space_mm3 - suggestion.support_space_mm3).abs() < 1e-3);
    }
    let error = SuggestOrientations { object, count: 0 };
    let error = session.run(&error, &()).unwrap_err();
    assert!(error.to_string().contains("from 1 to 24"), "{error}");
}

#[test]
fn alternatives_are_compared_with_real_plans() {
    let mut session = Session::default();
    let object = import_gate(&mut session);
    let suggest = SuggestOrientations { object, count: 1 };
    let placement = session.run(&suggest, &()).unwrap().suggestions[0].placement;
    let supports = serde_json::json!({
        "process": { "supports": true, "support_skip_bridges": false }
    });
    let supports = supports.as_object().unwrap().clone();
    let wrong = serde_json::json!({ "process": { "walls": 100_000 } });
    let request = CompareAlternatives {
        alternatives: vec![
            Alternative {
                name: "standing".to_owned(),
                settings: supports.clone(),
                ..Alternative::default()
            },
            Alternative {
                name: "lying".to_owned(),
                placements: vec![NewPlacement { object, placement }],
                settings: supports.clone(),
            },
            Alternative {
                name: "wrong".to_owned(),
                settings: wrong.as_object().unwrap().clone(),
                ..Alternative::default()
            },
        ],
    };
    let before = session.clone();
    let found = session.run(&request, &()).unwrap().alternatives;
    assert_eq!(session, before);
    let needs = |index: usize| found[index].needs.as_ref().unwrap();
    assert!(needs(0).support_mm3 > 0.0);
    assert_eq!(needs(1).support_mm3, 0.0);
    assert!(needs(1).volume_mm3 < needs(0).volume_mm3);
    assert!(found[2].needs.is_none());
    let problem = found[2].problem.as_ref().unwrap();
    assert!(problem.contains("process.walls"), "{problem}");

    // They are those of the document after the same changes.
    let place = PlaceObject { object, placement };
    session.run(&place, &()).unwrap();
    session
        .run(&AdjustSettings { changes: supports }, &())
        .unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let report = session.run(&VerifyPlan { plan }, &()).unwrap();
    assert_eq!(report.duration_s, needs(1).duration_s);
    assert_eq!(report.volume_mm3, needs(1).volume_mm3);

    let none = CompareAlternatives {
        alternatives: Vec::new(),
    };
    assert!(session.run(&none, &()).is_err());
}

#[test]
fn pictures_show_the_objects_and_the_layers() {
    let mut session = Session::default();
    let error = session.run(&DrawObjects::default(), &()).unwrap_err();
    assert_eq!(error, OperationError::NoObjects);
    import_gate(&mut session);
    let picture = session.run(&DrawObjects::default(), &()).unwrap();
    let mut meanings = picture.legend.iter().map(|entry| entry.meaning.as_str());
    assert!(picture.png.0.starts_with(b"\x89PNG"));
    assert_eq!(picture.size.iter().max(), Some(&640));
    assert!(meanings.any(|meaning| meaning == "hangs over the air"));

    let below = DrawObjects {
        from: [0.0, 0.0, -1.0],
        size: 100,
    };
    let below = session.run(&below, &()).unwrap();
    assert_ne!(below.png, picture.png);

    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let layer = DrawLayer {
        plan,
        layer: 1,
        size: 200,
    };
    let drawn = session.run(&layer, &()).unwrap();
    let mut meanings = drawn.legend.iter().map(|entry| entry.meaning.as_str());
    assert!(meanings.any(|meaning| meaning == "outer wall"));
    for wrong in [
        DrawLayer { layer: 0, ..layer },
        DrawLayer {
            size: 100_000,
            ..layer
        },
    ] {
        assert!(session.run(&wrong, &()).is_err());
    }
}

#[test]
fn operations_can_be_called_by_name() {
    let mut session = Session::default();
    import(&mut session, "step.stl");
    let request = serde_json::json!({ "object": 1 });
    let found = session.call("inspect_object", request, &()).unwrap();
    assert_eq!(found["is_closed"], true);
    let call = |session: &mut Session, name, request| {
        let error = session.call(name, request, &()).unwrap_err();
        error.to_string()
    };
    let error = call(&mut session, "inspect", serde_json::json!({}));
    assert!(error.contains("`inspect`"), "{error}");
    let mistyped = serde_json::json!({ "object": 1, "layre": 2 });
    let error = call(&mut session, "section_object", mistyped);
    assert!(error.contains("layre"), "{error}");
    let error = call(
        &mut session,
        "remove_object",
        serde_json::json!({ "object": 7 }),
    );
    assert!(error.contains("the document has 1"), "{error}");
}

#[test]
fn tools_are_kept_between_projects() {
    let mut session = Session::default();
    let change = serde_json::json!({ "mill": { "cutter": { "diameter_mm": 4, "feed_mm_s": 12 } } });
    session.run(&adjust(change), &()).unwrap();
    let keep = |name: &str, place| KeepTool {
        name: name.to_owned(),
        place,
    };
    session
        .run(&keep(" 4 mm, pine ", ToolPlace::Cutter), &())
        .unwrap();
    session.run(&keep("Drill", ToolPlace::Drill), &()).unwrap();
    let again = session.run(&keep("Drill", ToolPlace::Cutter), &());
    assert!(matches!(again, Err(OperationError::ToolExists { .. })));
    let unnamed = session.run(&keep(" ", ToolPlace::Cutter), &());
    assert!(matches!(unnamed, Err(OperationError::Name { .. })));

    // The document of another project does not know them, but the library does.
    session.run(&CreateDocument {}, &()).unwrap();
    assert_eq!(session.tools().iter().count(), 2);
    let text = serde_json::to_string(session.tools()).unwrap();
    let stored: ToolLibrary = serde_json::from_str(&text).unwrap();
    let mut other = Session::default();
    other.use_tools(stored);
    let used = |name: &str| UseTool {
        name: name.to_owned(),
    };
    other.run(&used("4 mm, pine"), &()).unwrap();
    let cutter = other.settings().mill.cutter;
    assert_eq!((cutter.diameter_mm, cutter.feed_mm_s), (4.0, 12.0));
    other.run(&used("Drill"), &()).unwrap();
    assert!(other.settings().mill.drill.is_used);
    other.run(&UndoChange {}, &()).unwrap();
    assert!(!other.settings().mill.drill.is_used);

    let forget = ForgetTool {
        name: "Drill".to_owned(),
    };
    let left = other.run(&forget, &()).unwrap();
    assert_eq!(left.tools.len(), 1);
    assert!(matches!(left.tools[0].tool, KeptTool::Cutter(_)));
    let error = other.run(&used("Drill"), &()).unwrap_err().to_string();
    assert!(error.contains("“4 mm, pine”"), "{error}");
    assert_eq!(other.run(&ListTools {}, &()).unwrap(), left);
}

/// A leg with a top on both sides of it, so that two surfaces hang in the air.
fn table() -> Session {
    let mut session = Session::default();
    let recipe = json!({ "steps": [
        { "name": "leg", "do": { "add": { "shape": { "box": { "size_mm": [6, 20, 10] } } } } },
        { "name": "left", "do": { "add": { "shape": { "box": { "size_mm": [10, 20, 2] } }, "at_mm": [-8, 0, 8] } } },
        { "name": "right", "do": { "add": { "shape": { "box": { "size_mm": [14, 20, 2] } }, "at_mm": [10, 0, 8] } } },
    ] });
    let made = session.call(
        "create_object",
        json!({ "name": "table", "recipe": recipe }),
        &(),
    );
    made.unwrap();
    session
}

#[test]
fn supports_are_chosen_one_by_one() {
    let mut session = table();
    let call = |session: &mut Session, name: &str, request: Value| session.call(name, request, &());
    let found = call(&mut session, "list_overhangs", json!({ "object": 1 })).unwrap();
    assert_eq!(
        (&found["count"], &found["supported"]),
        (&json!(2), &json!(0))
    );
    assert_eq!(found["is_automatic"], json!(true));
    let areas: Vec<f64> = found["overhangs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["area_mm2"].as_f64().unwrap())
        .collect();
    assert!(
        (areas[0] - 280.0).abs() < 1e-6 && (areas[1] - 200.0).abs() < 1e-6,
        "{areas:?}"
    );
    let [large, small] = [0, 1].map(|index| found["overhangs"][index]["at_mm"].clone());

    let choose = |session: &mut Session, choice: Value| {
        let request = json!({ "object": 1, "choice": choice });
        let found = session.call("choose_supports", request, &()).unwrap();
        found["supported"].as_u64().unwrap()
    };
    assert_eq!(choose(&mut session, json!({ "all": {} })), 2);
    assert_eq!(
        choose(&mut session, json!({ "remove": { "at_mm": [small] } })),
        1
    );
    // Only below the larger one.
    let widest = |session: &mut Session| {
        let plan = session.call("plan_objects", json!({}), &()).unwrap()["plan"].clone();
        let report = session
            .call("write_gcode", json!({ "plan": plan }), &())
            .unwrap();
        let deposits = report["report"]["deposits"].as_array().unwrap().clone();
        let support = deposits.iter().find(|one| one["role"] == "support");
        support.map_or(0.0, |one| one["volume_mm3"].as_f64().unwrap())
    };
    let one = widest(&mut session);
    assert_eq!(
        choose(&mut session, json!({ "add": { "at_mm": [small] } })),
        2
    );
    let both = widest(&mut session);
    assert!(one > 0.0 && both > 1.5 * one, "{one} {both}");
    assert_eq!(choose(&mut session, json!({ "none": {} })), 0);
    assert!(widest(&mut session).abs() < 1e-9);

    // It can be undone, is saved, and is found again when the object is turned around the vertical.
    call(&mut session, "undo_change", json!({})).unwrap();
    let job = call(&mut session, "save_job", json!({})).unwrap();
    assert_eq!(job["objects"][0]["supports"].as_array().unwrap().len(), 2);
    let mut opened = Session::default();
    call(&mut opened, "open_job", json!({ "job": job, "files": [] })).unwrap();
    let turn = json!({ "object": 1, "axis": [0, 0, 1], "angle_rad": 0.5 });
    call(&mut opened, "turn_object", turn).unwrap();
    let again = call(&mut opened, "list_overhangs", json!({ "object": 1 })).unwrap();
    assert_eq!(
        (&again["count"], &again["supported"]),
        (&json!(2), &json!(2))
    );
    assert_eq!(
        choose(&mut opened, json!({ "remove": { "at_mm": [large] } })),
        1
    );

    // The leg stands on the bed.
    let wrong = json!({ "object": 1, "choice": { "add": { "at_mm": [[0, 0, 0]] } } });
    let error = call(&mut opened, "choose_supports", wrong).unwrap_err();
    assert!(error.to_string().contains("list_overhangs"), "{error}");
}

#[test]
fn organic_supports_make_a_safe_program() {
    let mut volumes = Vec::new();
    for style in ["lines", "organic"] {
        let mut session = table();
        let changes =
            json!({ "changes": { "process": { "supports": true, "support_style": style } } });
        session.call("adjust_settings", changes, &()).unwrap();
        let plan = session.call("plan_objects", json!({}), &()).unwrap()["plan"].clone();
        let report = session
            .call("write_gcode", json!({ "plan": plan }), &())
            .unwrap();
        let deposits = report["report"]["deposits"].as_array().unwrap().clone();
        let support = deposits
            .iter()
            .find(|one| one["role"] == "support")
            .unwrap();
        volumes.push(support["volume_mm3"].as_f64().unwrap());
    }
    assert!(volumes[1] > 0.0, "{volumes:?}");
}

#[test]
fn bridges_are_left_out_unless_somebody_wants_them() {
    let mut session = Session::default();
    let object = import_gate(&mut session);
    let list = |session: &mut Session| session.run(&ListOverhangs { object }, &()).unwrap();
    let mut settings = session.settings().clone();
    settings.process.supports = true;
    session
        .run(
            &ChangeSettings {
                settings: settings.clone(),
            },
            &(),
        )
        .unwrap();
    let found = list(&mut session);
    assert!(found.overhangs[0].is_bridge && found.is_automatic);
    assert_eq!(found.supported, 0);
    let choose = |session: &mut Session, choice| {
        let request = ChooseSupports { object, choice };
        session.run(&request, &()).unwrap().supported
    };
    assert_eq!(choose(&mut session, SupportChoice::All {}), 0);
    let at_mm = vec![found.overhangs[0].at_mm];
    assert_eq!(choose(&mut session, SupportChoice::Add { at_mm }), 1);
    choose(&mut session, SupportChoice::Automatic {});
    settings.process.support_skip_bridges = false;
    session.run(&ChangeSettings { settings }, &()).unwrap();
    assert_eq!(list(&mut session).supported, 1);
}

/// Lists the overhangs of the model `MODEL`.
#[test]
#[ignore = "needs a model"]
#[allow(clippy::print_stdout)]
fn list_the_overhangs_of_a_model() {
    let path = std::env::var("MODEL").unwrap();
    let mut session = Session::default();
    let request = ImportModel {
        name: path.rsplit('/').next().unwrap().to_owned(),
        content: Bytes(std::fs::read(&path).unwrap()),
        ..ImportModel::default()
    };
    let object = session.run(&request, &()).unwrap().objects[0].object;
    for shape in session.overhangs(object).unwrap().iter().take(40) {
        let row = &shape.summary;
        println!(
            "{:.1} mm² at {:.1} mm, {:.1?}, bridge {}",
            row.area_mm2, row.height_mm, row.size_mm, row.is_bridge
        );
    }
}
