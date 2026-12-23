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
    is_http_or_https, is_http_or_ws, is_hyperlink_audit_request, parse_user_data,
};

const CROSS_ORIGIN_PERM_GUARD_JS: &str = r#"(function(){
  function denyPromise(){return Promise.reject(new DOMException("Blocked in cross-origin frame","NotAllowedError"));}
  try{
    if(navigator.geolocation){
      Object.defineProperty(navigator.geolocation,"getCurrentPosition",{value:function(_,err){if(typeof err==="function"){err({code:1,message:"Blocked"});}},configurable:false,writable:false});
      Object.defineProperty(navigator.geolocation,"watchPosition",{value:function(_,err){if(typeof err==="function"){err({code:1,message:"Blocked"});}return 0;},configurable:false,writable:false});
    }
  }catch(_){}
  try{
    if(navigator.mediaDevices){
      Object.defineProperty(navigator.mediaDevices,"getUserMedia",{value:denyPromise,configurable:false,writable:false});
      Object.defineProperty(navigator.mediaDevices,"getDisplayMedia",{value:denyPromise,configurable:false,writable:false});
      Object.defineProperty(navigator.mediaDevices,"enumerateDevices",{value:function(){return Promise.resolve([]);},configurable:false,writable:false});
    }
  }catch(_){}
  try{
    if(typeof Notification!=="undefined"){
      Object.defineProperty(Notification,"requestPermission",{value:function(){return Promise.resolve("denied");},configurable:false,writable:false});
      Object.defineProperty(Notification,"permission",{get:function(){return "denied";},configurable:false});
    }
  }catch(_){}
  try{
    if(navigator.clipboard){
      Object.defineProperty(navigator.clipboard,"read",{value:denyPromise,configurable:false,writable:false});
      Object.defineProperty(navigator.clipboard,"readText",{value:denyPromise,configurable:false,writable:false});
    }
  }catch(_){}
  try{
    if(typeof Element!=="undefined"&&Element.prototype){
      Object.defineProperty(Element.prototype,"requestPointerLock",{value:function(){},configurable:false,writable:false});
    }
  }catch(_){}
})();"#;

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
        if this.is_null() || request.is_null() || f.is_null() {
            return false.into_glib();
        }
        let blocked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            let f: &F = &*(f as *const F);
            let page: Borrowed<WebPage> = from_glib_borrow(this);
            let req: Borrowed<URIRequest> = from_glib_borrow(request);
            f(&page, &req)
        }))
        .unwrap_or(false);
        blocked.into_glib()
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
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if extension.is_null() || user_data.is_null() {
            eprintln!("[adblock-ext] missing extension handle or user data");
            return;
        }
        let extension: Borrowed<WebProcessExtension> = unsafe { from_glib_borrow(extension) };
        let user_data: Borrowed<glib::Variant> =
            unsafe { from_glib_borrow(user_data.cast_mut()) };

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

        let engine = Rc::new(RefCell::new(engine));
        if let Some(world) = ScriptWorld::default() {
            let engine = Rc::clone(&engine);
            world.connect_window_object_cleared(move |world, page, frame| {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let page_uri = page.uri().map(|u| u.to_string()).unwrap_or_default();
                    let frame_uri = frame.uri().map(|u| u.to_string()).unwrap_or_default();
                    let uri = if !frame_uri.is_empty() {
                        frame_uri.clone()
                    } else {
                        page_uri.clone()
                    };
                    if !is_http_or_https(&uri) {
                        return;
                    }
                    if !frame.is_main_frame()
                        && is_http_or_https(&page_uri)
                        && is_http_or_https(&frame_uri)
                        && is_cross_origin(&page_uri, &frame_uri)
                        && let Some(ctx) = frame.js_context_for_script_world(world)
                    {
                        let _ = ctx.evaluate(CROSS_ORIGIN_PERM_GUARD_JS);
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
                }));
            });
        }
        extension.connect_page_created(move |_, page| {
            {
                let engine = Rc::clone(&engine);
                connect_send_request_nullable(page, move |page, request| {
                    let Some(request_url) = request.uri() else {
                        return false;
                    };
                    let page_uri = page.uri().unwrap_or_default();
                    let (sec_fetch_dest, sec_fetch_site, accept, referer, is_ping) =
                        if let Some(headers) = request.http_headers() {
                            let ping = is_hyperlink_audit_request(
                                headers.one("Ping-To").as_deref(),
                                headers.one("Ping-From").as_deref(),
                                headers.one("Content-Type").as_deref(),
                            );
                            (
                                headers.one("Sec-Fetch-Dest").map(|v| v.to_string()),
                                headers.one("Sec-Fetch-Site").map(|v| v.to_string()),
                                headers.one("Accept").map(|v| v.to_string()),
                                headers.one("Referer").map(|v| v.to_string()),
                                ping,
                            )
                        } else {
                            (None, None, None, None, false)
                        };
                    if is_ping {
                        return true;
                    }
                    let accept_is_html = accept
                        .as_deref()
                        .is_some_and(|a| a.trim_start().to_ascii_lowercase().starts_with("text/html"));
                    let is_document = sec_fetch_dest
                        .as_deref()
                        .is_some_and(|d| d.eq_ignore_ascii_case("document"))
                        || (sec_fetch_dest.is_none()
                            && (sec_fetch_site
                                .as_deref()
                                .is_some_and(|s| s.eq_ignore_ascii_case("none"))
                                || page_uri.is_empty()
                                || request_url == page_uri
                                || (referer.is_none() && accept_is_html)));
                    let (effective_source, allow_shield_bypass) = if is_document {
                        (request_url.to_string(), false)
                    } else if let Some(ref_url) =
                        referer.as_deref().filter(|r| is_http_or_ws(r))
                    {
                        (ref_url.to_string(), true)
                    } else if sec_fetch_site
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("same-origin"))
                    {
                        if !page_uri.is_empty() && !is_cross_origin(&page_uri, &request_url) {
                            (page_uri.to_string(), true)
                        } else {
                            (request_url.to_string(), true)
                        }
                    } else {
                        // Cross-origin frame without Referer: keep page_uri for
                        // third-party checks, but prevent parent :shield off bleed.
                        (page_uri.to_string(), false)
                    };

                    let strip_referer = {
                        let Ok(mut guard) = engine.try_borrow_mut() else {
                            return false;
                        };
                        guard.refresh_runtime_config();
                        guard.strip_cross_origin_referer()
                    };
                    if let Some(headers) = request.http_headers()
                        && is_http_or_ws(&request_url)
                    {
                        headers.replace("Sec-GPC", "1");
                        headers.replace("DNT", "1");
                        if strip_referer
                            && is_http_or_ws(&effective_source)
                            && is_cross_origin(&effective_source, &request_url)
                        {
                            headers.remove("Referer");
                        }
                    }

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
                    guard.should_block_request_scoped(
                        &request_url,
                        &effective_source,
                        resource_type,
                        &method,
                        is_document,
                        allow_shield_bypass,
                    )
                });
            }
            let last_spa_url = Rc::new(RefCell::new(String::new()));
            {
                let engine = Rc::clone(&engine);
                let last_spa_url = Rc::clone(&last_spa_url);
                page.connect_document_loaded(move |page| {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
                    }));
                });
            }
            {
                let engine = Rc::clone(&engine);
                page.connect_uri_notify(move |page| {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
                    }));
                });
            }
        });
    }));
}
