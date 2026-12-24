pub mod engine;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::env;
use std::rc::Rc;
use std::time::{Duration, Instant};

use glib::object::ObjectType as _;
use glib::translate::{Borrowed, IntoGlib, from_glib_borrow};
use webkit_web_process_extension6::{
    ScriptWorld, URIRequest, WebPage, WebProcessExtension, ffi,
};

use crate::engine::{
    AdblockEngine, build_cosmetic_js, build_generic_cosmetic_js, infer_resource_type_with_headers,
    is_cross_origin, is_http_or_https, is_http_or_ws, is_hyperlink_audit_request, parse_user_data,
    resolve_request_context,
};

const COLLECT_CLASSES_IDS_JS: &str = r#"(function(){
  var getAttr=Element.prototype.getAttribute;
  var clDesc=Object.getOwnPropertyDescriptor(Element.prototype,"classList");
  var getCl=clDesc&&clDesc.get;
  var cls=Object.create(null),ids=Object.create(null),cn=0,in_=0,MAX=5000;
  var els=document.querySelectorAll("[class],[id]");
  for(var i=0;i<els.length&&(cn<MAX||in_<MAX);i++){
    var el=els[i];
    if(in_<MAX){
      var id=getAttr.call(el,"id");
      if(id&&!ids[id]){ids[id]=1;in_++;}
    }
    if(cn<MAX){
      var cl=getCl?getCl.call(el):null;
      if(cl&&typeof cl.length==="number"){
        for(var j=0;j<cl.length&&cn<MAX;j++){
          var c=cl[j];
          if(c&&!cls[c]){cls[c]=1;cn++;}
        }
      }else{
        var raw=getAttr.call(el,"class");
        if(raw){
          var parts=raw.trim().split(/\s+/);
          for(var k=0;k<parts.length&&cn<MAX;k++){
            var p=parts[k];
            if(p&&!cls[p]){cls[p]=1;cn++;}
          }
        }
      }
    }
  }
  return JSON.stringify({c:Object.keys(cls),i:Object.keys(ids)});
})();"#;

const CLEAR_COSMETIC_CSS_JS: &str = r#"(function(){var a=document.getElementById("__browser_adblock_css");if(a){a.remove();}var g=document.getElementById("__browser_adblock_generic_css");if(g){g.remove();}})();"#;
const CLEAR_GENERIC_CSS_JS: &str = r#"(function(){var g=document.getElementById("__browser_adblock_generic_css");if(g){g.remove();}})();"#;

const CROSS_ORIGIN_PERM_GUARD_JS: &str = r#"(function(){
  function denyPromise(){return Promise.reject(new DOMException("Blocked in cross-origin frame","NotAllowedError"));}
  function lock(target,prop,desc){try{if(target){Object.defineProperty(target,prop,desc);}}catch(_){}}
  var nav=typeof navigator!=="undefined"?navigator:null;
  var geoErr=function(_,err){if(typeof err==="function"){err({code:1,message:"Blocked"});}};
  var geoWatch=function(_,err){if(typeof err==="function"){err({code:1,message:"Blocked"});}return 0;};
  var geoTarget=typeof Geolocation!=="undefined"&&Geolocation.prototype?Geolocation.prototype:(nav&&nav.geolocation);
  lock(geoTarget,"getCurrentPosition",{value:geoErr,configurable:false,writable:false});
  lock(geoTarget,"watchPosition",{value:geoWatch,configurable:false,writable:false});
  var mediaTarget=typeof MediaDevices!=="undefined"&&MediaDevices.prototype?MediaDevices.prototype:(nav&&nav.mediaDevices);
  lock(mediaTarget,"getUserMedia",{value:denyPromise,configurable:false,writable:false});
  lock(mediaTarget,"getDisplayMedia",{value:denyPromise,configurable:false,writable:false});
  lock(mediaTarget,"enumerateDevices",{value:function(){return Promise.resolve([]);},configurable:false,writable:false});
  var navProto=typeof Navigator!=="undefined"&&Navigator.prototype?Navigator.prototype:nav;
  lock(navProto,"getGamepads",{value:function(){return [];},configurable:false,writable:false});
  lock(navProto,"requestMIDIAccess",{value:denyPromise,configurable:false,writable:false});
  if(typeof Notification!=="undefined"){
    var denyNotify=function(){return Promise.resolve("denied");};
    var blockedNotify=function(){throw new DOMException("Blocked in cross-origin frame","NotAllowedError");};
    lock(blockedNotify,"requestPermission",{value:denyNotify,configurable:false,writable:false});
    lock(blockedNotify,"permission",{get:function(){return "denied";},configurable:false});
    lock(Notification,"requestPermission",{value:denyNotify,configurable:false,writable:false});
    lock(Notification,"permission",{get:function(){return "denied";},configurable:false});
    if(typeof globalThis!=="undefined"){
      lock(globalThis,"Notification",{value:blockedNotify,configurable:false,writable:false});
    }
  }
  var clipTarget=typeof Clipboard!=="undefined"&&Clipboard.prototype?Clipboard.prototype:(nav&&nav.clipboard);
  lock(clipTarget,"read",{value:denyPromise,configurable:false,writable:false});
  lock(clipTarget,"readText",{value:denyPromise,configurable:false,writable:false});
  lock(clipTarget,"write",{value:denyPromise,configurable:false,writable:false});
  lock(clipTarget,"writeText",{value:denyPromise,configurable:false,writable:false});
  if(typeof Element!=="undefined"){
    lock(Element.prototype,"requestPointerLock",{value:function(){},configurable:false,writable:false});
  }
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
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                drop(Box::from_raw(data as *mut F));
            }));
        }
    }
    unsafe {
        let raw_ptr = Box::into_raw(Box::new(f)) as glib::ffi::gpointer;
        let handler_id = glib::gobject_ffi::g_signal_connect_data(
            page.as_ptr() as *mut _,
            c"send-request".as_ptr(),
            Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(
                trampoline::<F> as *const (),
            )),
            raw_ptr,
            Some(destroy_closure::<F>),
            0,
        );
        if handler_id == 0 {
            drop(Box::from_raw(raw_ptr as *mut F));
        }
    }
}

const REWRITE_LOOP_WINDOW: Duration = Duration::from_secs(5);
const REWRITE_LOOP_CAP: usize = 8;

fn should_skip_rewrite_loop(ring: &mut VecDeque<(String, Instant)>, url: &str, now: Instant) -> bool {
    while ring
        .front()
        .is_some_and(|(_, ts)| now.duration_since(*ts) > REWRITE_LOOP_WINDOW)
    {
        ring.pop_front();
    }
    if ring.iter().any(|(seen, _)| seen == url) {
        return true;
    }
    if ring.len() >= REWRITE_LOOP_CAP {
        ring.pop_front();
    }
    ring.push_back((url.to_string(), now));
    false
}

fn eval_in_main_frame(page: &WebPage, js: &str) {
    #[allow(deprecated)]
    if let Some(frame) = page.main_frame()
        && let Some(ctx) = frame.js_context()
    {
        let _ = ctx.evaluate(js);
    }
}

fn eval_in_cosmetic_world(page: &WebPage, cosmetic_world: &ScriptWorld, js: &str) {
    #[allow(deprecated)]
    if let Some(frame) = page.main_frame()
        && let Some(ctx) = frame.js_context_for_script_world(cosmetic_world)
    {
        let _ = ctx.evaluate(js);
    }
}

fn apply_generic_cosmetics(
    page: &WebPage,
    cosmetic_world: &ScriptWorld,
    engine: &Rc<RefCell<AdblockEngine>>,
    exceptions: &std::collections::HashSet<String>,
) {
    #[allow(deprecated)]
    let Some(frame) = page.main_frame() else {
        return;
    };
    let Some(ctx) = frame.js_context_for_script_world(cosmetic_world) else {
        return;
    };
    let has_rules = engine
        .try_borrow()
        .is_ok_and(|guard| guard.rule_file_count() > 0);
    if !has_rules {
        let _ = ctx.evaluate(CLEAR_GENERIC_CSS_JS);
        return;
    }
    let Some(val) = ctx.evaluate(COLLECT_CLASSES_IDS_JS) else {
        return;
    };
    if !val.is_string() {
        return;
    }
    let raw = val.to_str();
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    let classes: Vec<String> = parsed
        .get("c")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let ids: Vec<String> = parsed
        .get("i")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    if classes.is_empty() && ids.is_empty() {
        let _ = ctx.evaluate(CLEAR_GENERIC_CSS_JS);
        return;
    }
    let selectors = {
        let Ok(guard) = engine.try_borrow() else {
            return;
        };
        guard.generic_hide_selectors(&classes, &ids, exceptions)
    };
    if selectors.is_empty() {
        let _ = ctx.evaluate(CLEAR_GENERIC_CSS_JS);
        return;
    }
    let js = build_generic_cosmetic_js(&selectors);
    if !js.is_empty() {
        let _ = ctx.evaluate(&js);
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
        let cosmetic_world = ScriptWorld::with_name("vim_browser_cosmetic");
        if let Some(world) = ScriptWorld::default() {
            let engine = Rc::clone(&engine);
            world.connect_window_object_cleared(move |world, page, frame| {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let page_uri = page.uri().map(|u| u.to_string()).unwrap_or_default();
                    let frame_uri = frame.uri().map(|u| u.to_string()).unwrap_or_default();
                    let needs_perm_guard = !frame.is_main_frame()
                        && (!is_http_or_https(&frame_uri)
                            || !is_http_or_https(&page_uri)
                            || is_cross_origin(&page_uri, &frame_uri));
                    if needs_perm_guard
                        && let Some(ctx) = frame.js_context_for_script_world(world)
                    {
                        let _ = ctx.evaluate(CROSS_ORIGIN_PERM_GUARD_JS);
                    }
                    let uri = if !frame_uri.is_empty() {
                        frame_uri.clone()
                    } else {
                        page_uri.clone()
                    };
                    if !is_http_or_https(&uri) {
                        return;
                    }
                    let payload = {
                        let Ok(mut guard) = engine.try_borrow_mut() else {
                            return;
                        };
                        guard.cosmetic_payload(&uri)
                    };
                    let Some(payload) = payload else {
                        return;
                    };
                    if payload.is_empty_specific() {
                        return;
                    }
                    let js = build_cosmetic_js(
                        &payload.hide_selectors,
                        &payload.style_rules,
                        &payload.injected_script,
                    );
                    if let Some(ctx) = frame.js_context_for_script_world(world) {
                        let _ = ctx.evaluate(&js);
                    }
                }));
            });
        }
        extension.connect_page_created(move |_, page| {
            let rewrite_ring: Rc<RefCell<VecDeque<(String, Instant)>>> =
                Rc::new(RefCell::new(VecDeque::new()));
            {
                let engine = Rc::clone(&engine);
                let rewrite_ring = Rc::clone(&rewrite_ring);
                connect_send_request_nullable(page, move |page, request| {
                    let Some(request_url) = request.uri() else {
                        return false;
                    };
                    let page_uri = page.uri().unwrap_or_default();
                    let (sec_fetch_dest, sec_fetch_site, accept, referer, content_type, is_ping) =
                        if let Some(headers) = request.http_headers() {
                            let ctype = headers.one("Content-Type").map(|v| v.to_string());
                            let ping = is_hyperlink_audit_request(
                                headers.one("Ping-To").as_deref(),
                                headers.one("Ping-From").as_deref(),
                                ctype.as_deref(),
                            );
                            (
                                headers.one("Sec-Fetch-Dest").map(|v| v.to_string()),
                                headers.one("Sec-Fetch-Site").map(|v| v.to_string()),
                                headers.one("Accept").map(|v| v.to_string()),
                                headers.one("Referer").map(|v| v.to_string()),
                                ctype,
                                ping,
                            )
                        } else {
                            (None, None, None, None, None, false)
                        };
                    if is_ping {
                        return true;
                    }
                    let req_ctx = resolve_request_context(
                        &request_url,
                        &page_uri,
                        sec_fetch_dest.as_deref(),
                        sec_fetch_site.as_deref(),
                        referer.as_deref(),
                    );
                    let is_document = req_ctx.is_document;
                    let effective_source = req_ctx.effective_source;
                    let allow_shield_bypass = req_ctx.allow_shield_bypass;

                    let method = request
                        .http_method()
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| "get".to_string());
                    let resource_type = infer_resource_type_with_headers(
                        &request_url,
                        sec_fetch_dest.as_deref(),
                        accept.as_deref(),
                        content_type.as_deref(),
                    );
                    let (strip_referer, decision) = {
                        let Ok(mut guard) = engine.try_borrow_mut() else {
                            return false;
                        };
                        let decision = guard.check_request_scoped(
                            &request_url,
                            &effective_source,
                            resource_type,
                            &method,
                            is_document,
                            allow_shield_bypass,
                        );
                        (guard.strip_cross_origin_referer(), decision)
                    };
                    if decision.block {
                        return true;
                    }
                    let mut final_url = request_url.to_string();
                    if let Some(redirect_uri) = decision.redirect
                        && !is_document
                        && redirect_uri.starts_with("data:")
                    {
                        request.set_uri(&redirect_uri);
                        final_url = redirect_uri;
                    } else if let Some(rewritten) = decision.rewritten_url
                        && is_http_or_ws(&rewritten)
                        && !rewrite_ring.try_borrow_mut().is_ok_and(|mut ring| {
                            should_skip_rewrite_loop(&mut ring, &request_url, Instant::now())
                        })
                    {
                        request.set_uri(&rewritten);
                        final_url = rewritten;
                    }
                    if let Some(headers) = request.http_headers()
                        && is_http_or_ws(&final_url)
                    {
                        headers.replace("Sec-GPC", "1");
                        headers.replace("DNT", "1");
                        // On top-level navigations effective_source is request_url itself;
                        // compare against the actual Referer header instead.
                        let referer_source = if is_document {
                            referer.as_deref().unwrap_or("")
                        } else {
                            &effective_source
                        };
                        if strip_referer
                            && is_http_or_ws(referer_source)
                            && is_cross_origin(referer_source, &final_url)
                        {
                            headers.remove("Referer");
                        }
                    }
                    false
                });
            }
            let last_spa_url = Rc::new(RefCell::new(String::new()));
            {
                let engine = Rc::clone(&engine);
                let cosmetic_world = cosmetic_world.clone();
                let last_spa_url = Rc::clone(&last_spa_url);
                page.connect_document_loaded(move |page| {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let Some(uri) = page.uri() else {
                            return;
                        };
                        let uri_str = uri.to_string();
                        if let Ok(mut last) = last_spa_url.try_borrow_mut() {
                            *last = uri_str.clone();
                        }
                        let payload = {
                            let Ok(mut guard) = engine.try_borrow_mut() else {
                                return;
                            };
                            guard.cosmetic_payload(&uri_str)
                        };
                        let Some(payload) = payload else {
                            return;
                        };
                        if !payload.hide_selectors.is_empty() || !payload.style_rules.is_empty() {
                            let js = build_cosmetic_js(
                                &payload.hide_selectors,
                                &payload.style_rules,
                                "",
                            );
                            eval_in_cosmetic_world(page, &cosmetic_world, &js);
                        }
                        if payload.generichide {
                            eval_in_cosmetic_world(page, &cosmetic_world, CLEAR_GENERIC_CSS_JS);
                        } else {
                            apply_generic_cosmetics(
                                page,
                                &cosmetic_world,
                                &engine,
                                &payload.exceptions,
                            );
                        }
                    }));
                });
            }
            {
                let engine = Rc::clone(&engine);
                let cosmetic_world = cosmetic_world.clone();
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
                            let Ok(mut last) = last_spa_url.try_borrow_mut() else {
                                return;
                            };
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
                        match payload {
                            Some(payload) => {
                                if !payload.hide_selectors.is_empty()
                                    || !payload.style_rules.is_empty()
                                {
                                    let css_js = build_cosmetic_js(
                                        &payload.hide_selectors,
                                        &payload.style_rules,
                                        "",
                                    );
                                    eval_in_cosmetic_world(page, &cosmetic_world, &css_js);
                                } else {
                                    eval_in_cosmetic_world(
                                        page,
                                        &cosmetic_world,
                                        CLEAR_COSMETIC_CSS_JS,
                                    );
                                }
                                if !payload.injected_script.trim().is_empty() {
                                    let script_js = build_cosmetic_js(&[], &[], &payload.injected_script);
                                    eval_in_main_frame(page, &script_js);
                                }
                                if payload.generichide {
                                    eval_in_cosmetic_world(
                                        page,
                                        &cosmetic_world,
                                        CLEAR_GENERIC_CSS_JS,
                                    );
                                } else {
                                    apply_generic_cosmetics(
                                        page,
                                        &cosmetic_world,
                                        &engine,
                                        &payload.exceptions,
                                    );
                                }
                            }
                            None => eval_in_cosmetic_world(
                                page,
                                &cosmetic_world,
                                CLEAR_COSMETIC_CSS_JS,
                            ),
                        }
                    }));
                });
            }
        });
    }));
}
