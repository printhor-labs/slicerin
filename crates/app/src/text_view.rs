//! The accessible version of the page: real HTML instead of a canvas.
//!
//! `web/text-view.js` makes the elements. This module sends it what to show, and collects what the
//! reader does.

use std::cell::{Cell, RefCell};

use eframe::egui;
use eframe::wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use eframe::web_sys;
use js_sys::{Function, Reflect};
use slicerin_app::accessible::{Act, Element, Entry, Mirror, PageTexts};

/// The object of `web/text-view.js`.
const VIEW: &str = "slicerinTextView";

thread_local! {
    static ACTS: RefCell<Vec<Act>> = const { RefCell::new(Vec::new()) };
    /// What the page shows, to change it only when that changes.
    static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
    static IS_ON: Cell<bool> = const { Cell::new(false) };
}

/// Connects the page with the app.
pub fn start(context: &egui::Context) {
    context.add_plugin(Mirror {
        take: || ACTS.take(),
        draw,
    });
    let repaint = context.clone();
    let act = Closure::<dyn FnMut(String, JsValue)>::new(move |key: String, value: JsValue| {
        let value = match (value.as_f64(), value.as_string()) {
            (Some(number), _) => Some(Entry::Number(number)),
            (_, Some(text)) => Some(Entry::Text(text)),
            _ => None,
        };
        if let Ok(key) = key.parse() {
            ACTS.with_borrow_mut(|acts| acts.push(Act { key, value }));
        }
        repaint.request_repaint();
    });
    let changed = context.clone();
    let change = Closure::<dyn FnMut(bool)>::new(move |is_on| switch(&changed, is_on));
    call("start", &[act.as_ref(), change.as_ref()]);
    // They are needed as long as the page exists.
    act.forget();
    change.forget();
}

fn switch(context: &egui::Context, is_on: bool) {
    IS_ON.set(is_on);
    SHOWN.take();
    if is_on {
        context.enable_accesskit();
    } else {
        context.disable_accesskit();
    }
    context.request_repaint();
}

/// Uses the current language around the elements.
pub fn translate() {
    if let Ok(texts) = serde_json::to_string(&PageTexts::new()) {
        call("translate", &[&texts.into()]);
    }
}

/// Moves the focus from the canvas to the link that leads to this version.
pub fn leave_canvas() {
    call("leaveCanvas", &[]);
}

fn draw(elements: &[Element]) {
    if !IS_ON.get() {
        return;
    }
    let Ok(text) = serde_json::to_string(elements) else {
        return;
    };
    if SHOWN.with_borrow(|shown| *shown == text) {
        return;
    }
    call("draw", &[&text.as_str().into()]);
    SHOWN.replace(text);
}

fn call(name: &str, arguments: &[&JsValue]) {
    let run = || -> Result<(), JsValue> {
        let window = web_sys::window().ok_or("there is no window")?;
        let view = Reflect::get(&window, &VIEW.into())?;
        let function: Function = Reflect::get(&view, &name.into())?.dyn_into()?;
        let arguments: js_sys::Array = arguments.iter().copied().collect();
        function.apply(&view, &arguments)?;
        Ok(())
    };
    if let Err(error) = run() {
        tracing::error!(?error, name, "the accessible version failed");
    }
}
