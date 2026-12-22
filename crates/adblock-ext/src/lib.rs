pub mod engine;

use std::cell::RefCell;
use std::env;
use std::rc::Rc;
use std::time::Instant;

use glib::translate::{Borrowed, from_glib_borrow};
use webkit_web_process_extension6::WebProcessExtension;

use crate::engine::{AdblockEngine, build_cosmetic_js, infer_resource_type, parse_user_data};

/// WebKitGTK web process extension entry point.
///
/// # Safety
/// Called by WebKitGTK with a valid `WebKitWebProcessExtension` pointer and an
/// optional `GVariant` pointer borrowed for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn webkit_web_process_extension_initialize_with_user_data(
    extension: *mut webkit_web_process_extension6::ffi::WebKitWebProcessExtension,
    user_data: *const glib::ffi::GVariant,
) {
    if extension.is_null() || user_data.is_null() {
        eprintln!("[adblock-ext] missing extension handle or user data");
        return;
    }
    let extension: Borrowed<WebProcessExtension> = unsafe { from_glib_borrow(extension) };
    let user_data: Borrowed<glib::Variant> = unsafe { from_glib_borrow(user_data.cast_mut()) };

    let Some(raw) = user_data.str() else {
        eprintln!("[adblock-ext] invalid user data variant (expected string)");
        return;
    };
    let Some(config) = parse_user_data(raw) else {
        eprintln!("[adblock-ext] failed to parse user data configuration");
        return;
    };

    let profile = env::var("BROWSER_PROFILE").is_ok_and(|v| v == "1");
    let started = Instant::now();
    let engine = AdblockEngine::load(config);
    if profile {
        eprintln!(
            "[adblock-ext] loaded {} rule file(s) in {}ms",
            engine.rule_file_count(),
            started.elapsed().as_millis()
        );
    }

    let engine = Rc::new(RefCell::new(engine));
    extension.connect_page_created(move |_, page| {
        {
            let engine = Rc::clone(&engine);
            page.connect_send_request(move |page, request, _| {
                let Some(request_url) = request.uri() else {
                    return false;
                };
                let source_url = page.uri().unwrap_or_default();
                let resource_type = infer_resource_type(&request_url);
                let Ok(mut guard) = engine.try_borrow_mut() else {
                    return false;
                };
                guard.should_block(&request_url, &source_url, resource_type)
            });
        }
        {
            let engine = Rc::clone(&engine);
            page.connect_document_loaded(move |page| {
                let Some(uri) = page.uri() else {
                    return;
                };
                let payload = {
                    let Ok(mut guard) = engine.try_borrow_mut() else {
                        return;
                    };
                    guard.cosmetic_payload(&uri)
                };
                let Some((hide_selectors, injected_script)) = payload else {
                    return;
                };
                let js = build_cosmetic_js(&hide_selectors, &injected_script);
                #[allow(deprecated)]
                if let Some(frame) = page.main_frame()
                    && let Some(ctx) = frame.js_context()
                {
                    let _ = ctx.evaluate(&js);
                }
            });
        }
    });
}
