use leptos::mount::mount_to;
use leptos::prelude::*;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::HtmlElement;

/// Mounts the menu into a detached element when the module loads, so nothing shows on the page.
#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let host = document
        .create_element("div")?
        .unchecked_into::<HtmlElement>();
    std::mem::forget(mount_to(host, || view! { <div class="card-menu"></div> }));
    Ok(())
}
