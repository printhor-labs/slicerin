//! Starts the Slicerin app in the host it was compiled for.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod page_tools;
#[cfg(target_arch = "wasm32")]
mod text_view;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
mod worker;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    native::run()
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use eframe::wasm_bindgen::JsCast as _;
    // The same program runs in the page and in its worker.
    match js_sys::global().dyn_into() {
        Ok(scope) => worker::serve(scope),
        Err(_) => web::run(),
    }
}
