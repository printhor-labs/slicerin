//! The command that writes models for other programs.

use std::io::Write;
use std::path::Path;

use slicerin_engine::{
    ArrangeObjects, ExportModel, ExportedModel, MakePhotoSheet, ModelFormat, Session,
};

use crate::ExportArgs;
use crate::commands::{CommandError, import_all};
use crate::slice::{open_job, save};

/// Writes the objects of models or of a job as one file.
pub fn export(args: &ExportArgs, output: &mut impl Write) -> Result<(), CommandError> {
    let mut session = Session::default();
    if let Some(job) = &args.job {
        open_job(&mut session, job, &args.files)?;
    } else {
        if import_all(&mut session, &args.files)? > 1 {
            session.run(&ArrangeObjects::default(), &())?;
        }
    }
    let written = write_model(&mut session, &args.output)?;
    writeln!(output, "objects    {}", written.objects.len())?;
    writeln!(output, "triangles  {}", written.triangles)?;
    writeln!(output, "bytes      {}", written.content.0.len())?;
    Ok(())
}

/// Writes the sheet for photos, and says how to use it.
pub fn photo_sheet(path: &Path, output: &mut impl Write) -> Result<(), CommandError> {
    let sheet = Session::default().run(&MakePhotoSheet {}, &())?;
    save(path, &sheet.content.0)?;
    writeln!(output, "{}", sheet.instructions)?;
    Ok(())
}

/// Writes all objects of the document. The name of the file decides the format.
pub fn write_model(session: &mut Session, path: &Path) -> Result<ExportedModel, CommandError> {
    let format = ModelFormat::of_file(&path.to_string_lossy());
    let format = format.ok_or_else(|| CommandError::Format {
        path: path.to_owned(),
    })?;
    let objects = Vec::new();
    let written = session.run(&ExportModel { objects, format }, &())?;
    save(path, &written.content.0)?;
    Ok(written)
}
