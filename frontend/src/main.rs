fn main() {
    console_error_panic_hook::set_once();
    let document = web_sys::window().and_then(|window| window.document());
    if let Some(document) = document.as_ref() {
        if let Some(body) = document.body() {
            body.set_inner_html(
                "<div id=\"miqat-loading\" style=\"padding:24px;font-family:Segoe UI,sans-serif;color:#eaf4f0;background:#08140f;height:100vh\">Loading Miqat...</div>",
            );
        }
    }

    leptos::mount::mount_to_body(|| {
        use leptos::prelude::*;
        view! { <miqat_frontend::App /> }
    });

    if let Some(document) = document.as_ref() {
        if let Some(loading) = document.get_element_by_id("miqat-loading") {
            loading.remove();
        }
    }
}
