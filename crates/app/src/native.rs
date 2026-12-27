//! Native host: a desktop window, with logs on standard error.

use std::io::{ErrorKind, Write as _};
use std::path::Path;
use std::sync::Arc;

use eframe::egui;
use slicerin_app::{
    Call, Caller, Host, ICON, Job, JobRunner, Message, OpenedFile, Outbox, SlicerinApp,
    ThreadRunner, tr,
};
use tracing_subscriber::EnvFilter;

/// Opens the window and blocks until it is closed.
pub fn run() -> eframe::Result {
    init_logging();
    tracing::info!("starting native app");
    let mut viewport = egui::ViewportBuilder::default().with_inner_size([1280.0, 820.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Slicerin",
        options,
        Box::new(|context| {
            let make_host = |outbox| Box::new(Desktop::new(outbox)) as Box<dyn Host>;
            Ok(Box::new(SlicerinApp::with_context(context, make_host)))
        }),
    )
}

/// Files of the computer and jobs in threads.
struct Desktop {
    outbox: Outbox,
    claude: Caller,
    runner: ThreadRunner,
    /// For photos.
    looker: ThreadRunner,
}

impl Desktop {
    fn new(outbox: Outbox) -> Self {
        let runner = ThreadRunner::new(outbox.clone());
        let looker = ThreadRunner::new(outbox.clone());
        let claude = Caller::new(outbox.clone());
        Self {
            outbox,
            claude,
            runner,
            looker,
        }
    }

    fn read<'a>(&self, paths: impl Iterator<Item = &'a Path>) {
        let read = |path: &Path| match std::fs::read(path) {
            Ok(content) => Ok(OpenedFile {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                content: Arc::from(content),
            }),
            Err(error) => Err(format!("{}: {error}", path.display())),
        };
        self.outbox.send(match paths.map(read).collect() {
            Ok(files) => Message::Opened(files),
            Err(error) => Message::Failed(error),
        });
    }
}

impl JobRunner for Desktop {
    fn start(&mut self, job: Job) {
        self.runner.start(job);
    }

    fn cancel(&mut self) {
        self.runner.cancel();
    }
}

impl Host for Desktop {
    fn language(&self) -> Option<String> {
        sys_locale::get_locale()
    }

    fn choose_files(&mut self) {
        let dialog = rfd::FileDialog::new().add_filter(
            tr("Models, scans, photos, settings and jobs"),
            &[
                "stl", "STL", "3mf", "3MF", "svg", "SVG", "dxf", "DXF", "ply", "PLY", "xyz",
                "xyzn", "pts", "asc", "txt", "csv", "json", "jpg", "JPG", "jpeg", "JPEG", "png",
                "PNG",
            ],
        );
        if let Some(paths) = dialog.pick_files() {
            self.read(paths.iter().map(|path| path.as_path()));
        }
    }

    fn choose_settings(&mut self) {
        let dialog = rfd::FileDialog::new().add_filter(tr("Settings (JSON)"), &["json", "JSON"]);
        if let Some(path) = dialog.pick_file() {
            self.read(std::iter::once(path.as_path()));
        }
    }

    fn look(&mut self, job: Job) {
        self.looker.start(job);
    }

    fn read_dropped(&mut self, files: Vec<egui::DroppedFileHandle>) {
        self.read(files.iter().map(|file| file.path()));
    }

    fn save_file(&mut self, name: &str, content: &[u8]) {
        let chosen = rfd::FileDialog::new().set_file_name(name).save_file();
        if let Some(path) = chosen
            && let Err(error) = std::fs::write(&path, content)
        {
            let text = format!("{}: {error}", path.display());
            self.outbox.send(Message::Failed(text));
        }
    }

    /// Puts them into a folder, without replacing anything there.
    fn save_photos(&mut self, photos: &[OpenedFile]) {
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        for photo in photos {
            if let Err(error) = write_new(&folder, photo) {
                let text = format!("{}: {error}", folder.join(&photo.name).display());
                return self.outbox.send(Message::Failed(text));
            }
        }
    }

    fn has_sign_in(&self) -> bool {
        true
    }

    fn call_claude(&mut self, call: Call) {
        self.claude.call(call);
    }

    fn stop_claude(&mut self) {
        self.claude.stop();
    }
}

/// Writes a file into a folder, with a number in its name if there is another one.
fn write_new(folder: &Path, file: &OpenedFile) -> std::io::Result<()> {
    let (base, end) = file.name.rsplit_once('.').unwrap_or((&file.name, "jpg"));
    let mut path = folder.join(&file.name);
    let mut number = 2;
    loop {
        match std::fs::File::create_new(&path) {
            Ok(mut created) => return created.write_all(&file.content),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                path = folder.join(format!("{base}-{number}.{end}"));
                number += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Logs Slicerin's own messages from `info` and other crates' from `warn`,
/// unless `RUST_LOG` says otherwise.
fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,slicerin_app=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}
