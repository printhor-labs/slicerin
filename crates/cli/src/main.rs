//! Command-line host for Slicerin.
//!
//! Logs go to standard error, so standard output stays free for results.

mod commands;
mod export;
mod make;
mod slice;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
use tracing_subscriber::EnvFilter;

/// Turns geometry into machine motion.
#[derive(Debug, Parser)]
#[command(name = "slicerin", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Describes a model and the defects of its surface.
    Inspect {
        /// A model (STL, 3MF or PLY), a drawing (SVG or DXF), a scan with points (PLY or XYZ), or the photos of one object
        /// (JPEG or PNG).
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Makes a part from a recipe, and describes it. Slice it with `slicerin slice --job`.
    Make {
        /// The recipe, in JSON. See `--schema`.
        #[arg(required_unless_present = "schema")]
        recipe: Option<PathBuf>,
        /// Dimensions of the recipe to change, such as `width=50`.
        #[arg(long = "set", value_name = "NAME=VALUE")]
        parameters: Vec<String>,
        /// Save the part as a job.
        #[arg(long, value_name = "JSON")]
        save_job: Option<PathBuf>,
        /// Write the part for other programs, as .3mf or .stl.
        #[arg(long, value_name = "FILE")]
        export: Option<PathBuf>,
        /// Describe recipes with a JSON Schema instead.
        #[arg(long)]
        schema: bool,
    },
    /// Shows the section of one layer.
    Section(SectionArgs),
    /// Turns models into G-code for a printer.
    Slice(SliceArgs),
    /// Writes models, or the parts of a job with all their changes, as one 3MF or STL file.
    Export(ExportArgs),
    /// Writes the sheet to print and put under an object before taking photos of it, as a PDF file.
    PhotoSheet {
        /// The new file.
        #[arg(long, short, value_name = "PDF", default_value = "photo-sheet.pdf")]
        output: PathBuf,
    },
    /// Prints the default settings as JSON, to edit them for `slice`.
    Settings {
        /// Describe the settings with a JSON Schema instead.
        #[arg(long)]
        schema: bool,
    },
}

#[derive(Debug, clap::Args)]
struct ExportArgs {
    /// Models, scans or photos. Several files are placed next to each other, but all photos show
    /// one object. With a job, they are only needed if they are not next to the job file.
    #[arg(required_unless_present = "job")]
    files: Vec<PathBuf>,
    /// The parts of a job that was saved with `--save-job` or in the app.
    #[arg(long, value_name = "JSON")]
    job: Option<PathBuf>,
    /// The new file. Its end decides the format: .3mf, which is open and exact, or .stl.
    #[arg(long, short, value_name = "FILE")]
    output: PathBuf,
}

#[derive(Debug, clap::Args)]
struct SectionArgs {
    /// An STL file, in millimetres, or a 3MF file.
    file: PathBuf,
    /// Which object of the file, counted from one.
    #[arg(long, value_name = "N", default_value_t = 1)]
    object: usize,
    /// The layer, counted from one at the bottom.
    #[arg(long, value_name = "N")]
    layer: usize,
    /// Height of the layers, in mm.
    #[arg(long, value_name = "MM", default_value_t = 0.2)]
    layer_height: f64,
    /// Height of the first layer, in mm. By default like the others.
    #[arg(long, value_name = "MM")]
    first_layer_height: Option<f64>,
    /// Write a drawing in SVG format instead of a description.
    #[arg(long)]
    svg: bool,
}

#[derive(Debug, clap::Args)]
struct SliceArgs {
    /// Models (STL, 3MF or PLY), drawings (SVG or DXF), scans with points (PLY or XYZ), or photos of one object (JPEG or
    /// PNG). Several files are placed next to each other. With a job, they are only needed if the
    /// models are not next to the job file.
    #[arg(required_unless_present = "job")]
    files: Vec<PathBuf>,
    /// Repeat a job that was saved with `--save-job`.
    #[arg(long, value_name = "JSON")]
    job: Option<PathBuf>,
    /// Settings that differ from the default ones. See `slicerin settings`.
    #[arg(long, value_name = "JSON", conflicts_with = "job")]
    settings: Option<PathBuf>,
    /// Where to write the G-code. By default it goes to standard output.
    #[arg(long, short, value_name = "GCODE")]
    output: Option<PathBuf>,
    /// Save the settings and references to the models, to repeat the job.
    #[arg(long, value_name = "JSON")]
    save_job: Option<PathBuf>,
    /// If it fails, save the smallest piece of the parts that still fails, with the settings, as a ZIP file.
    #[arg(long, value_name = "ZIP")]
    save_failure: Option<PathBuf>,
    /// Write the intermediate results into a folder, to debug.
    #[arg(long, value_name = "FOLDER")]
    dump: Option<PathBuf>,
    /// Only write the intermediate results of this layer, counted from one.
    #[arg(long, value_name = "N", requires = "dump")]
    layer: Option<usize>,
}

fn main() -> ExitCode {
    init_logging();
    let mut output = std::io::stdout().lock();
    let result = match Cli::parse().command {
        Some(Command::Inspect { files }) => commands::inspect(&files, &mut output),
        Some(Command::PhotoSheet { output: file }) => export::photo_sheet(&file, &mut output),
        Some(Command::Make { schema: true, .. }) => make::schema(&mut output),
        Some(Command::Make {
            recipe,
            parameters,
            save_job,
            export,
            ..
        }) => {
            let (job, model) = (save_job.as_deref(), export.as_deref());
            make::make(recipe, &parameters, job, model, &mut output)
        }
        Some(Command::Export(args)) => export::export(&args, &mut output),
        Some(Command::Section(args)) => commands::section(&args, &mut output),
        Some(Command::Slice(args)) => slice::slice(&args, &mut output),
        Some(Command::Settings { schema }) => slice::settings(schema, &mut output),
        None => {
            tracing::debug!("no command given, printing help");
            Cli::command().write_help(&mut output).map_err(Into::into)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Logs warnings and above, unless `RUST_LOG` says otherwise.
fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
