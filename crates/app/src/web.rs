//! Browser host: a canvas, with logs on the developer console.

use std::sync::Arc;

use eframe::egui;
use eframe::wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use eframe::web_sys::{
    self, Blob, BlobPropertyBag, DomException, File, FilePropertyBag, HtmlAnchorElement,
    HtmlInputElement, ShareData, Url,
};
use js_sys::{Array, Promise, Uint8Array, Uint8ClampedArray};
use slicerin_app::{
    Answer, Call, Caller, Frame, Host, Job, JobRunner, Language, Message, OpenedFile, Outbox,
    Printer, RequestId, SlicerinApp, Tool, tr,
};
use tracing_subscriber::{EnvFilter, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use crate::page_tools::PageTools;
use crate::text_view;
use crate::worker::WorkerRunner;

/// Id of the canvas in `index.html`.
const CANVAS_ID: &str = "app";
/// Id of the element in `index.html` that shows fatal errors.
const ERROR_ID: &str = "error";
/// Id of the element in `index.html` for screen readers.
const STATUS_ID: &str = "status";
/// Id of the hidden element that chooses files. It only exists after the first use.
const FILES_ID: &str = "files";

/// Starts the app and returns immediately; the browser then drives it.
pub fn run() {
    init_logging();
    init_panic_hook();
    tracing::info!("starting web app");
    spawn_local(async {
        if let Err(error) = start().await {
            tracing::error!(?error, "the app could not start");
            let message = tr("Slicerin could not start. It needs WebGPU or WebGL 2. The reason:");
            let reason = error.as_string().unwrap_or_else(|| format!("{error:?}"));
            show(ERROR_ID, &format!("{message} {reason}"));
        }
    });
}

async fn start() -> Result<(), JsValue> {
    let canvas = element(CANVAS_ID)
        .ok_or("canvas element not found")?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;
    eframe::WebRunner::new()
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(|context| {
                let make_host = |outbox| Box::new(Browser::new(outbox)) as Box<dyn Host>;
                let app = SlicerinApp::with_context(context, make_host);
                text_view::start(&context.egui_ctx);
                if let Some(start) = element("start") {
                    start.remove();
                }
                Ok(Box::new(app))
            }),
        )
        .await
}

/// What the user can choose in the dialog of the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    /// Models, scans, photos and jobs.
    Files,
    /// A file with settings.
    Settings,
    /// A photo of the camera.
    Photo,
    /// Photos of the gallery.
    Photos,
}

/// Files through the browser and jobs in a worker.
struct Browser {
    outbox: Outbox,
    claude: Caller,
    runner: WorkerRunner,
    /// For photos. It only exists after the first one, because it needs memory of its own.
    looker: Option<WorkerRunner>,
    /// The way to an AI assistant, if this browser has one.
    tools: Option<PageTools>,
    printer: Option<Printer>,
}

impl Browser {
    fn new(outbox: Outbox) -> Self {
        let runner = WorkerRunner::new(outbox.clone());
        let claude = Caller::new(outbox.clone());
        let tools = PageTools::find(outbox.clone());
        listen_for_updates(outbox.clone());
        listen_for_installs(outbox.clone());
        Self {
            outbox,
            claude,
            runner,
            looker: None,
            tools,
            printer: None,
        }
    }

    /// Reports an error of the browser.
    fn check(&self, result: Result<(), JsValue>) {
        if let Err(error) = result {
            tracing::error!(?error, "the browser refused");
            let text = "The browser refused it. Its console has the details.".to_owned();
            self.outbox.send(Message::Failed(text));
        }
    }

    /// Opens the dialog of the browser through a hidden element of the page. On phones, it can be
    /// the camera instead.
    fn click_input(&self, wanted: Wanted) -> Result<(), JsValue> {
        let document = document().ok_or("there is no document")?;
        if let Some(old) = element(FILES_ID) {
            old.remove();
        }
        let input: HtmlInputElement = document.create_element("input")?.dyn_into()?;
        input.set_id(FILES_ID);
        input.set_type("file");
        match wanted {
            Wanted::Photo => {
                // With `image/*`, some phones would give formats that cannot be read.
                input.set_accept("image/jpeg");
                input.set_attribute("capture", "environment")?;
            }
            // Only photos, so that phones open the gallery. An iPhone converts HEIC to JPEG.
            Wanted::Photos => {
                input.set_accept("image/jpeg,image/png");
                input.set_multiple(true);
            }
            // Phones do not know most of these endings, and would not let anybody choose the files.
            Wanted::Files if self.has_camera() => input.set_multiple(true),
            Wanted::Settings => input.set_accept(".json,application/json"),
            Wanted::Files => {
                input.set_accept(
                    ".stl,.3mf,.svg,.dxf,.ply,.xyz,.xyzn,.pts,.asc,.txt,.csv,.json,image/jpeg,image/png",
                );
                input.set_multiple(true);
            }
        }
        input.set_hidden(true);
        input.set_attribute("aria-hidden", "true")?;
        let (outbox, source) = (self.outbox.clone(), input.clone());
        let changed = Closure::<dyn FnMut()>::new(move || {
            let files = source.files();
            let files = files.map(|list| (0..list.length()).filter_map(|i| list.get(i)).collect());
            let files: Vec<web_sys::File> = files.unwrap_or_default();
            let outbox = outbox.clone();
            spawn_local(async move {
                let mut opened = Vec::new();
                for file in files {
                    let name = file.name();
                    match JsFuture::from(file.array_buffer()).await {
                        Ok(buffer) => opened.push(OpenedFile {
                            name,
                            content: Arc::from(Uint8Array::new(&buffer).to_vec()),
                        }),
                        Err(_) => {
                            let text = format!("{name}: the browser cannot read it");
                            return outbox.send(Message::Failed(text));
                        }
                    }
                }
                outbox.send(Message::Opened(opened));
            });
        });
        input.set_onchange(Some(changed.as_ref().unchecked_ref()));
        // The browser frees it together with the element.
        drop(changed.into_js_value());
        let body = document.body().ok_or("the document has no body")?;
        body.append_child(&input)?;
        input.click();
        Ok(())
    }
}

/// Calls a function of `web/camera.js`. `None` if it has no result.
fn camera(function: &str, arguments: &[JsValue]) -> Option<JsValue> {
    call_script("slicerinCamera", function, arguments)
}

/// Calls a function of `web/serial.js`. `None` if it has no result.
fn serial(function: &str, arguments: &[JsValue]) -> Option<JsValue> {
    call_script("slicerinSerial", function, arguments)
}

/// Sends what the printer has to get, and closes the port at the end.
fn feed(printer: &Printer) {
    let (output, is_closed) = printer.with(|stream| (stream.take_output(), stream.is_closed()));
    if !output.is_empty() {
        serial("write", &[Uint8Array::from(&*output).into()]);
    }
    if is_closed {
        // After everything was written.
        serial("close", &[]);
    }
}

/// Calls a function of an object that a script of the page defines. `None` if it has no result.
fn call_script(object: &str, function: &str, arguments: &[JsValue]) -> Option<JsValue> {
    let window = JsValue::from(web_sys::window()?);
    let object = js_sys::Reflect::get(&window, &object.into()).ok()?;
    let function = js_sys::Reflect::get(&object, &function.into()).ok()?;
    let function: js_sys::Function = function.dyn_into().ok()?;
    let result = function.apply(&object, &arguments.iter().collect::<Array>());
    let result = result.inspect_err(|error| tracing::error!(?error, "a script failed"));
    result
        .ok()
        .filter(|result| !result.is_null() && !result.is_undefined())
}

/// Gives a file to the user as a download.
fn download(name: &str, content: &[u8]) -> Result<(), JsValue> {
    let options = BlobPropertyBag::new();
    options.set_type("application/octet-stream");
    let parts = Array::of1(&Uint8Array::from(content));
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)?;
    let url = Url::create_object_url_with_blob(&blob)?;
    let document = document().ok_or("there is no document")?;
    let link: HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
    link.set_href(&url);
    link.set_download(name);
    link.click();
    // The browser reads the content after this function, so it must stay for a while.
    let free = Closure::once_into_js(move || Url::revoke_object_url(&url));
    let window = web_sys::window().ok_or("there is no window")?;
    let minute = 60_000;
    window.set_timeout_with_callback_and_timeout_and_arguments_0(free.unchecked_ref(), minute)?;
    Ok(())
}

/// Opens the dialog of the system that saves photos into the gallery or sends them, such as with
/// AirDrop or by mail. `None` if this browser has none for files. The user must have pressed
/// something just before.
///
/// See <https://developer.mozilla.org/en-US/docs/Web/API/Navigator/share>.
fn share(photos: &[OpenedFile]) -> Option<Promise> {
    let navigator = web_sys::window()?.navigator();
    // Pages without HTTPS and some browsers do not have it.
    if !js_sys::Reflect::has(&navigator, &"canShare".into()).unwrap_or(false) {
        return None;
    }
    let files = Array::new();
    for photo in photos {
        let options = FilePropertyBag::new();
        let is_png = photo.content.starts_with(b"\x89PNG");
        options.set_type(if is_png { "image/png" } else { "image/jpeg" });
        let parts = Array::of1(&Uint8Array::from(&*photo.content));
        let file = File::new_with_u8_array_sequence_and_options(&parts, &photo.name, &options);
        files.push(&file.ok()?.into());
    }
    let data = ShareData::new();
    data.set_files(&files);
    navigator
        .can_share_with_data(&data)
        .then(|| navigator.share_with_data(&data))
}

/// Downloads files one after another, because browsers lose some that start together.
async fn download_all(files: &[OpenedFile]) -> Result<(), JsValue> {
    for file in files {
        download(&file.name, &file.content)?;
        let wait = Promise::new(&mut |done, _| {
            if let Some(window) = web_sys::window() {
                // Without the timer, the promise would never end.
                if window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&done, 300)
                    .is_err()
                {
                    let _ = done.call0(&JsValue::NULL);
                }
            }
        });
        JsFuture::from(wait).await?;
    }
    Ok(())
}

impl JobRunner for Browser {
    fn start(&mut self, job: Job) {
        self.runner.start(job);
    }

    fn cancel(&mut self) {
        self.runner.cancel();
    }
}

impl Host for Browser {
    fn choose_files(&mut self) {
        self.check(self.click_input(Wanted::Files));
    }

    fn choose_settings(&mut self) {
        self.check(self.click_input(Wanted::Settings));
    }

    /// Only devices with a touch screen open the camera. Others show the dialog for files.
    fn has_camera(&self) -> bool {
        web_sys::window().is_some_and(|window| window.navigator().max_touch_points() > 0)
    }

    fn take_photo(&mut self) {
        self.check(self.click_input(Wanted::Photo));
    }

    fn choose_photos(&mut self) {
        self.check(self.click_input(Wanted::Photos));
    }

    fn can_film(&self) -> bool {
        // Defined in `web/camera.js`, like those below.
        camera("can", &[]).is_some_and(|can| can.is_truthy())
    }

    fn film(&mut self, is_on: bool) {
        if !is_on {
            camera("stop", &[]);
            return;
        }
        let outbox = self.outbox.clone();
        let failed = Closure::<dyn FnMut(JsValue)>::new(move |reason: JsValue| {
            let reason = reason.as_string().unwrap_or_default();
            tracing::warn!(reason, "the camera does not work");
            let text = if reason == "NotAllowedError" {
                "The browser may not use the camera. Allow it in the settings of this page."
            } else {
                "The camera cannot be used."
            };
            outbox.send(Message::NoFilm(text.to_owned()));
        });
        camera("start", &[failed.into_js_value()]);
    }

    fn frame(&mut self, longest: u32) -> Option<Frame> {
        let picture = camera("frame", &[longest.into()])?;
        let field = |name: &str| js_sys::Reflect::get(&picture, &name.into()).ok();
        let bytes: Uint8ClampedArray = field("data")?.dyn_into().ok()?;
        Some(Frame {
            width: field("width")?.as_f64()? as usize,
            height: field("height")?.as_f64()? as usize,
            rgba: bytes.to_vec(),
        })
    }

    fn shoot(&mut self) {
        let outbox = self.outbox.clone();
        let taken = camera("shoot", &[]).and_then(|taken| taken.dyn_into::<Promise>().ok());
        spawn_local(async move {
            let content = match taken {
                Some(taken) => JsFuture::from(taken).await.ok(),
                None => None,
            };
            outbox.send(match content {
                Some(content) => Message::Shot(OpenedFile {
                    name: "photo.jpg".to_owned(),
                    content: Arc::from(Uint8Array::new(&content).to_vec()),
                }),
                None => Message::NoFilm("The camera cannot be used.".to_owned()),
            });
        });
    }

    fn look(&mut self, job: Job) {
        let outbox = &self.outbox;
        self.looker
            .get_or_insert_with(|| WorkerRunner::new(outbox.clone()))
            .start(job);
    }

    fn keep_awake(&mut self, is_busy: bool) {
        // Defined in `web/phone.js`.
        let window = web_sys::window().map(JsValue::from).unwrap_or_default();
        let keep = js_sys::Reflect::get(&window, &"slicerinKeepAwake".into());
        if let Some(keep) = keep
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        {
            self.check(keep.call1(&JsValue::NULL, &is_busy.into()).map(|_| ()));
        }
    }

    fn read_dropped(&mut self, files: Vec<egui::DroppedFileHandle>) {
        let outbox = self.outbox.clone();
        spawn_local(async move {
            let mut opened = Vec::new();
            for file in files {
                let name = file.path().to_string_lossy().into_owned();
                match file.bytes_async().await {
                    Ok(content) => opened.push(OpenedFile {
                        name,
                        content: Arc::from(content),
                    }),
                    Err(error) => return outbox.send(Message::Failed(format!("{name}: {error}"))),
                }
            }
            outbox.send(Message::Opened(opened));
        });
    }

    fn save_file(&mut self, name: &str, content: &[u8]) {
        self.check(download(name, content));
    }

    /// On a phone, the dialog of the system for sharing. Otherwise they are downloads.
    fn save_photos(&mut self, photos: &[OpenedFile]) {
        let shared = self.has_camera().then(|| share(photos)).flatten();
        let (outbox, photos) = (self.outbox.clone(), photos.to_vec());
        spawn_local(async move {
            if let Some(shared) = shared {
                let Err(error) = JsFuture::from(shared).await else {
                    return;
                };
                let name = error.dyn_ref::<DomException>().map(DomException::name);
                // The user closed the dialog, or it is still open.
                if matches!(name.as_deref(), Some("AbortError" | "InvalidStateError")) {
                    return;
                }
                // Chrome refuses more than a few files at once.
                tracing::warn!(
                    ?error,
                    "the photos cannot be shared, so they are downloaded"
                );
            }
            if let Err(error) = download_all(&photos).await {
                tracing::error!(?error, "the photos cannot be downloaded");
                let text = "The browser refused it. Its console has the details.".to_owned();
                outbox.send(Message::Failed(text));
            }
        });
    }

    fn can_print(&self) -> bool {
        serial("can", &[]).is_some_and(|can| can.is_truthy())
    }

    fn connect_printer(&mut self, printer: Printer, baud_rate: u32) {
        self.printer = Some(printer.clone());
        let (outbox, listener) = (self.outbox.clone(), printer.clone());
        // Nothing means that the printer had the time to start, and `true` that time passes.
        let heard = Closure::<dyn FnMut(JsValue)>::new(move |bytes: JsValue| {
            listener.with(|stream| match bytes.dyn_ref::<Uint8Array>() {
                Some(bytes) => stream.receive(&bytes.to_vec()),
                None if bytes.is_truthy() => stream.tick(),
                None => stream.greet(),
            });
            feed(&listener);
            outbox.wake();
        });
        let outbox = self.outbox.clone();
        let is_grbl = printer.is_grbl();
        let ended = Closure::<dyn FnMut(JsValue)>::new(move |reason: JsValue| {
            let reason = reason.as_string().unwrap_or_default();
            tracing::warn!(reason, "the connection to the printer ended");
            let text = match reason.as_str() {
                "NotFoundError" => "No printer was chosen.",
                "lost" if is_grbl => {
                    "The connection to the machine was lost. It may still move, and its tool may still be on: check it now."
                }
                "lost" => {
                    "The connection to the printer was lost. Its heaters may still be on: check it now."
                }
                _ => {
                    "The port of the printer cannot be opened. Another program or page may be using it."
                }
            };
            printer.with(|stream| stream.lose(text));
            outbox.wake();
        });
        let (heard, ended) = (heard.into_js_value(), ended.into_js_value());
        serial("open", &[baud_rate.into(), heard, ended]);
    }

    fn wake_printer(&mut self) {
        if let Some(printer) = &self.printer {
            feed(printer);
        }
    }

    fn announce(&mut self, status: &str) {
        show(STATUS_ID, status);
    }

    fn language(&self) -> Option<String> {
        web_sys::window()?.navigator().language()
    }

    fn use_language(&mut self, language: Language) {
        if let Some(page) = document().and_then(|document| document.document_element()) {
            // Failing only affects how a screen reader pronounces the texts.
            let _ = page.set_attribute("lang", language.code());
        }
        text_view::translate();
    }

    fn can_install(&self) -> bool {
        installer().is_some()
    }

    fn install(&mut self) {
        if let Some(install) = installer() {
            self.check(install.call0(&JsValue::NULL).map(|_| ()));
        }
    }

    fn has_accessible_version(&self) -> bool {
        true
    }

    fn leave_canvas(&mut self) {
        text_view::leave_canvas();
    }

    fn guard(&mut self, has_work: bool) {
        // Read by `web/update.js`.
        let window = web_sys::window().map(JsValue::from).unwrap_or_default();
        let set = js_sys::Reflect::set(&window, &"slicerinHasWork".into(), &has_work.into());
        self.check(set.map(|_| ()));
    }

    fn reload(&mut self) {
        let reloaded = web_sys::window().map(|window| window.location().reload());
        if let Some(Err(error)) = reloaded {
            tracing::error!(?error, "the page cannot be loaded again");
        }
    }

    fn has_assistant(&self) -> bool {
        self.tools.is_some()
    }

    fn offer(&mut self, tools: &[Tool]) {
        if let Some(page) = &mut self.tools {
            let offered = page.offer(tools);
            self.check(offered);
        }
    }

    fn answer(&mut self, id: RequestId, answer: Answer) {
        if let Some(page) = &self.tools {
            let answered = page.answer(id, answer);
            self.check(answered);
        }
    }

    fn call_claude(&mut self, call: Call) {
        self.claude.call(call);
    }

    fn stop_claude(&mut self) {
        self.claude.stop();
    }
}

/// Tells the app when `web/update.js` finds a newer version. It may have done so already.
fn listen_for_updates(outbox: Outbox) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let is_outdated = js_sys::Reflect::get(&window, &"slicerinIsOutdated".into());
    if is_outdated.is_ok_and(|value| value.is_truthy()) {
        outbox.send(Message::Updated);
        return;
    }
    let tell = Closure::<dyn FnMut()>::new(move || outbox.send(Message::Updated));
    let listener = tell.as_ref().unchecked_ref();
    if let Err(error) = window.add_event_listener_with_callback("slicerin-update", listener) {
        tracing::warn!(?error, "updates will not be noticed");
    }
    // It is needed as long as the page exists.
    tell.forget();
}

/// The function of `web/install.js`, while the browser offers to install the page.
fn installer() -> Option<js_sys::Function> {
    let install = js_sys::Reflect::get(&web_sys::window()?.into(), &"slicerinInstall".into());
    install.ok()?.dyn_into().ok()
}

/// Draws the button to install the app when that becomes possible.
fn listen_for_installs(outbox: Outbox) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let wake = Closure::<dyn FnMut()>::new(move || outbox.wake());
    let listener = wake.as_ref().unchecked_ref();
    if let Err(error) = window.add_event_listener_with_callback("slicerin-install", listener) {
        tracing::warn!(?error, "the page cannot be installed from the app");
    }
    // It is needed as long as the page exists.
    wake.forget();
}

/// Sends logs to the console of the browser.
pub fn init_logging() {
    let console = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        // The browser has no system clock that the default timer can read.
        .without_time()
        .with_writer(tracing_web::MakeWebConsoleWriter::new());
    tracing_subscriber::registry()
        .with(EnvFilter::new("warn,slicerin_app=info"))
        .with(console)
        .init();
}

/// Tells the user about a panic, which would otherwise just freeze the page. The message is on the
/// page too, because a phone has no console.
///
/// `eframe::WebRunner` adds its own hook, which logs the message and the call
/// stack to the console and then calls this one.
fn init_panic_hook() {
    std::panic::set_hook(Box::new(|panic| {
        let message = tr("Slicerin has crashed. The reason:");
        show(ERROR_ID, &format!("{message} {panic}"));
    }));
}

/// Writes into an element of the page.
fn show(id: &str, message: &str) {
    if let Some(element) = element(id) {
        element.set_text_content(Some(message));
    }
}

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

fn element(id: &str) -> Option<web_sys::Element> {
    document()?.get_element_by_id(id)
}
