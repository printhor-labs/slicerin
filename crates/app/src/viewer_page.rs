//! The page with only the scene, for the conversation with an AI client. The scripts of
//! `web/viewer.html` talk with the client and pass the data on.

/// It only exists in a browser.
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("This is a page for the conversation with an AI client. See extension/build.mjs.");
}

#[cfg(target_arch = "wasm32")]
fn main() {
    std::panic::set_hook(Box::new(|panic| {
        web_sys::console::error_1(&panic.to_string().into());
    }));
}

#[cfg(target_arch = "wasm32")]
mod page {
    use std::cell::RefCell;

    use eframe::egui;
    use eframe::wasm_bindgen::{self, JsValue, prelude::wasm_bindgen};
    use slicerin_app::Viewer;

    /// What the scripts said since the last picture.
    #[derive(Default)]
    struct News {
        language: Option<String>,
        scene: Option<Vec<u8>>,
        context: Option<egui::Context>,
    }

    thread_local! {
        static NEWS: RefCell<News> = RefCell::default();
    }

    struct Page(Viewer);

    impl eframe::App for Page {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let (language, scene) =
                NEWS.with_borrow_mut(|news| (news.language.take(), news.scene.take()));
            if let Some(tag) = language {
                self.0.speak(&tag);
            }
            if let Some(scene) = scene
                && !self.0.load(&scene)
            {
                web_sys::console::error_1(&"the data is not a scene of this version".into());
            }
            self.0.show(ui);
        }
    }

    /// Starts drawing on a canvas.
    #[wasm_bindgen]
    pub async fn start(canvas: web_sys::HtmlCanvasElement) -> Result<(), JsValue> {
        let make = |context: &eframe::CreationContext| {
            let graphics = context.wgpu_render_state.as_ref();
            let viewer = Viewer::new(&context.egui_ctx, graphics);
            NEWS.with_borrow_mut(|news| news.context = Some(context.egui_ctx.clone()));
            Ok(Box::new(Page(viewer)) as Box<dyn eframe::App>)
        };
        let options = eframe::WebOptions::default();
        let runner = eframe::WebRunner::new();
        runner.start(canvas, options, Box::new(make)).await?;
        // It draws as long as the page is there.
        std::mem::forget(runner);
        Ok(())
    }

    /// Shows a scene that the server has written.
    #[wasm_bindgen]
    pub fn show(scene: Vec<u8>) {
        tell(|news| news.scene = Some(scene));
    }

    /// Uses the language of a tag such as `es-ES`.
    #[wasm_bindgen]
    pub fn speak(tag: String) {
        tell(|news| news.language = Some(tag));
    }

    fn tell(change: impl FnOnce(&mut News)) {
        NEWS.with_borrow_mut(|news| {
            change(news);
            if let Some(context) = &news.context {
                context.request_repaint();
            }
        });
    }
}
