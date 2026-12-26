//! Making and changing parts, as an AI client does it: with requests in JSON.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use serde_json::{Value, json};
use slicerin_engine::{Bytes, ImportModel, JobFile, OpenJob, SaveJob, Session, catalogue};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use std::f64::consts::PI;

const PLATE: &[u8] = include_bytes!("../../../fixtures/plate.stl");

fn call(session: &mut Session, name: &str, request: Value) -> Value {
    let answer = session.call(name, request, &());
    answer.unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn error(session: &mut Session, name: &str, request: Value) -> String {
    session.call(name, request, &()).unwrap_err().to_string()
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

fn close(value: &Value, expected: f64, tolerance: f64) {
    let value = number(value);
    assert!(
        (value - expected).abs() <= tolerance,
        "{value} instead of {expected}"
    );
}

/// An L with two screw holes in each arm and a rib, as described in words: "a bracket 40 mm wide,
/// with arms of 50 and 60 mm, 5 mm thick, with two holes of 4.5 mm in each arm, 20 mm apart".
fn bracket() -> Value {
    json!({
        "name": "bracket",
        "recipe": {
            "parameters": {
                "width": 40, "base": 60, "height": 50, "thickness": 5,
                "hole": 4.5, "distance": 20
            },
            "steps": [
                { "name": "profile", "do": { "add": {
                    "shape": { "extrusion": {
                        "outline": { "polygon": { "points_mm": [
                            [0, 0], ["base", 0], ["base", "thickness"], ["thickness", "thickness"],
                            ["thickness", "height"], [0, "height"]
                        ] } },
                        "height_mm": "width"
                    } },
                    "turn": [{ "axis": [1, 0, 0], "angle_rad": "pi / 2" }],
                    "at_mm": [0, "width / 2", 0]
                } } },
                { "name": "rib", "do": { "add": {
                    "shape": { "extrusion": {
                        "outline": { "polygon": { "points_mm": [
                            ["thickness - 1", "thickness - 1"], [25, "thickness - 1"],
                            ["thickness - 1", 25]
                        ] } },
                        "height_mm": 4
                    } },
                    "turn": [{ "axis": [1, 0, 0], "angle_rad": "pi / 2" }],
                    "at_mm": [0, 2, 0]
                } } },
                { "name": "holes in the base", "do": { "remove": {
                    "shape": { "cylinder": { "radius_mm": "hole / 2", "height_mm": "thickness + 2" } },
                    "at_mm": ["base - 12", "-distance / 2", -1],
                    "repeat": [{ "line": { "count": 2, "step_mm": [0, "distance", 0] } }]
                } } },
                { "name": "holes in the wall", "do": { "remove": {
                    "shape": { "cylinder": { "radius_mm": "hole / 2", "height_mm": "thickness + 2" } },
                    "turn": [{ "axis": [0, 1, 0], "angle_rad": "pi / 2" }],
                    "at_mm": [-1, "-distance / 2", "height - 12"],
                    "repeat": [{ "mirror": { "normal": [0, 1, 0] } }]
                } } }
            ]
        }
    })
}

#[test]
fn a_bracket_with_holes_is_made_changed_and_sliced() {
    let mut session = Session::default();
    let made = call(&mut session, "create_object", bracket());
    let measured = &made["measurements"];
    assert_eq!(measured["size_mm"], json!([60.0, 40.0, 50.0]));
    assert_eq!(measured["is_closed"], true);
    assert_eq!(measured["defects"], json!([]));
    let hole = PI * 2.25 * 2.25 * 5.0;
    close(
        &made["steps"][0]["volume_change_mm3"],
        40.0 * (300.0 + 225.0),
        1e-3,
    );
    close(
        &made["steps"][1]["volume_change_mm3"],
        4.0 * 19.0 * 19.0 / 2.0,
        1e-3,
    );
    close(&made["steps"][2]["volume_change_mm3"], -2.0 * hole, 1.5);
    close(&made["steps"][3]["volume_change_mm3"], -2.0 * hole, 1.5);

    // One dimension changes four holes, and nothing else.
    let object = &made["object"];
    let edit = json!({ "object": object, "parameters": { "hole": 6, "thickness": 4 } });
    let edited = call(&mut session, "edit_object", edit);
    assert_eq!(&edited["object"], object);
    close(
        &edited["steps"][2]["volume_change_mm3"],
        -2.0 * PI * 9.0 * 4.0,
        1.5,
    );

    let checked = call(&mut session, "check_object", json!({ "object": object }));
    // The holes in the wall lie on their side.
    let kinds: Vec<_> = checked["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["kind"])
        .collect();
    assert_eq!(kinds, ["overhang"], "{checked}");

    let plan = call(&mut session, "plan_objects", json!({}));
    let codes = plan["diagnostics"].to_string();
    assert!(
        !codes.contains("open_surface") && !codes.contains("closed_gap"),
        "{codes}"
    );
    let report = call(&mut session, "verify_plan", json!({ "plan": plan["plan"] }));
    assert!(number(&report["duration_s"]) > 600.0);

    // A job repeats it without files.
    let job: JobFile = serde_json::from_value(call(&mut session, "save_job", json!({}))).unwrap();
    assert!(job.files().is_empty());
    let mut again = Session::default();
    again
        .run(
            &OpenJob {
                job: job.clone(),
                files: Vec::new(),
            },
            &(),
        )
        .unwrap();
    assert_eq!(again.run(&SaveJob {}, &()).unwrap(), job);
    let same = call(&mut again, "inspect_object", json!({ "object": object }));
    assert_eq!(same, edited["measurements"]);

    call(&mut session, "undo_change", json!({}));
    let before = call(&mut session, "inspect_object", json!({ "object": object }));
    assert_eq!(&before, measured);
}

#[test]
fn an_imported_model_can_be_changed_and_saved() {
    let mut session = Session::default();
    let request = ImportModel {
        name: "plate.stl".to_owned(),
        content: Bytes(PLATE.to_vec()),
        ..ImportModel::default()
    };
    let object = session.run(&request, &()).unwrap().objects[0].object;
    let found = call(&mut session, "get_recipe", json!({ "object": object }));
    assert_eq!(found["recipe"]["steps"][0]["name"], "model");
    let volume = |session: &mut Session| {
        let found = call(session, "inspect_object", json!({ "object": object }));
        number(&found["volume_mm3"])
    };
    let before = volume(&mut session);
    let [low, high] = ["min_mm", "max_mm"].map(|name| [0, 1, 2].map(|i| number(&found[name][i])));
    let edited = call(
        &mut session,
        "edit_object",
        json!({
            "object": object,
            "steps": [
                { "put": { "step": { "name": "half", "do": {
                    "cut": { "at_mm": [(low[0] + high[0]) / 2.0, 0, 0], "normal": [1, 0, 0] }
                } } } },
                { "put": { "step": { "name": "foot", "do": { "add": {
                    "shape": { "box": { "size_mm": [4, 4, 3] } },
                    "at_mm": [low[0] + 2.0, low[1] + 2.0, high[2] - 1.0]
                } } } } }
            ]
        }),
    );
    assert!(number(&edited["steps"][1]["volume_change_mm3"]) < -0.4 * before);
    close(&edited["steps"][2]["volume_change_mm3"], 32.0, 1e-3);
    assert_eq!(edited["measurements"]["is_closed"], true);

    // The job still needs the file, and only that one.
    let job = session.run(&SaveJob {}, &()).unwrap();
    assert_eq!(job.files().len(), 1);
    let mut again = Session::default();
    let files = vec![Bytes(PLATE.to_vec())];
    again.run(&OpenJob { job, files }, &()).unwrap();
    assert_eq!(volume(&mut again).to_bits(), volume(&mut session).to_bits());

    call(
        &mut session,
        "edit_object",
        json!({ "object": object, "steps": [
        { "delete": { "name": "half" } }, { "delete": { "name": "foot" } }
    ] }),
    );
    assert_eq!(volume(&mut session).to_bits(), before.to_bits());
}

#[test]
fn objects_are_copied_and_combined_where_they_stand() {
    let mut session = Session::default();
    let cube = json!({ "name": "cube", "recipe": { "steps": [
        { "name": "cube", "do": { "add": { "shape": { "box": { "size_mm": [10, 10, 10] } } } } }
    ] } });
    call(&mut session, "create_object", cube);
    let copy = call(
        &mut session,
        "copy_object",
        json!({ "object": 1, "name": "other" }),
    );
    assert_eq!(copy["object"], 2);
    let turned = [0.5_f64.sqrt(), 0.0, 0.0, 0.5_f64.sqrt()];
    call(
        &mut session,
        "place_object",
        json!({ "object": 2, "placement": {
        "offset_mm": [5, 0], "rotation": turned, "scale": [0.5, 1, 2]
    } }),
    );
    let request = |how: &str| json!({ "objects": [1, 2], "how": how, "name": "both" });
    for (how, volume, size) in [
        ("unite", 1000.0 + 1000.0 - 250.0, [15.0, 10.0, 20.0]),
        ("subtract", 750.0, [10.0, 10.0, 10.0]),
        ("intersect", 250.0, [5.0, 5.0, 10.0]),
    ] {
        let both = call(&mut session, "combine_objects", request(how));
        let measured = &both["measurements"];
        close(&measured["volume_mm3"], volume, 1e-3);
        for (i, expected) in size.into_iter().enumerate() {
            close(&measured["size_mm"][i], expected, 1e-5);
        }
        let listed = call(&mut session, "list_objects", json!({}));
        assert_eq!(listed["objects"].as_array().unwrap().len(), 1);
        // The parts of it did not move.
        if how == "unite" {
            close(
                &listed["objects"][0]["placement"]["offset_mm"][0],
                2.5,
                1e-5,
            );
        }
        call(&mut session, "undo_change", json!({}));
    }
    assert!(
        error(
            &mut session,
            "combine_objects",
            json!({
                "objects": [1, 1], "how": "unite", "name": "both"
            })
        )
        .contains("different objects")
    );
}

#[test]
fn every_kind_of_step_and_outline_works() {
    let mut session = Session::default();
    let mut made = |steps: Value| {
        let request = json!({ "name": "part", "recipe": { "steps": steps } });
        let made = call(&mut session, "create_object", request);
        assert_eq!(made["measurements"]["is_closed"], true);
        number(&made["measurements"]["volume_mm3"])
    };
    let add = |shape: Value| json!({ "name": "first", "do": { "add": { "shape": shape } } });
    let near = |value: f64, expected: f64| {
        assert!(
            (value / expected - 1.0).abs() < 0.01,
            "{value} instead of {expected}"
        );
    };
    let block = add(json!({ "box": { "size_mm": [20, 20, 20] } }));

    let extruded = |outline: Value| {
        json!([add(
            json!({ "extrusion": { "outline": outline, "height_mm": 2 } })
        )])
    };
    let slot = json!({ "rectangle": { "width_mm": 20, "depth_mm": 6, "corner_radius_mm": 3 } });
    near(made(extruded(slot)), 2.0 * (84.0 + 9.0 * PI));
    let nut = json!({ "regular_polygon": { "sides": 6, "radius_mm": "10 / sqrt(3)" } });
    near(made(extruded(nut)), 2.0 * 50.0 * 3.0_f64.sqrt());
    let half_disc = json!({ "path": { "start_mm": [5, 0], "pieces": [
        { "arc": { "through_mm": [0, 5], "to_mm": [-5, 0] } }
    ] } });
    near(made(extruded(half_disc)), 25.0 * PI);
    let curve = json!({ "path": { "start_mm": [0, 0], "pieces": [
        { "curve": { "from_control_mm": [0, 6], "to_control_mm": [6, 6], "to_mm": [6, 0] } }
    ] } });
    // Three twentieths of the products of the control points: 0.6 * 36 of the square.
    near(made(extruded(curve)), 2.0 * 21.6);
    let cup = json!([add(
        json!({ "revolution": { "outline": { "polygon": { "points_mm": [
        [0, 0], [10, 0], [10, 20], [8, 20], [8, 2], [0, 2]
    ] } } } })
    )]);
    near(made(cup), PI * (100.0 * 20.0 - 64.0 * 18.0));

    let hollow = json!([block.clone(), { "name": "hollow", "do": { "hollow": { "wall_mm": 2 } } }]);
    near(made(hollow), 8000.0 - 4096.0);
    let grown =
        json!([block.clone(), { "name": "grow", "do": { "offset": { "distance_mm": 1 } } }]);
    near(made(grown), 8000.0 + 2400.0 + 60.0 * PI + 4.0 / 3.0 * PI);
    let light = json!([block.clone(), { "name": "fill", "do": { "fill": {
        "lattice": "gyroid", "cell_mm": 10, "density": 0.25, "wall_mm": 1
    } } }]);
    // The inside is not made of whole cells, so its share is only about that of one cell.
    let light = made(light);
    assert!((light - (8000.0 - 5832.0 * 0.75)).abs() < 200.0, "{light}");
    let ring = json!([block, { "name": "pins", "do": { "add": {
        "shape": { "cylinder": { "radius_mm": 1, "height_mm": 5 } },
        "at_mm": [6, 0, 19],
        "repeat": [{ "circle": { "count": 5 } }]
    } } }]);
    near(made(ring), 8000.0 + 5.0 * PI * 4.0);
}

#[test]
fn mistakes_say_which_step_and_what_to_do() {
    let mut session = Session::default();
    let mut wrong = |recipe: Value| {
        error(
            &mut session,
            "create_object",
            json!({ "name": "part", "recipe": recipe }),
        )
    };
    let hole = json!({ "name": "hole", "do": { "remove": { "shape": { "sphere": { "radius_mm": 3 } } } } });
    let cube = |size: Value| json!({ "name": "cube", "do": { "add": { "shape": { "box": { "size_mm": [size, 5, 5] } } } } });
    for (recipe, expected) in [
        (json!({ "steps": [] }), "nothing would be left"),
        (
            json!({ "steps": [hole] }),
            "step `hole`: there is nothing yet",
        ),
        (
            json!({ "steps": [cube(json!("size"))] }),
            "step `cube`: there is no parameter `size`",
        ),
        (
            json!({ "steps": [cube(json!(-5))] }),
            "`size_mm` must be from 0.001 to 10000, but it is -5",
        ),
        (
            json!({ "steps": [cube(json!(5)), cube(json!(5))] }),
            "name that no other one has",
        ),
        (
            json!({ "parameters": { "my size": 3 }, "steps": [] }),
            "not `my size`",
        ),
        (
            json!({ "steps": [cube(json!(5)), { "name": "all", "do": { "remove": {
            "shape": { "sphere": { "radius_mm": 30 } } } } }] }),
            "step `all`: nothing would be left",
        ),
        (
            json!({ "steps": [{ "name": "a", "do": { "add": { "shape": { "model": { "file": {
            "name": "x.stl", "size": 1, "checksum": "0" } } } } } }] }),
            "import it first",
        ),
    ] {
        let text = wrong(recipe);
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(
        call(&mut session, "list_objects", json!({})),
        json!({ "objects": [] })
    );
    call(
        &mut session,
        "create_object",
        json!({ "name": "part", "recipe": { "steps": [cube(json!(5))] } }),
    );
    let edit = json!({ "object": 1, "steps": [{ "delete": { "name": "holes" } }] });
    let text = error(&mut session, "edit_object", edit);
    assert!(text.contains("no such step; the recipe has cube"), "{text}");
}

#[test]
fn the_example_in_the_description_works() {
    let schema = catalogue()
        .into_iter()
        .find(|entry| entry.name == "create_object")
        .unwrap();
    let schema = schema.request.as_value().to_string();
    let schema: Value = serde_json::from_str(&schema).unwrap();
    let text = schema["$defs"]["Recipe"]["description"].as_str().unwrap();
    let start = text.find("`{").unwrap() + 1;
    let end = start + text[start..].find('`').unwrap();
    let recipe: Value = serde_json::from_str(&text[start..end]).unwrap();
    let mut session = Session::default();
    let made = call(
        &mut session,
        "create_object",
        json!({ "name": "plate", "recipe": recipe }),
    );
    close(
        &made["measurements"]["volume_mm3"],
        4000.0 - 2.0 * PI * 2.2 * 2.2 * 4.0,
        1.0,
    );
}

/// Makes a part and returns the changes of volume of its steps.
fn changes(session: &mut Session, steps: Value) -> Vec<f64> {
    let request = json!({ "name": "part", "recipe": { "steps": steps } });
    let made = call(session, "create_object", request);
    assert_eq!(made["measurements"]["is_closed"], true);
    assert_eq!(made["measurements"]["defects"], json!([]));
    let steps = made["steps"].as_array().unwrap().iter();
    steps
        .map(|step| number(&step["volume_change_mm3"]))
        .collect()
}

fn block() -> Value {
    json!({ "name": "block", "do": { "add": { "shape": { "box": { "size_mm": [40, 30, 10] } } } } })
}

fn near(value: f64, expected: f64) {
    assert!(
        (value / expected - 1.0).abs() < 0.02,
        "{value} instead of {expected}"
    );
}

#[test]
fn edges_are_listed_chosen_and_finished() {
    let mut session = Session::default();
    changes(&mut session, json!([block()]));
    let top = json!({ "within": { "from_mm": [-100, -100, 10], "to_mm": [100, 100, 10] } });
    let listed = call(&mut session, "list_edges", json!({ "object": 1 }));
    assert_eq!(listed["count"], 12);
    assert_eq!(listed["edges"][0]["length_mm"], 40.0);
    let request = json!({ "object": 1, "edges": top });
    assert_eq!(call(&mut session, "list_edges", request)["count"], 4);
    let edit = json!({ "object": 1, "steps": [
        { "put": { "step": { "name": "soft corners", "do": { "round": {
            "edges": { "along": [0, 0, 1] }, "radius_mm": 5
        } } } } },
        { "put": { "step": { "name": "top", "do": { "chamfer": {
            "edges": top, "distance_mm": 1
        } } } } }
    ] });
    let edited = call(&mut session, "edit_object", edit);
    let change = |step: usize| number(&edited["steps"][step]["volume_change_mm3"]);
    near(change(1), -4.0 * 25.0 * (1.0 - PI / 4.0) * 10.0);
    // The rim is now 140 - 40 + 10 pi long, and its corners lose a little less.
    near(change(2), -0.5 * (100.0 + 10.0 * PI));
    let edit = json!({ "object": 1, "steps": [{ "put": { "step":
        { "name": "too much", "do": { "round": { "radius_mm": 50 } } } } }] });
    let text = error(&mut session, "edit_object", edit);
    assert!(
        text.contains("step `too much`: the size is too large"),
        "{text}"
    );
}

#[test]
fn threads_letters_and_paths_become_parts() {
    let mut session = Session::default();
    let hole = |clearance: f64| {
        json!({ "name": "thread", "do": { "remove": {
        "shape": { "thread": { "diameter_mm": 8, "length_mm": 12, "clearance_mm": clearance } },
        "at_mm": [0, 0, -1]
    } } })
    };
    let hole = changes(&mut session, json!([block(), hole(0.1)]))[1];
    assert!(
        hole < -PI * 3.3 * 3.3 * 10.0 && hole > -PI * 4.1 * 4.1 * 10.0,
        "{hole}"
    );

    let letters = |text: &str, font: &str| {
        json!({ "name": "text", "do": { "add": {
        "shape": { "extrusion": {
            "outline": { "text": { "text": text, "height_mm": 6, "bolder_mm": 0.1, "font": font } },
            "height_mm": 1.5
        } },
        "at_mm": [0, 0, 9.5]
    } } })
    };
    let one = changes(&mut session, json!([block(), letters("Ñ", "sans")]))[1];
    let two = changes(&mut session, json!([block(), letters("ÑÑ", "sans")]))[1];
    near(two, 2.0 * one);
    assert!(one > 3.0 && one < 30.0, "{one}");
    assert!(
        changes(
            &mut session,
            json!([block(), letters("¡Año 26!\nB-8", "mono")])
        )[1] > one
    );
    let request = json!({ "name": "part", "recipe": { "steps": [letters("a\u{4e2d}", "sans")] } });
    let text = error(&mut session, "create_object", request);
    assert!(text.contains("the font has no `\u{4e2d}`"), "{text}");

    // A handle with two bends, and a spring.
    let sweep = |start: Value, pieces: Value| {
        json!([{ "name": "sweep", "do": { "add": { "shape": { "sweep": {
        "outline": { "circle": { "radius_mm": 2 } },
        "path": { "start_mm": start, "pieces": pieces }
    } } } } }])
    };
    let handle = sweep(
        json!([0, 0, 0]),
        json!([
            { "line": { "to_mm": [0, 0, 20] } },
            { "arc": { "through_mm": ["10 - 10 * cos(pi / 4)", 0, "20 + 10 * sin(pi / 4)"], "to_mm": [10, 0, 30] } },
            { "line": { "to_mm": [50, 0, 30] } }
        ]),
    );
    near(
        changes(&mut session, handle)[0],
        4.0 * PI * (60.0 + 5.0 * PI),
    );
    let spring = sweep(
        json!([10, 0, 0]),
        json!([
            { "helix": { "center_mm": [0, 0], "turns": 2.5, "pitch_mm": 6 } }
        ]),
    );
    let length = 2.5 * (400.0 * PI * PI + 36.0_f64).sqrt();
    near(changes(&mut session, spring)[0], 4.0 * PI * length);
}

#[test]
fn surfaces_are_reshaped() {
    let mut session = Session::default();
    let step = |action: Value| json!({ "name": "change", "do": action });
    let top = json!([0, 0, 1]);
    let wide = json!({ "from_mm": [-15, -10, 5], "to_mm": [15, 10, 15] });

    // A pattern on the top adds half of its height, and flattening takes it away again.
    let ribs = |depth: f64| {
        json!({ "name": "ribs", "do": { "texture": {
        "pattern": "ribs", "size_mm": 4, "depth_mm": depth, "on": { "facing": { "normal": top } }
    } } })
    };
    let flat = step(json!({ "flatten": { "at_mm": [0, 0, 10], "normal": top, "reach_mm": 1 } }));
    for depth in [0.5, -0.5] {
        let found = changes(&mut session, json!([block(), ribs(depth), flat]));
        assert!((found[1] / (600.0 * depth) - 1.0).abs() < 0.1, "{found:?}");
        assert!((found[1] + found[2]).abs() < 1e-6, "{found:?}");
    }
    for pattern in ["diamonds", "bumps", "rough"] {
        let grip = json!([
            { "name": "knob", "do": { "add": { "shape": { "cylinder": { "radius_mm": 10, "height_mm": 12 } } } } },
            step(json!({ "texture": { "pattern": pattern, "size_mm": 3, "depth_mm": 0.6,
                "on": { "around": {} } } }))
        ]);
        let found = changes(&mut session, grip)[1];
        assert!(
            found > 40.0 && found < 0.6 * 240.0 * PI,
            "{pattern}: {found}"
        );
    }

    // A detail disappears with its edges.
    let hole = json!({ "name": "hole", "do": { "remove": {
        "shape": { "cylinder": { "radius_mm": 3, "height_mm": 12 } }, "at_mm": [0, 0, -1]
    } } });
    let erase = |from: f64| {
        step(json!({ "erase": { "within": { "from_mm": [-4, -4, from], "to_mm": [4, 4, 11] } } }))
    };
    let found = changes(&mut session, json!([block(), hole, erase(-1.0)]));
    assert!((found[1] + found[2]).abs() < 1e-6);
    let request = json!({ "name": "part", "recipe": { "steps": [block(), hole, erase(5.0)] } });
    let text = error(&mut session, "create_object", request);
    assert!(text.contains("no detail"), "{text}");

    // Coarse, then round again. The prism has 16 sides.
    let prism = json!({ "name": "prism", "do": { "add": { "shape": { "extrusion": {
        "outline": { "regular_polygon": { "sides": 16, "radius_mm": 10 } }, "height_mm": 10
    } } } } });
    let found = changes(&mut session, json!([prism, step(json!({ "refine": {} }))]));
    near(found[0] + found[1], 1000.0 * PI);
    near(found[0], 4000.0 * (2.0 - 2.0_f64.sqrt()).sqrt());

    for change in [
        json!({ "twist": { "angle_rad": "pi / 2" } }),
        json!({ "bend": { "axis": [1, 0, 0], "at_mm": [-20, 0, 5], "towards": top, "angle_rad": "pi / 2" } }),
        json!({ "simplify": { "error_mm": 0.05 } }),
        json!({ "smooth": {} }),
        json!({ "flatten": { "at_mm": [0, 0, 10], "normal": top, "reach_mm": 1, "within": wide } }),
    ] {
        let found = changes(&mut session, json!([block(), step(change.clone())]));
        assert!(found[1].abs() < 0.01 * found[0], "{change}: {found:?}");
    }
    let found = changes(
        &mut session,
        json!([block(), step(json!({ "taper": { "end_scale": 0.5 } }))]),
    );
    near(found[0] + found[1], 12000.0 * 1.75 / 3.0);
}

#[test]
fn an_object_is_cut_into_pieces() {
    let mut session = Session::default();
    let block = json!({ "name": "block", "do": { "add": {
        "shape": { "box": { "size_mm": [40, 30, 20] } }, "at_mm": [100, 0, 0] } } });
    changes(&mut session, json!([block]));
    let split = |session: &mut Session, request: Value| {
        let made = call(session, "split_object", request);
        let objects = made["objects"].as_array().unwrap().iter();
        let ids: Vec<Value> = objects.map(|object| object["object"].clone()).collect();
        let sizes = ids.iter().map(|id| {
            let measured = call(session, "inspect_object", json!({ "object": id }));
            assert_eq!(measured["is_closed"], true);
            [0, 1, 2].map(|axis| number(&measured["size_mm"][axis]).round())
        });
        let sizes = sizes.collect::<Vec<_>>();
        (made, ids, sizes)
    };
    let (made, ids, sizes) = split(
        &mut session,
        json!({ "object": 1, "axis": "x", "pieces": 4 }),
    );
    assert_eq!(sizes, [[10.0, 30.0, 20.0]; 4]);
    // In a row with some room between them.
    let place = |index: usize| number(&made["objects"][index]["placement"]["offset_mm"][0]);
    near(place(1) - place(0), 15.0);
    assert!((place(0) + place(3)).abs() < 1e-9);
    // A piece can be cut again, after it was turned and scaled.
    let placement = json!({ "rotation": [1, 1, 0, 0], "scale": [2, 1, 1] });
    call(
        &mut session,
        "place_object",
        json!({ "object": ids[0], "placement": placement }),
    );
    let request = json!({ "object": ids[0], "axis": "z", "at_mm": [5, 12] });
    let (_, _, sizes) = split(&mut session, request);
    assert_eq!(
        sizes,
        [[20.0, 20.0, 5.0], [20.0, 20.0, 7.0], [20.0, 20.0, 18.0]]
    );
    // One undo brings the whole back.
    for _ in 0..3 {
        call(&mut session, "undo_change", json!({}));
    }
    call(&mut session, "inspect_object", json!({ "object": 1 }));
    for wrong in [
        json!({ "axis": "x", "pieces": 1 }),
        json!({ "axis": "x", "at_mm": [40] }),
    ] {
        let mut request = wrong;
        request["object"] = json!(1);
        error(&mut session, "split_object", request);
    }
}

#[test]
fn shapes_stand_on_faces() {
    let mut session = Session::default();
    let block = json!({ "name": "block", "do": { "add": {
        "shape": { "box": { "size_mm": [40, 30, 20] } }, "at_mm": [100, 0, 0] } } });
    let sides = json!([{ "towards": [0, -1, 0] }, { "towards": [0, 1, 0] }, { "towards": [1, 0, 0] },
        { "towards": [-1, 0, 0] }]);
    let cubes = json!({ "name": "cubes", "do": { "add": {
        "shape": { "box": { "size_mm": [10, 10, 10] } }, "on": sides } } });
    let hole = json!({ "name": "hole", "do": { "remove": {
        "shape": { "box": { "size_mm": [4, 2, 6] } }, "at_mm": [3, 0, -5],
        "on": [{ "towards": [0, -1, 0], "within": { "from_mm": [0, -100, 0], "to_mm": [200, -20, 20] } }] } } });
    let found = changes(&mut session, json!([block, cubes, hole]));
    near(found[1], 4000.0);
    near(found[2], -40.0);
    let measured = call(&mut session, "inspect_object", json!({ "object": 1 }));
    assert_eq!(measured["size_mm"], json!([60.0, 50.0, 20.0]));
    let listed = call(&mut session, "list_faces", json!({ "object": 1 }));
    let front = &listed["faces"][0];
    assert_eq!(
        (&front["side"], &front["center_mm"]),
        (&json!("front"), &json!([100.0, -15.0, 10.0]))
    );

    // After turning it, the sides are those that the user sees.
    call(
        &mut session,
        "turn_object",
        json!({ "object": 1, "axis": [0, 0, 1], "angle_rad": std::f64::consts::FRAC_PI_2 }),
    );
    let turned = call(&mut session, "list_faces", json!({ "object": 1 }));
    near(number(&turned["faces"][0]["towards"][0]), -1.0);

    let nowhere = json!({ "name": "part", "recipe": { "steps": [{ "name": "peg", "do": { "add": {
        "shape": { "box": { "size_mm": [1, 1, 1] } }, "on": [{ "towards": [0, 0, 1] }] } } }] } });
    assert!(error(&mut session, "create_object", nowhere).contains("nothing yet"));
}

#[test]
fn whole_faces_move_and_give_their_outline() {
    let mut session = Session::default();
    let plate = json!({ "name": "plate", "do": { "add": {
        "shape": { "box": { "size_mm": [40, 30, 10] } } } } });
    let hole = json!({ "name": "hole", "do": { "remove": {
        "shape": { "cylinder": { "radius_mm": 4, "height_mm": 30 } }, "at_mm": [0, 0, -5] } } });
    let higher = json!({ "name": "higher", "do": { "move_face": {
        "towards": [0, 0, 1], "distance_mm": 5 } } });
    let everywhere = json!({ "from_mm": [-10, -10, -10], "to_mm": [10, 10, 30] });
    let wider = json!({ "name": "wider", "do": { "move_face": {
        "within": everywhere, "distance_mm": -1 } } });
    let lid = json!({ "name": "lid", "do": { "add": {
        "shape": { "face_outline": { "margin_mm": -1, "height_mm": 2 } },
        "on": [{ "towards": [0, 0, 1] }] } } });
    let groove = json!({ "name": "groove", "do": { "remove": {
        "shape": { "face_outline": { "margin_mm": -3, "height_mm": -1 } },
        "on": [{ "towards": [0, 0, -1] }] } } });
    let steps = json!([plate, hole, higher, wider, lid, groove]);
    let found = changes(&mut session, steps.clone());
    let close = |value: f64, expected: f64| {
        assert!((value / expected - 1.0).abs() < 2e-3, "{value} {expected}");
    };
    close(found[2], 5.0 * (1200.0 - 16.0 * PI));
    close(found[3], -15.0 * 9.0 * PI);
    // A hole in the face becomes wider where the outline becomes narrower.
    close(found[4], 2.0 * (38.0 * 28.0 - 36.0 * PI));
    close(found[5], -(34.0 * 24.0 - 64.0 * PI));

    let listed = call(&mut session, "list_faces", json!({ "object": 1 }));
    let exact = listed["exact"].as_array().unwrap();
    assert_eq!(listed["exact_count"], json!(exact.len()));
    let wall = exact.iter().find(|face| face["kind"] == "cylinder");
    let wall = wall.unwrap();
    near(number(&wall["radius_mm"]), 5.0);
    assert_eq!(wall["is_hollow"], json!(true));
    near(number(&wall["axis"][2]).abs(), 1.0);

    let mut wrong = |step: serde_json::Value| {
        let mut steps = steps.as_array().unwrap()[..2].to_vec();
        steps.push(json!({ "name": "wrong", "do": step }));
        let request = json!({ "name": "part", "recipe": { "steps": steps } });
        error(&mut session, "create_object", request)
    };
    let nothing = json!({ "move_face": { "distance_mm": 1 } });
    assert!(wrong(nothing).contains("say which face"));
    let nowhere = json!({ "move_face": { "towards": [1, 1, 1], "distance_mm": 1 } });
    assert!(wrong(nowhere).contains("list_faces"));
    let ball = json!({ "name": "ball", "do": { "add": {
        "shape": { "sphere": { "radius_mm": 5 } }, "at_mm": [12, 0, 10] } } });
    let request = json!({ "name": "part", "recipe": { "steps": [block(), ball,
        { "name": "higher", "do": { "move_face": { "towards": [0, 0, 1], "outermost": true, "distance_mm": 5 } } }] } });
    let round = error(&mut Session::default(), "create_object", request);
    assert!(
        round.contains("does not end there in a flat face"),
        "{round}"
    );
    let closed = json!({ "move_face": { "within": everywhere, "distance_mm": 6 } });
    assert!(wrong(closed).contains("erase"));
    let loose = json!({ "add": { "shape": { "face_outline": { "height_mm": 2 } } } });
    assert!(wrong(loose).contains("needs `on`"));
}

#[test]
fn a_pattern_in_a_box_goes_around_a_smooth_cylinder() {
    let mut session = Session::default();
    let ribs = json!([
        { "name": "cap", "do": { "add": { "shape": { "cylinder": { "radius_mm": 18, "height_mm": 14 } } } } },
        { "name": "soft", "do": { "round": { "radius_mm": 2,
            "edges": { "within": { "from_mm": [-50, -50, 0], "to_mm": [50, 50, 0] } } } } },
        { "name": "grip", "do": { "texture": { "pattern": "ribs", "size_mm": 3, "depth_mm": 0.8,
            "on": { "around": {} }, "within": { "from_mm": [-50, -50, 3], "to_mm": [50, 50, 13] } } } },
        { "name": "inside", "do": { "remove": {
            "shape": { "thread": { "diameter_mm": 30, "pitch_mm": 3, "length_mm": 14, "clearance_mm": 0.2 } }, "at_mm": [0, 0, 3] } } }
    ]);
    let found = changes(&mut session, ribs)[2];
    near(found, 0.4 * 36.0 * PI * 9.2);
    // Ribs all around, not one wave: the part reaches as far to all sides.
    let measured = call(&mut session, "inspect_object", json!({ "object": 1 }));
    for axis in 0..2 {
        let ends = (
            number(&measured["min_mm"][axis]),
            number(&measured["max_mm"][axis]),
        );
        assert!((ends.0 + ends.1).abs() < 0.1, "{ends:?}");
    }
    let checked = call(&mut session, "check_object", json!({ "object": 1 }));
    let issues = checked["issues"].as_array().unwrap();
    assert!(
        issues.iter().all(|issue| issue["kind"] != "thin_wall"),
        "{checked}"
    );
    assert!(number(&measured["triangles"]) < 60_000.0, "{measured}");
}

#[test]
fn a_handle_gets_a_fillet_at_its_foot() {
    let mut session = Session::default();
    // The bar ends at the foot after a bend.
    let bend = json!({ "arc": {
        "through_mm": ["10 * cos(pi / 4) - 10", 0, "15 + 10 * sin(pi / 4)"], "to_mm": [0, 0, 15]
    } });
    let steps = json!([
        { "name": "bar", "do": { "add": { "shape": { "sweep": {
            "outline": { "rectangle": { "width_mm": 8, "depth_mm": 12, "corner_radius_mm": 3 } },
            "path": { "start_mm": [-10, 0, 25], "pieces": [bend, { "line": { "to_mm": [0, 0, 0] } }] }
        } } } } },
        { "name": "foot", "do": { "add": { "shape": { "cylinder": { "radius_mm": 10, "height_mm": 4 } } } } },
        { "name": "fillet", "do": { "round": { "radius_mm": 1.5, "edges": { "kind": "inner" } } } }
    ]);
    let found = changes(&mut session, steps)[2];
    let depth = 1.5 * (10.0 - 3.0 * PI) / (12.0 - 3.0 * PI);
    near(
        found,
        1.5 * 1.5 * (1.0 - PI / 4.0) * (16.0 + 2.0 * PI * (3.0 + depth)),
    );
}

#[test]
fn only_real_walls_count_as_thin() {
    let mut session = Session::default();
    let check = |session: &mut Session, object: u32| {
        let checked = call(session, "check_object", json!({ "object": object }));
        let issues = checked["issues"].as_array().unwrap().clone();
        issues.iter().any(|issue| issue["kind"] == "thin_wall")
    };
    // A sharp corner has no width at its tip.
    changes(
        &mut session,
        json!([{ "name": "wedge", "do": { "add": { "shape": { "extrusion": {
        "outline": { "polygon": { "points_mm": [[0, 0], [40, 0], [0, 10]] } }, "height_mm": 5
    } } } } }]),
    );
    assert!(!check(&mut session, 1));
    // Two blocks with a thin wall between them.
    let block = |x: f64| {
        json!({ "name": format!("block {x}"), "do": { "add": {
        "shape": { "box": { "size_mm": [10, 10, 5] } }, "at_mm": [x, 0, 0] } } })
    };
    let wall = json!({ "name": "wall", "do": { "add": {
        "shape": { "box": { "size_mm": [12, 0.2, 5] } }, "at_mm": [10, 0, 0] } } });
    changes(&mut session, json!([block(0.0), block(20.0), wall]));
    assert!(check(&mut session, 2));
}
