//! Commands that describe a model, and what all commands share.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use slicerin_engine::{
    Bytes, DefectName, DiagnosticGroup, ImportModel, InspectObject, ListObjects, NamedFile,
    ObjectId, ObjectSummary, OperationError, SectionObject, Session, Severity, is_photo,
};
use thiserror::Error;

use crate::SectionArgs;

/// Why a command failed.
#[derive(Debug, Error)]
pub enum CommandError {
    #[error("cannot open {}: {source}", path.display())]
    Open { path: PathBuf, source: io::Error },
    #[error("cannot write {}: {source}", path.display())]
    Save { path: PathBuf, source: io::Error },
    #[error("{}: {source}", path.display())]
    Import {
        path: PathBuf,
        source: OperationError,
    },
    #[error("{}: {source}", path.display())]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("{0}")]
    Operation(#[from] OperationError),
    #[error("`{0}` must have the form NAME=VALUE")]
    Parameter(String),
    #[error("there is no object {object}: the file has {objects}")]
    NoSuchObject { object: usize, objects: usize },
    #[error("{} is not one of the models of the job", path.display())]
    NotInJob { path: PathBuf },
    #[error("{}: the name must end in .3mf or .stl", path.display())]
    Format { path: PathBuf },
    #[error("cannot write the result: {0}")]
    Write(#[from] io::Error),
}

/// Prints what files contain.
pub fn inspect(files: &[PathBuf], output: &mut impl Write) -> Result<(), CommandError> {
    let mut session = Session::default();
    import_all(&mut session, files)?;
    let objects = session.run(&ListObjects {}, &())?.objects;
    for (index, object) in objects.iter().enumerate() {
        if objects.len() > 1 {
            let gap = if index > 0 { "\n" } else { "" };
            writeln!(output, "{gap}object     {} ({})", index + 1, object.name)?;
        }
        describe(&mut session, object.object, output)?;
    }
    Ok(())
}

pub fn describe(
    session: &mut Session,
    object: ObjectId,
    output: &mut impl Write,
) -> Result<(), CommandError> {
    let found = session.run(&InspectObject { object }, &())?;
    let [x, y, z] = found.size_mm;
    writeln!(output, "size       {x:.3} x {y:.3} x {z:.3} mm")?;
    let [x, y, z] = found.min_mm;
    writeln!(output, "from       {x:.3}, {y:.3}, {z:.3}")?;
    let [x, y, z] = found.max_mm;
    writeln!(output, "to         {x:.3}, {y:.3}, {z:.3}")?;
    writeln!(output, "triangles  {}", found.triangles)?;
    writeln!(output, "vertices   {}", found.vertices)?;
    writeln!(output, "shells     {}", found.shells)?;
    writeln!(output, "area       {:.3} mm²", found.area_mm2)?;
    match found.volume_mm3 {
        Some(volume) => writeln!(output, "volume     {volume:.3} mm³")?,
        None => writeln!(output, "volume     unknown")?,
    }
    let closed = if found.is_closed { "yes" } else { "no" };
    writeln!(output, "closed     {closed}")?;

    for scan in &found.scans {
        writeln!(output, "points     {}", scan.points)?;
        writeln!(
            output,
            "scan       noise {:.3} mm, details from {:.3} mm",
            scan.noise_mm, scan.detail_mm
        )?;
        writeln!(
            output,
            "distance   half of the points within {:.3} mm, 99 % within {:.3} mm",
            scan.usual_distance_mm, scan.largest_distance_mm
        )?;
        for fit in &scan.alignments {
            writeln!(
                output,
                "joined     {}: {:.0} % overlap, {:.3} mm apart",
                fit.file,
                100.0 * fit.overlap,
                fit.error_mm
            )?;
        }
        if let Some(photos) = &scan.photos {
            writeln!(
                output,
                "photos     {} used in {} pairs, marks {:.2} pixels off, points about {:.3} mm off",
                photos.used, photos.pairs, photos.marks_error_px, photos.error_mm
            )?;
            if photos.outlines >= 0.01 {
                let share = 100.0 * photos.outlines;
                writeln!(
                    output,
                    "outlines   {share:.0} % of the points come only from them"
                )?;
            }
            for photo in &photos.left_out {
                writeln!(output, "left out   {}: {}", photo.file, photo.reason)?;
            }
        }
        let share = 100.0 * scan.guessed;
        writeln!(output, "guessed    {share:.1} % of the surface")?;
    }

    let repairs = found.repairs;
    if repairs.moved_vertices > 0 {
        writeln!(
            output,
            "repaired   {} vertices moved, at most {:.4} mm",
            repairs.moved_vertices, repairs.error_mm
        )?;
    }
    if repairs.dropped_triangles > 0 {
        writeln!(
            output,
            "repaired   {} triangles without area left out",
            repairs.dropped_triangles
        )?;
    }
    if repairs.turned {
        writeln!(output, "repaired   the surface was inside out")?;
    }
    for defect in found.defects {
        let name = match defect.kind {
            DefectName::OpenEdge => "edges at a hole",
            DefectName::MisorientedEdge => "edges between triangles that face opposite sides",
            DefectName::CrowdedEdge => "edges with more than two triangles",
            DefectName::PinchedVertex => "vertices where parts touch at a point",
        };
        let (count, [x, y, z]) = (defect.count, defect.first_mm);
        writeln!(
            output,
            "defect     {count} {name}, the first at {x:.3}, {y:.3}, {z:.3}"
        )?;
    }
    Ok(())
}

/// Prints or draws the section of a layer.
pub fn section(args: &SectionArgs, output: &mut impl Write) -> Result<(), CommandError> {
    let mut session = Session::default();
    let objects = import(&mut session, &args.file)?;
    let object = args.object.checked_sub(1);
    let object = object.and_then(|index| objects.get(index));
    let object = object.ok_or(CommandError::NoSuchObject {
        object: args.object,
        objects: objects.len(),
    })?;
    let request = SectionObject {
        object: object.object,
        layer: args.layer,
        layer_height_mm: Some(args.layer_height),
        first_layer_height_mm: Some(args.first_layer_height.unwrap_or(args.layer_height)),
        draw: args.svg,
    };
    let found = session.run(&request, &())?;
    warn(&found.diagnostics);
    if let Some(svg) = found.svg {
        write!(output, "{svg}")?;
        return Ok(());
    }
    writeln!(output, "layer      {} of {}", args.layer, found.layers)?;
    writeln!(output, "z          {:.4} mm", found.z_mm)?;
    writeln!(output, "area       {:.3} mm²", found.area_mm2)?;
    writeln!(output, "perimeter  {:.3} mm", found.perimeter_mm)?;
    writeln!(output, "parts      {}", found.parts)?;
    writeln!(output, "holes      {}", found.holes)?;
    Ok(())
}

/// Logs what the user should know about a result. What is harmless only appears with
/// `RUST_LOG=info`.
pub fn warn(diagnostics: &[DiagnosticGroup]) {
    for group in diagnostics {
        let [x, y] = group.first_position_mm;
        let text = format!(
            "{}: {} times, first in layer {} at {x:.3}, {y:.3}. {}",
            group.message, group.count, group.first_layer, group.cause
        );
        match group.severity {
            Severity::Harmless => tracing::info!("{text}"),
            Severity::Warning => {
                tracing::warn!("{text} {}", group.advice.as_deref().unwrap_or_default());
            }
        }
    }
}

/// Reads a file.
pub fn read(path: &Path) -> Result<Vec<u8>, CommandError> {
    std::fs::read(path).map_err(|source| CommandError::Open {
        path: path.to_owned(),
        source,
    })
}

/// Adds the objects of a file to the document.
pub fn import(session: &mut Session, path: &Path) -> Result<Vec<ObjectSummary>, CommandError> {
    let content = read(path)?;
    import_files(session, path, content, Vec::new())
}

/// Adds the objects of several files, and returns how many were opened. All photos are one object.
pub fn import_all(session: &mut Session, paths: &[PathBuf]) -> Result<usize, CommandError> {
    let mut count = 0;
    let mut photos = Vec::new();
    for path in paths {
        let content = read(path)?;
        if is_photo(&content) {
            photos.push((path, content));
        } else {
            import_files(session, path, content, Vec::new())?;
            count += 1;
        }
    }
    let mut photos = photos.into_iter();
    if let Some((path, content)) = photos.next() {
        let others = photos.map(|(path, content)| NamedFile {
            name: name(path),
            content: Bytes(content),
        });
        import_files(session, path, content, others.collect())?;
        count += 1;
    }
    Ok(count)
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn import_files(
    session: &mut Session,
    path: &Path,
    content: Vec<u8>,
    others: Vec<NamedFile>,
) -> Result<Vec<ObjectSummary>, CommandError> {
    let request = ImportModel {
        name: name(path),
        content: Bytes(content),
        others,
        ..ImportModel::default()
    };
    let added = session.run(&request, &());
    let added = added.map_err(|source| CommandError::Import {
        path: path.to_owned(),
        source,
    })?;
    Ok(added.objects)
}
