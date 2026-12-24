//! The command that makes a part.

use std::io::Write;
use std::path::{Path, PathBuf};

use slicerin_engine::{
    CreateObject, Dimension, Operation as _, Recipe, SaveJob, Session, catalogue,
};

use crate::commands::{CommandError, describe};
use crate::export::write_model;
use crate::slice::{read_json, save, to_json};

/// Makes a part and prints what it is like.
pub fn make(
    recipe: Option<PathBuf>,
    parameters: &[String],
    save_job: Option<&Path>,
    export: Option<&Path>,
    output: &mut impl Write,
) -> Result<(), CommandError> {
    let path = recipe.unwrap_or_default();
    let mut recipe: Recipe = read_json(&path)?;
    for parameter in parameters {
        let parts = parameter.split_once('=');
        let (name, value) = parts.ok_or_else(|| CommandError::Parameter(parameter.clone()))?;
        let number = value.trim().parse().map(Dimension::Number);
        let value = number.unwrap_or_else(|_| Dimension::Calculation(value.to_owned()));
        recipe.parameters.insert(name.trim().to_owned(), value);
    }
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = name.into_owned();
    let mut session = Session::default();
    let made = session.run(&CreateObject { name, recipe }, &())?;
    for step in &made.steps {
        let change = step.volume_change_mm3;
        writeln!(output, "step       {}: {change:+.3} mm³", step.name)?;
    }
    describe(&mut session, made.object, output)?;
    if let Some(path) = save_job {
        let job = session.run(&SaveJob {}, &())?;
        save(path, to_json(path, &job)?)?;
    }
    if let Some(path) = export {
        write_model(&mut session, path)?;
    }
    Ok(())
}

/// Prints the JSON Schema of recipes.
pub fn schema(output: &mut impl Write) -> Result<(), CommandError> {
    let all = catalogue();
    let create = all.iter().find(|entry| entry.name == CreateObject::NAME);
    let text = to_json(Path::new("schema"), &create.map(|entry| &entry.request))?;
    output.write_all(text.as_bytes())?;
    Ok(())
}
