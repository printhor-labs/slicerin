//! From a model to G-code.

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};

use slicerin_engine::{
    ArrangeObjects, Bytes, ChangeSettings, ExportFailure, Gcode, GetSettings, JobFile, Monitor,
    OpenJob, Operation, PlanObjects, PlanSummary, Profile, Report, Role, SaveJob, Session,
    Settings, Stage, StageFile, WriteGcode, catalogue, stage_files,
};

use crate::SliceArgs;
use crate::commands::{CommandError, import_all, read, warn};

/// Slices models and writes the G-code. The totals go to standard output, or to the
/// log if the G-code is there.
pub fn slice(args: &SliceArgs, output: &mut impl Write) -> Result<(), CommandError> {
    let mut session = Session::default();
    if let Some(job) = &args.job {
        open_job(&mut session, job, &args.files)?;
    } else {
        if let Some(path) = &args.settings {
            let settings: Settings = read_json(path)?;
            session.run(&ChangeSettings { settings }, &())?;
        }
        if import_all(&mut session, &args.files)? > 1 {
            session.run(&ArrangeObjects::default(), &())?;
        }
    }
    if let Some(path) = &args.save_job {
        let job = session.run(&SaveJob {}, &())?;
        save(path, to_json(path, &job)?)?;
    }

    let result = write(&mut session, args, output);
    if let (Err(CommandError::Operation(_)), Some(path)) = (&result, &args.save_failure) {
        let case = session.run(&ExportFailure {}, &())?;
        save(path, &case.content.0)?;
        let [x, y, z] = case.size_mm;
        tracing::info!(
            "saved the failure: {} triangles, {x:.1} × {y:.1} × {z:.1} mm, {}",
            case.triangles,
            if case.is_repeated {
                "which fail in the same way"
            } else {
                "which do not fail in the same way"
            }
        );
    }
    result
}

/// Plans the document and writes its G-code.
fn write(
    session: &mut Session,
    args: &SliceArgs,
    output: &mut impl Write,
) -> Result<(), CommandError> {
    let planned = match &args.dump {
        None => session.run(&PlanObjects::default(), &())?,
        Some(folder) => plan_and_dump(session, folder, args.layer)?,
    };
    warn(&planned.diagnostics);
    let Gcode { text, report } = session.run(&WriteGcode { plan: planned.plan }, &())?;
    match &args.output {
        Some(path) => {
            save(path, text)?;
            describe(&planned, &report, output)?;
        }
        None => {
            output.write_all(text.as_bytes())?;
            tracing::info!("{:.0} s, {:.0} mm", report.duration_s, report.filament_mm);
        }
    }
    Ok(())
}

/// Prints the default settings or their schema.
pub fn settings(schema: bool, output: &mut impl Write) -> Result<(), CommandError> {
    let path = Path::new("settings");
    let text = if schema {
        let all = catalogue();
        let change = all.iter().find(|entry| entry.name == ChangeSettings::NAME);
        to_json(path, &change.map(|entry| &entry.request))?
    } else {
        let current = Session::default().run(&GetSettings {}, &())?;
        to_json(path, &current.settings)?
    };
    output.write_all(text.as_bytes())?;
    Ok(())
}

/// Opens a job. Its models are next to it, unless they are given.
pub fn open_job(session: &mut Session, path: &Path, given: &[PathBuf]) -> Result<(), CommandError> {
    let job: JobFile = read_json(path)?;
    let sources = job.files();
    let mut rest: Vec<&PathBuf> = given.iter().collect();
    let mut files = Vec::new();
    for source in &sources {
        // Only the name counts, so that a job cannot refer to files somewhere else.
        let name = Path::new(&source.name).file_name().unwrap_or_default();
        let same_name = rest.iter().position(|file| file.file_name() == Some(name));
        // With a single model there is no doubt, even if the file has another name now.
        let is_single = sources.len() == 1 && rest.len() == 1;
        let found = same_name.or_else(|| is_single.then_some(0));
        let neighbour = path.with_file_name(name);
        let model = found.map_or(neighbour, |index| rest.remove(index).clone());
        files.push(Bytes(read(&model)?));
    }
    if let Some(file) = rest.first() {
        return Err(CommandError::NotInJob {
            path: file.to_path_buf(),
        });
    }
    session.run(&OpenJob { job, files }, &())?;
    Ok(())
}

/// Writes the intermediate results into a folder while planning.
struct Dump<'a> {
    folder: &'a Path,
    /// Counted from one. `None` for all.
    layer: Option<usize>,
    /// The first problem. A monitor cannot return it.
    error: RefCell<Option<CommandError>>,
}

impl Dump<'_> {
    fn write(&self, files: Vec<StageFile>) {
        for StageFile { name, content } in files {
            let mut error = self.error.borrow_mut();
            if error.is_none() {
                *error = save(&self.folder.join(name), &content).err();
            }
        }
    }
}

impl Monitor for Dump<'_> {
    fn is_cancelled(&self) -> bool {
        self.error.borrow().is_some()
    }

    fn stage(&self, stage: Stage) {
        if self.layer.is_none_or(|layer| layer == stage.layer + 1) {
            self.write(stage_files(&stage));
        }
    }
}

fn plan_and_dump(
    session: &mut Session,
    folder: &Path,
    layer: Option<usize>,
) -> Result<PlanSummary, CommandError> {
    std::fs::create_dir_all(folder).map_err(|source| CommandError::Save {
        path: folder.to_owned(),
        source,
    })?;
    let dump = Dump {
        folder,
        layer,
        error: RefCell::default(),
    };
    let planned = session.run(&PlanObjects::default(), &dump);
    if let Some(error) = dump.error.take() {
        return Err(error); // It is why the plan was cancelled.
    }
    let planned = planned?;
    let layers = match layer {
        Some(layer) => layer..=layer,
        None => 1..=planned.layers,
    };
    for layer in layers {
        dump.write(session.motion_files(planned.plan, layer)?);
    }
    match dump.error.take() {
        Some(error) => Err(error),
        None => Ok(planned),
    }
}

fn describe(
    planned: &PlanSummary,
    report: &Report,
    output: &mut impl Write,
) -> Result<(), CommandError> {
    let minutes = (report.duration_s / 60.0).round();
    writeln!(output, "layers     {}", planned.layers)?;
    let is_print = planned.profile == Profile::Printer;
    if is_print {
        writeln!(output, "time       about {minutes} min, without heating")?;
        writeln!(output, "filament   {:.3} m", report.filament_mm / 1000.0)?;
        writeln!(output, "volume     {:.1} mm³", report.volume_mm3)?;
    } else {
        writeln!(output, "time       about {:.0} s", report.duration_s)?;
    }
    if planned.profile == Profile::Mill {
        writeln!(output, "removed    {:.1} mm³", report.removed_mm3)?;
        if let Some(found) = &report.difference {
            let share = 100.0 * found.matching_share;
            writeln!(
                output,
                "matches    {share:.1} % of the surface that the cutters see"
            )?;
            let (left, height) = (found.left_mm3, found.left_height_mm);
            writeln!(
                output,
                "left over  {left:.1} mm³, up to {height:.2} mm high"
            )?;
            if let Some(hidden) = found.unreachable_mm3 {
                writeln!(
                    output,
                    "hidden     {hidden:.1} mm³ that no cutter from above reaches"
                )?;
            }
        }
    }
    for deposit in &report.deposits {
        let name = match deposit.role {
            Role::OuterWall => "outer wall",
            Role::InnerWall => "inner walls",
            Role::SolidInfill => "solid infill",
            Role::Infill => "infill",
            Role::Skirt => "skirt",
            Role::Bridge => "bridges",
            Role::Support => "supports",
            Role::Brim => "brim",
            Role::Overhang => "overhanging walls",
            Role::PrimeLine => "prime line",
            Role::Cut => "cuts",
            Role::Engrave => "engraving",
            Role::Score => "lines",
            Role::Rough => "roughing",
            Role::Finish => "finish",
            Role::Drill => "drilling",
            Role::Entry => "ways in, out",
        };
        if is_print {
            writeln!(output, "  {name:<13}{:.1} mm³", deposit.volume_mm3)?;
        } else {
            writeln!(output, "  {name:<13}{:.2} m", deposit.length_mm / 1000.0)?;
        }
    }
    writeln!(output, "travel     {:.1} m", report.travel_mm / 1000.0)?;
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, CommandError> {
    serde_json::from_slice(&read(path)?).map_err(|source| CommandError::Json {
        path: path.to_owned(),
        source,
    })
}

pub fn to_json(path: &Path, value: &impl serde::Serialize) -> Result<String, CommandError> {
    let text = serde_json::to_string_pretty(value);
    let text = text.map_err(|source| CommandError::Json {
        path: PathBuf::from(path),
        source,
    })?;
    Ok(text + "\n")
}

pub fn save(path: &Path, content: impl AsRef<[u8]>) -> Result<(), CommandError> {
    std::fs::write(path, content).map_err(|source| CommandError::Save {
        path: path.to_owned(),
        source,
    })
}
