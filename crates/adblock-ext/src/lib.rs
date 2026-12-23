pub mod engine;

use std::cell::RefCell;
use std::env;
use std::rc::Rc;
use std::time::Instant;

use glib::object::ObjectType as _;
use glib::translate::{Borrowed, IntoGlib, from_glib_borrow};
use webkit_web_process_extension6::{URIRequest, WebPage, WebProcessExtension, ffi};

use crate::engine::{AdblockEngine, build_cosmetic_js, infer_resource_type, parse_user_data};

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
            "[adblock-ext] loaded {} rule file(s) ({mode}) in {}ms",
            engine.rule_file_count(),
            started.elapsed().as_millis()
        );
    }

    let engine = Rc::new(RefCell::new(engine));
    extension.connect_page_created(move |_, page| {
        {
            let engine = Rc::clone(&engine);
            connect_send_request_nullable(page, move |page, request| {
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
