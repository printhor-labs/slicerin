//! The document as resources, which a client can read without a tool.

use serde_json::{Value, json};
use slicerin_engine::{
    GetSettings, InspectObject, ListObjects, ObjectId, Operation, PlanId, SaveJob, Session,
    WriteGcode,
};

use crate::protocol::Problem;

const JOB: &str = "slicerin://job";
const SETTINGS: &str = "slicerin://settings";
const OBJECTS: &str = "slicerin://objects/";
const PLANS: &str = "slicerin://plans/";
const JSON: &str = "application/json";
const GCODE: &str = "text/x.gcode";

/// All resources of a document.
pub fn list(session: &mut Session) -> Result<Vec<Value>, Problem> {
    let mut resources = vec![
        json!({
            "uri": JOB,
            "name": "job",
            "description": "The document as a job file, which repeats it without this server.",
            "mimeType": JSON,
        }),
        json!({
            "uri": SETTINGS,
            "name": "settings",
            "description": "The settings of the machine, the material and the process.",
            "mimeType": JSON,
        }),
    ];
    let objects = session.run(&ListObjects {}, &()).map_err(internal)?;
    resources.extend(objects.objects.iter().map(|object| {
        json!({
            "uri": format!("{OBJECTS}{}", object.object),
            "name": object.name,
            "description": "Size, volume and defects of an object.",
            "mimeType": JSON,
        })
    }));
    resources.extend(session.latest_plan().map(|plan| {
        json!({
            "uri": format!("{PLANS}{plan}/gcode"),
            "name": format!("plan-{plan}.gcode"),
            "description": "The latest plan as G-code, after verifying it.",
            "mimeType": GCODE,
        })
    }));
    Ok(resources)
}

/// The content of a resource.
pub fn read(session: &mut Session, uri: &str) -> Result<Value, Problem> {
    let unknown = || Problem::params(format!("there is no resource `{uri}`"));
    let (kind, text) = if uri == JOB {
        (JSON, written(session, &SaveJob {})?)
    } else if uri == SETTINGS {
        (JSON, written(session, &GetSettings {})?)
    } else if let Some(object) = uri.strip_prefix(OBJECTS) {
        let object = ObjectId(object.parse().map_err(|_| unknown())?);
        (JSON, written(session, &InspectObject { object })?)
    } else if let Some(plan) = uri.strip_prefix(PLANS) {
        let plan = plan.strip_suffix("/gcode").ok_or_else(unknown)?;
        let plan = PlanId(plan.parse().map_err(|_| unknown())?);
        let gcode = session.run(&WriteGcode { plan }, &());
        (GCODE, gcode.map_err(internal)?.text)
    } else {
        return Err(unknown());
    };
    Ok(json!([{ "uri": uri, "mimeType": kind, "text": text }]))
}

fn written<O: Operation>(session: &mut Session, operation: &O) -> Result<String, Problem> {
    let response = session.run(operation, &()).map_err(internal)?;
    serde_json::to_string_pretty(&response).map_err(internal)
}

fn internal(error: impl std::fmt::Display) -> Problem {
    Problem::params(error.to_string())
}
