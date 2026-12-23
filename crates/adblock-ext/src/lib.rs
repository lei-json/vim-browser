pub mod engine;

use std::cell::RefCell;
use std::env;
use std::rc::Rc;
use std::time::Instant;

use glib::object::ObjectType as _;
use glib::translate::{Borrowed, IntoGlib, from_glib_borrow};
use webkit_web_process_extension6::{
    ScriptWorld, URIRequest, WebPage, WebProcessExtension, ffi,
};

use crate::engine::{
    AdblockEngine, build_cosmetic_js, infer_resource_type_with_headers, is_cross_origin,
    is_http_or_https, is_http_or_ws, parse_user_data,
};

/// Connects to `WebKitWebPage::send-request` without dereferencing the nullable
/// `redirected_response` argument. `webkit-web-process-extension6` 0.6.0 generates
/// a non-null `from_glib_borrow(redirected_response)` trampoline that aborts the
/// web process on every non-redirect request.
fn connect_send_request_nullable<F>(page: &WebPage, f: F)
where
    F: Fn(&WebPage, &URIRequest) -> bool + 'static,
{
    unsafe extern "C" fn trampoline<F: Fn(&WebPage, &URIRequest) -> bool + 'static>(
        this: *mut ffi::WebKitWebPage,
        request: *mut ffi::WebKitURIRequest,
        _redirected_response: *mut ffi::WebKitURIResponse,
        f: glib::ffi::gpointer,
    ) -> glib::ffi::gboolean {
        if this.is_null() || request.is_null() {
            return false.into_glib();
        }
        unsafe {
            let f: &F = &*(f as *const F);
            let page: Borrowed<WebPage> = from_glib_borrow(this);
            let req: Borrowed<URIRequest> = from_glib_borrow(request);
            f(&page, &req).into_glib()
        }
    }
    unsafe extern "C" fn destroy_closure<F>(
        data: glib::ffi::gpointer,
        _closure: *mut glib::gobject_ffi::GClosure,
    ) {
        if !data.is_null() {
            unsafe {
                drop(Box::from_raw(data as *mut F));
            }
        }
    }
    unsafe {
        let f: Box<F> = Box::new(f);
        glib::gobject_ffi::g_signal_connect_data(
            page.as_ptr() as *mut _,
            c"send-request".as_ptr(),
            Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(
                trampoline::<F> as *const (),
            )),
            Box::into_raw(f) as glib::ffi::gpointer,
            Some(destroy_closure::<F>),
            0,
        );
    }
}

/// WebKitGTK web process extension entry point.
///
/// # Safety
/// Called by WebKitGTK with a valid `WebKitWebProcessExtension` pointer and an
/// optional `GVariant` pointer borrowed for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn webkit_web_process_extension_initialize_with_user_data(
    extension: *mut ffi::WebKitWebProcessExtension,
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
        let mode = if engine.loaded_from_cache() {
            "cached"
        } else {
            "parsed"
        };
        eprintln!(
            "[adblock-ext] loaded {} rule file(s) ({mode}), {} resource(s) in {}ms",
            engine.rule_file_count(),
            engine.resource_count(),
            started.elapsed().as_millis()
        );
    }

    let strip_referer = engine.strip_cross_origin_referer();
    let engine = Rc::new(RefCell::new(engine));
    if let Some(world) = ScriptWorld::default() {
        let engine = Rc::clone(&engine);
        world.connect_window_object_cleared(move |world, page, frame| {
            let uri = frame
                .uri()
                .or_else(|| page.uri())
                .map(|u| u.to_string())
                .unwrap_or_default();
            if !is_http_or_https(&uri) {
                return;
            }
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
            if let Some(ctx) = frame.js_context_for_script_world(world) {
                let _ = ctx.evaluate(&js);
            }
        });
    }
    extension.connect_page_created(move |_, page| {
        {
            let engine = Rc::clone(&engine);
            connect_send_request_nullable(page, move |page, request| {
                let Some(request_url) = request.uri() else {
                    return false;
                };
                let source_url = page.uri().unwrap_or_default();
                let (sec_fetch_dest, accept) = if let Some(headers) = request.http_headers() {
                    if is_http_or_ws(&request_url) {
                        headers.replace("Sec-GPC", "1");
                        headers.replace("DNT", "1");
                        if strip_referer
                            && is_http_or_ws(&source_url)
                            && is_cross_origin(&source_url, &request_url)
                        {
                            headers.remove("Referer");
                        }
                    }
                    (
                        headers.one("Sec-Fetch-Dest").map(|v| v.to_string()),
                        headers.one("Accept").map(|v| v.to_string()),
                    )
                } else {
                    (None, None)
                };
                let is_document = sec_fetch_dest
                    .as_deref()
                    .is_some_and(|d| d.eq_ignore_ascii_case("document"))
                    || source_url.is_empty()
                    || request_url == source_url;
                let method = request
                    .http_method()
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| "get".to_string());
                let resource_type = infer_resource_type_with_headers(
                    &request_url,
                    sec_fetch_dest.as_deref(),
                    accept.as_deref(),
                );
                let Ok(mut guard) = engine.try_borrow_mut() else {
                    return false;
                };
                guard.should_block_request(
                    &request_url,
                    &source_url,
                    resource_type,
                    &method,
                    is_document,
                )
            });
        }
        let last_spa_url = Rc::new(RefCell::new(String::new()));
        {
            let engine = Rc::clone(&engine);
            let last_spa_url = Rc::clone(&last_spa_url);
            page.connect_document_loaded(move |page| {
                let Some(uri) = page.uri() else {
                    return;
                };
                let uri_str = uri.to_string();
                *last_spa_url.borrow_mut() = uri_str.clone();
                let payload = {
                    let Ok(mut guard) = engine.try_borrow_mut() else {
                        return;
                    };
                    guard.cosmetic_payload(&uri_str)
                };
                let Some((hide_selectors, _)) = payload else {
                    return;
                };
                let js = build_cosmetic_js(&hide_selectors, "");
                #[allow(deprecated)]
                if let Some(frame) = page.main_frame()
                    && let Some(ctx) = frame.js_context()
                {
                    let _ = ctx.evaluate(&js);
                }
            });
        }
        {
            let engine = Rc::clone(&engine);
            page.connect_uri_notify(move |page| {
                let Some(uri) = page.uri() else {
                    return;
                };
                let uri_str = uri.to_string();
                if !is_http_or_https(&uri_str) {
                    return;
                }
                {
                    let mut last = last_spa_url.borrow_mut();
                    if *last == uri_str {
                        return;
                    }
                    *last = uri_str.clone();
                }
                let payload = {
                    let Ok(mut guard) = engine.try_borrow_mut() else {
                        return;
                    };
                    guard.cosmetic_payload(&uri_str)
                };
                let js = match payload {
                    Some((hide_selectors, injected_script)) => {
                        build_cosmetic_js(&hide_selectors, &injected_script)
                    }
                    None => "(function(){var s=document.getElementById(\"__browser_adblock_css\");if(s){s.remove();}})();".to_string(),
                };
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
