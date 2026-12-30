//! Selecting parts of an object, changing them, and cutting objects.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::f64::consts::PI;

use serde_json::{Value, json};
use slicerin_engine::{CutTool, ImportModel, ObjectId, Point3, Session};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

fn call(session: &mut Session, name: &str, request: Value) -> Value {
    let answer = session.call(name, request, &());
    answer.unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn error(session: &mut Session, name: &str, request: Value) -> String {
    session.call(name, request, &()).unwrap_err().to_string()
}

fn close(value: &Value, expected: f64, tolerance: f64) {
    let value = value.as_f64().unwrap_or(f64::NAN);
    let is_close = (value - expected).abs() <= tolerance;
    assert!(is_close, "{value} instead of {expected}");
}

/// A plate of 40 × 30 × 10 mm with a hole, a pocket and a cavity.
fn plate() -> Session {
    let mut session = Session::default();
    let cylinder = |radius: f64, height: f64, at: [f64; 3]| {
        json!({ "remove": {
            "shape": { "cylinder": { "radius_mm": radius, "height_mm": height } }, "at_mm": at
        } })
    };
    let boxed = |size: [f64; 3], at: [f64; 3]| json!({ "shape": { "box": { "size_mm": size } }, "at_mm": at });
    let recipe = json!({ "steps": [
        { "name": "plate", "do": { "add": boxed([40.0, 30.0, 10.0], [0.0; 3]) } },
        { "name": "hole", "do": cylinder(3.0, 12.0, [-10.0, 0.0, -1.0]) },
        { "name": "pocket", "do": { "remove": boxed([8.0, 6.0, 10.0], [10.0, 5.0, 6.0]) } },
        { "name": "cavity", "do": { "remove": boxed([4.0, 4.0, 4.0], [10.0, -8.0, 3.0]) } }
    ] });
    call(
        &mut session,
        "create_object",
        json!({ "name": "plate", "recipe": recipe }),
    );
    session
}

const POCKET: f64 = 8.0 * 6.0 * 4.0;

#[test]
fn holes_are_listed() {
    let mut session = plate();
    let found = call(&mut session, "list_holes", json!({ "object": 1 }));
    assert_eq!(found["count"], 3);
    let kinds: Vec<_> = found["holes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hole| hole["kind"].clone())
        .collect();
    assert_eq!(kinds, ["through", "blind", "cavity"]);
    close(&found["holes"][0]["radius_mm"], 3.0, 1e-9);
    close(&found["holes"][1]["volume_mm3"], POCKET, 1e-6);
}

#[test]
fn a_hole_is_selected_and_filled() {
    let mut session = plate();
    assert_eq!(
        call(&mut session, "get_selection", json!({})),
        json!({ "selection": null })
    );
    let before = call(&mut session, "inspect_object", json!({ "object": 1 }));
    let volume = before["volume_mm3"].as_f64().unwrap();
    for (at, size) in [
        ([-7.0, 0.0, 5.0], PI * 90.0),
        ([10.0, 5.0, 6.0], POCKET),
        ([10.0, -6.0, 5.0], 64.0),
    ] {
        let hole = json!({ "object": 1, "what": "hole", "at_mm": at });
        let found = call(&mut session, "select", hole);
        close(&found["hole"]["volume_mm3"], size, 1.0);
        let now = call(&mut session, "get_selection", json!({}));
        assert_eq!(now["selection"], found);
        assert!(!session.selection_shape().unwrap().triangles.is_empty());
        let filled = call(
            &mut session,
            "edit_selection",
            json!({ "action": { "fill": {} } }),
        );
        let step = filled["steps"].as_array().unwrap().last().unwrap().clone();
        close(&step["volume_change_mm3"], size, 1.0);
        assert_eq!(filled["measurements"]["defects"], json!([]));
        // The object has changed.
        assert!(session.selected().is_none());
        assert!(
            error(
                &mut session,
                "edit_selection",
                json!({ "action": { "fill": {} } })
            )
            .contains("nothing is selected")
        );
    }
    let after = call(&mut session, "inspect_object", json!({ "object": 1 }));
    close(&after["volume_mm3"], 12000.0, 1e-6);
    // Each one is a step that can be undone.
    for _ in 0..3 {
        call(&mut session, "undo_change", json!({}));
    }
    let after = call(&mut session, "inspect_object", json!({ "object": 1 }));
    close(&after["volume_mm3"], volume, 1e-9);
}

#[test]
fn a_plug_is_another_object() {
    let mut session = plate();
    call(
        &mut session,
        "select",
        json!({ "object": 1, "what": "hole", "at_mm": [-10, 3, 5] }),
    );
    let exact = call(
        &mut session,
        "edit_selection",
        json!({ "action": { "plug": {} } }),
    );
    assert_eq!(exact["object"], 2);
    close(&exact["measurements"]["volume_mm3"], PI * 90.0, 1.0);
    // The object with the hole and the selection stay.
    assert!(session.selected().is_some());
    let request = json!({ "action": { "plug": { "clearance_mm": 0.25, "name": "peg" } } });
    let loose = call(&mut session, "edit_selection", request);
    close(
        &loose["measurements"]["volume_mm3"],
        PI * 2.75 * 2.75 * 10.0,
        1.0,
    );
    close(&loose["measurements"]["size_mm"][2], 10.0, 1e-6);
    let list = call(&mut session, "list_objects", json!({}));
    let names: Vec<_> = list["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|object| object["name"].clone())
        .collect();
    assert_eq!(names, ["plate", "plate plug", "peg"]);
    let request = json!({ "action": { "plug": { "clearance_mm": 3.5 } } });
    assert!(error(&mut session, "edit_selection", request).contains("clearance is too large"));
}

#[test]
fn surfaces_and_borders_are_changed() {
    let mut session = plate();
    let select = |session: &mut Session, what: &str, at: [f64; 3]| {
        call(
            session,
            "select",
            json!({ "object": 1, "what": what, "at_mm": at }),
        )
    };
    let edit = |session: &mut Session, action: Value| {
        let made = call(session, "edit_selection", json!({ "action": action }));
        let steps = made["steps"].as_array().unwrap();
        steps.last().unwrap()["volume_change_mm3"].as_f64().unwrap()
    };
    let top = select(&mut session, "surface", [0.0, 0.0, 10.0]);
    assert_eq!(
        (&top["is_flat"], &top["towards"]),
        (&json!(true), &json!([0.0, 0.0, 1.0]))
    );
    let area = 1200.0 - PI * 9.0 - 48.0;
    close(&top["area_mm2"], area, 0.5);
    assert!((edit(&mut session, json!({ "move": { "distance_mm": 2 } })) - 2.0 * area).abs() < 1.0);

    let wall = select(&mut session, "ring", [-7.0, 0.0, 5.0]);
    close(&wall["radius_mm"], 3.0, 1e-9);
    let wider = edit(&mut session, json!({ "move": { "distance_mm": -1 } }));
    assert!((wider + PI * 7.0 * 12.0).abs() < 2.0, "{wider}");

    // Only the rim of the hole, and not the other edges of the same face.
    let rim = select(&mut session, "loop", [-5.0, 0.0, 12.0]);
    close(&rim["border_mm"], 8.0 * PI, 0.1);
    let rim = edit(&mut session, json!({ "chamfer": { "distance_mm": 0.5 } }));
    assert!((rim + PI * 8.0 * 0.125).abs() < 0.3, "{rim}");

    let request = json!({ "object": 1, "what": "ring", "at_mm": [0, 0, 12] });
    call(&mut session, "select", request); // The top has two borders.
    // The four sides of the plate.
    let sides = select(&mut session, "ring", [20.0, 14.0, 3.0]);
    close(&sides["area_mm2"], 140.0 * 12.0, 1e-6);
    let rims = edit(&mut session, json!({ "chamfer": { "distance_mm": 0.5 } }));
    assert!((rims + 2.0 * 140.0 * 0.125).abs() < 1.0, "{rims}");
    select(&mut session, "surface", [0.0, 0.0, 12.0]);
    let request = json!({ "action": { "fill": {} } });
    assert!(error(&mut session, "edit_selection", request).contains("cannot be done"));
}

/// A cube of a file without some of its triangles.
fn torn(lost: &[usize]) -> Session {
    let whole = include_bytes!("../../../fixtures/cube.stl");
    let (header, facets) = whole.split_at(84);
    let kept = facets.chunks(50).enumerate();
    let kept = kept.filter(|(index, _)| !lost.contains(index));
    let kept: Vec<_> = kept.map(|(_, facet)| facet).collect();
    let mut stl = header[..80].to_vec();
    stl.extend((kept.len() as u32).to_le_bytes());
    stl.extend(kept.concat());
    let mut session = Session::default();
    let request = ImportModel {
        name: "torn.stl".to_owned(),
        content: slicerin_engine::Bytes(stl),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap();
    session
}

#[test]
fn defects_are_selected_and_repaired() {
    let mut session = torn(&[2, 3]);
    let request = json!({ "object": 1, "what": "defects" });
    let found = call(&mut session, "select", request.clone());
    assert_eq!(found["defects"][0]["kind"], "open_edge");
    assert_eq!(found["actions"], json!(["repair"]));
    call(
        &mut session,
        "edit_selection",
        json!({ "action": { "repair": {} } }),
    );
    let after = call(&mut session, "inspect_object", json!({ "object": 1 }));
    assert_eq!(
        (&after["is_closed"], &after["defects"]),
        (&json!(true), &json!([]))
    );
    assert!(error(&mut session, "select", request).contains("no defects"));

    // An opening is a hole too.
    let mut session = torn(&[2, 3]);
    let found = call(&mut session, "list_holes", json!({ "object": 1 }));
    assert_eq!(
        (&found["count"], &found["holes"][0]["kind"]),
        (&json!(1), &json!("opening"))
    );
    let at = &found["holes"][0]["at_mm"];
    call(
        &mut session,
        "select",
        json!({ "object": 1, "what": "hole", "at_mm": at }),
    );
    let filled = call(
        &mut session,
        "edit_selection",
        json!({ "action": { "fill": {} } }),
    );
    assert_eq!(filled["measurements"]["is_closed"], true);
}

#[test]
fn an_object_is_cut_with_a_plane_or_a_box() {
    let volumes = |session: &mut Session| {
        let list = call(session, "list_objects", json!({}));
        let objects = list["objects"].as_array().unwrap().clone();
        let volumes = objects.iter().map(|object| {
            let object = json!({ "object": object["object"] });
            call(session, "inspect_object", object)["volume_mm3"]
                .as_f64()
                .unwrap()
        });
        volumes.collect::<Vec<_>>()
    };
    let new = || {
        let mut session = Session::default();
        let recipe = json!({ "steps": [{ "name": "block", "do": { "add": { "shape":
            { "box": { "size_mm": [40, 30, 10] } }, "at_mm": [100, 0, 7] } } }] });
        call(
            &mut session,
            "create_object",
            json!({ "name": "block", "recipe": recipe }),
        );
        session
    };
    let assert_volumes = |session: &mut Session, expected: &[f64]| {
        let found = volumes(session);
        assert_eq!(found.len(), expected.len());
        for (found, expected) in found.iter().zip(expected) {
            assert!((found - expected).abs() < 1e-3, "{found} {expected}");
        }
    };
    let plane = json!({ "plane": { "at_mm": [10, 0, 0], "normal": [1, 0, 0] } });
    let boxed = json!({ "box": { "from_mm": [-1, -1, 5], "to_mm": [20, 15, 20] } });

    let mut session = new();
    call(
        &mut session,
        "cut_object",
        json!({ "object": 1, "with": plane }),
    );
    assert_volumes(&mut session, &[3000.0, 9000.0]);
    let mut session = new();
    call(
        &mut session,
        "cut_object",
        json!({ "object": 1, "with": plane, "keep": "outside" }),
    );
    assert_volumes(&mut session, &[9000.0]);
    let mut session = new();
    call(
        &mut session,
        "cut_object",
        json!({ "object": 1, "with": boxed }),
    );
    assert_volumes(&mut session, &[1500.0, 10500.0]);

    // The places are those of the object as it stands, also if it is turned and scaled.
    let mut session = new();
    let half = 0.5_f64.sqrt();
    let placement = json!({ "rotation": [half, 0, half, 0], "scale": [1, 1, 2] });
    call(
        &mut session,
        "place_object",
        json!({ "object": 1, "placement": placement }),
    );
    let size = &call(&mut session, "inspect_object", json!({ "object": 1 }))["size_mm"];
    close(&size[0], 20.0, 1e-6);
    close(&size[2], 40.0, 1e-6);
    let boxed = json!({ "box": { "from_mm": [0, 0, 30], "to_mm": [5, 30, 50] } });
    call(
        &mut session,
        "cut_object",
        json!({ "object": 1, "with": boxed }),
    );
    assert_volumes(&mut session, &[1500.0, 22500.0]);

    let mut session = new();
    let far = json!({ "plane": { "at_mm": [50, 0, 0], "normal": [1, 0, 0] } });
    assert!(
        error(
            &mut session,
            "cut_object",
            json!({ "object": 1, "with": far })
        )
        .contains("does not go through")
    );
    let far = json!({ "box": { "from_mm": [50, 0, 0], "to_mm": [60, 9, 9] } });
    assert!(
        error(
            &mut session,
            "cut_object",
            json!({ "object": 1, "with": far })
        )
        .contains("does not go through")
    );
}

#[test]
fn points_of_the_scene_are_found_in_the_recipe() {
    let mut session = plate();
    let half = 0.5_f64.sqrt();
    let placement = json!({ "rotation": [half, half, 0, 0], "scale": [2, 2, 2] });
    call(
        &mut session,
        "place_object",
        json!({ "object": 1, "placement": placement }),
    );
    let object = ObjectId(1);
    call(
        &mut session,
        "select",
        json!({ "object": 1, "what": "surface", "at_mm": [0, 0, 10] }),
    );
    let shape = session.selection_shape().unwrap();
    let drawn = session.triangles(object).unwrap();
    for corners in &shape.triangles {
        for corner in corners {
            let near = |other: &Point3| other.distance(*corner) < 1e-6;
            assert!(drawn.iter().flatten().any(near));
            let [_, _, z] = session.recipe_point(object, *corner).unwrap();
            assert!((z - 10.0).abs() < 1e-6);
        }
    }
}

#[test]
fn a_face_of_a_file_is_moved() {
    let mut session = torn(&[]);
    let before = call(&mut session, "inspect_object", json!({ "object": 1 }));
    let size: Vec<f64> = serde_json::from_value(before["size_mm"].clone()).unwrap();
    let request = json!({ "object": 1, "what": "surface", "at_mm": [0, 0, 1000] });
    let top = call(&mut session, "select", request);
    assert_eq!(top["is_flat"], true);
    let request = json!({ "action": { "move": { "distance_mm": 1.5 } } });
    let after = call(&mut session, "edit_selection", request);
    close(&after["measurements"]["size_mm"][2], size[2] + 1.5, 1e-9);
}

#[test]
fn a_cut_is_shown_before_it_is_made() {
    let session = plate();
    let triangles = session.triangles(ObjectId(1)).unwrap();
    let corner = Point3::new(-20.0, -15.0, 0.0);
    let length = |tool: CutTool| {
        let marks = tool.outline(&triangles, corner);
        let lengths = marks.iter().map(|mark| mark.ends[0].distance(mark.ends[1]));
        lengths.sum::<f64>()
    };
    let plane = |x: f64| CutTool::Plane {
        at_mm: [x, 0.0, 0.0],
        normal: [1.0, 0.0, 0.0],
    };
    assert!((length(plane(20.0)) - 80.0).abs() < 1e-6);
    // Through the middle of the hole, it also shows its wall.
    assert!((length(plane(10.0)) - (2.0 * 24.0 + 4.0 * 10.0)).abs() < 0.05);
    assert_eq!(length(plane(41.0)), 0.0);
    // A box in a corner meets three faces of the plate, each along two lines.
    let boxed = CutTool::Box {
        from_mm: [-1.0; 3],
        to_mm: [4.0, 3.0, 2.0],
    };
    assert!((length(boxed) - 2.0 * (4.0 + 3.0 + 2.0)).abs() < 1e-6);
}

#[test]
fn a_filled_hole_leaves_no_vertices_that_nothing_needs() {
    let mut counts = Vec::new();
    for simplify in [false, true] {
        let mut session = plate();
        call(
            &mut session,
            "select",
            json!({ "object": 1, "what": "hole", "at_mm": [-7.0, 0.0, 5.0] }),
        );
        call(
            &mut session,
            "edit_selection",
            json!({ "action": { "fill": { "simplify": simplify } } }),
        );
        let made = call(&mut session, "inspect_object", json!({ "object": 1 }));
        assert_eq!(made["defects"], json!([]));
        counts.push(made["triangles"].as_u64().unwrap());
    }
    // A box, a pocket and a cavity remain.
    assert!(counts[1] < counts[0] && counts[1] <= 48, "{counts:?}");
}

#[test]
fn a_window_is_selected_by_looking_through_it() {
    let mut session = Session::default();
    let boxed = |size: [f64; 3], at: [f64; 3]| json!({ "shape": { "box": { "size_mm": size } }, "at_mm": at });
    // A house with two opposite windows and an open door.
    let recipe = json!({ "steps": [
        { "name": "house", "do": { "add": boxed([40.0, 30.0, 30.0], [0.0; 3]) } },
        { "name": "yard", "do": { "remove": boxed([60.0, 20.0, 40.0], [0.0, -20.0, 3.0]) } },
        { "name": "room", "do": { "remove": boxed([34.0, 19.0, 24.0], [0.0, 2.5, 3.0]) } },
        { "name": "door", "do": { "remove": boxed([8.0, 10.0, 17.0], [0.0, -8.0, 3.0]) } },
        { "name": "windows", "do": { "remove": boxed([60.0, 8.0, 10.0], [0.0, 2.0, 12.0]) } }
    ] });
    call(
        &mut session,
        "create_object",
        json!({ "name": "house", "recipe": recipe }),
    );
    // Nothing is behind the windows, so only the direction tells which one is meant.
    for (eye, side) in [(90.0, 18.5), (-90.0, -18.5)] {
        let seen = call(
            &mut session,
            "select",
            json!({ "object": 1, "what": "hole", "at_mm": [-eye, 2.0, 17.0], "from_mm": [eye, 2.0, 17.0] }),
        );
        let selection = &seen;
        close(&selection["hole"]["volume_mm3"], 240.0, 0.5);
        close(&selection["center_mm"][0], side, 0.5);
    }
    let volume = |session: &mut Session| {
        let object = call(session, "inspect_object", json!({ "object": 1 }));
        assert_eq!(object["defects"], json!([]));
        object["volume_mm3"].as_f64().unwrap()
    };
    let before = volume(&mut session);
    call(
        &mut session,
        "edit_selection",
        json!({ "action": { "fill": {} } }),
    );
    assert!((volume(&mut session) - before - 240.0).abs() < 0.5);
}
