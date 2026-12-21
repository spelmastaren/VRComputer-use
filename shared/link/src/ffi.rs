//! C interface, and Java bindings behind the `jni` feature. Texts are UTF-8. Every function that
//! returns text returns JSON: the result, or `{"error": "..."}`.
//!
//! Calls block. On Android, never call them on the main thread.

use std::{
    ffi::{c_char, CStr, CString},
    path::Path,
    sync::OnceLock,
    time::Duration,
};

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::{Forward, Link, Proto};

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new().expect("cannot start threads"))
}

/// `{"cmd": ...}` requests for a running service. One entry point keeps C and Java in step.
#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Command {
    Status,
    NetworkChanged,
    Expose { proto: Proto, port: u16 },
    Unexpose { proto: Proto, port: u16 },
    Forward { peer: String, #[serde(flatten)] forward: ForwardSpec },
    Unforward { peer: String, #[serde(flatten)] forward: ForwardSpec },
    OpenPairing { #[serde(default)] extra: Value },
    ClosePairing,
    PairingOpen,
    SetServer { code: Option<String> },
    RemovePeer { peer: String },
}

#[derive(Deserialize)]
struct ForwardSpec {
    proto: Proto,
    port: u16,
    /// Defaults to the same port on 127.0.0.1.
    listen: Option<std::net::SocketAddr>,
}

impl From<ForwardSpec> for Forward {
    fn from(f: ForwardSpec) -> Self {
        let same = Forward::same(f.proto, f.port);
        Forward { listen: f.listen.unwrap_or(same.listen), ..same }
    }
}

fn answer(result: Result<Value>) -> String {
    result.unwrap_or_else(|e| json!({ "error": format!("{e:#}") })).to_string()
}

pub fn discover(dir: &str, seconds: u32) -> String {
    let wait = Duration::from_secs(seconds.into());
    let found = runtime().block_on(crate::discover(Path::new(dir), wait));
    answer(found.and_then(|f| Ok(serde_json::to_value(f)?)))
}

pub fn pair(dir: &str, name: &str, place: &str, code: &str) -> String {
    let paired = runtime().block_on(crate::pair(Path::new(dir), name, place, code));
    answer(paired.and_then(|p| Ok(serde_json::to_value(p)?)))
}

pub fn start(dir: &str, name: &str, host: bool) -> Result<Link> {
    runtime().block_on(Link::start(Path::new(dir), name, host))
}

pub fn command(link: &Link, request: &str) -> String {
    let run = || -> Result<Value> {
        let peer = |id: &str| id.parse().ok().context("not a device id");
        Ok(match serde_json::from_str(request)? {
            Command::Status => serde_json::to_value(link.status())?,
            Command::NetworkChanged => {
                runtime().block_on(link.network_changed());
                Value::Null
            }
            Command::Expose { proto, port } => {
                link.expose(proto, port);
                Value::Null
            }
            Command::Unexpose { proto, port } => {
                link.unexpose(proto, port);
                Value::Null
            }
            Command::Forward { peer: id, forward } => {
                runtime().block_on(link.forward(peer(&id)?, forward.into()))?;
                Value::Null
            }
            Command::Unforward { peer: id, forward } => {
                link.unforward(peer(&id)?, forward.into());
                Value::Null
            }
            Command::OpenPairing { extra } => serde_json::to_value(runtime().block_on(link.open_pairing(extra)))?,
            Command::ClosePairing => {
                runtime().block_on(link.close_pairing());
                Value::Null
            }
            Command::PairingOpen => link.pairing_open().into(),
            Command::SetServer { code } => {
                link.set_server(code.as_deref())?;
                Value::Null
            }
            Command::RemovePeer { peer: id } => {
                link.remove_peer(peer(&id)?)?;
                Value::Null
            }
        })
    };
    answer(run())
}

pub fn stop(link: Link) {
    runtime().block_on(link.stop());
}

unsafe fn text<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

fn give(s: String) -> *mut c_char {
    CString::new(s).map_or(std::ptr::null_mut(), CString::into_raw)
}

const BAD_TEXT: &str = r#"{"error":"a text argument is missing or not UTF-8"}"#;

/// # Safety
/// `dir` must be a valid C string. Free the result with [`vrcu_link_free`].
#[no_mangle]
pub unsafe extern "C" fn vrcu_link_discover(dir: *const c_char, seconds: u32) -> *mut c_char {
    give(match text(dir) {
        Some(dir) => discover(dir, seconds),
        None => BAD_TEXT.into(),
    })
}

/// # Safety
/// All arguments must be valid C strings. Free the result with [`vrcu_link_free`].
#[no_mangle]
pub unsafe extern "C" fn vrcu_link_pair(
    dir: *const c_char,
    name: *const c_char,
    place: *const c_char,
    code: *const c_char,
) -> *mut c_char {
    give(match (text(dir), text(name), text(place), text(code)) {
        (Some(dir), Some(name), Some(place), Some(code)) => pair(dir, name, place, code),
        _ => BAD_TEXT.into(),
    })
}

/// Returns null on failure, with the reason in `error` when `error` is not null.
///
/// # Safety
/// `dir` and `name` must be valid C strings and `error` null or writable. End the service with
/// [`vrcu_link_stop`].
#[no_mangle]
pub unsafe extern "C" fn vrcu_link_start(
    dir: *const c_char,
    name: *const c_char,
    host: bool,
    error: *mut *mut c_char,
) -> *mut Link {
    let started = match (text(dir), text(name)) {
        (Some(dir), Some(name)) => start(dir, name, host).map_err(|e| answer(Err(e))),
        _ => Err(BAD_TEXT.into()),
    };
    match started {
        Ok(link) => Box::into_raw(Box::new(link)),
        Err(e) => {
            if !error.is_null() {
                *error = give(e);
            }
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `link` must come from [`vrcu_link_start`] and still be running. Free the result with
/// [`vrcu_link_free`].
#[no_mangle]
pub unsafe extern "C" fn vrcu_link_command(link: *const Link, request: *const c_char) -> *mut c_char {
    give(match (link.as_ref(), text(request)) {
        (Some(link), Some(request)) => command(link, request),
        _ => BAD_TEXT.into(),
    })
}

/// # Safety
/// `link` must come from [`vrcu_link_start`]. It is invalid afterwards.
#[no_mangle]
pub unsafe extern "C" fn vrcu_link_stop(link: *mut Link) {
    if !link.is_null() {
        stop(*Box::from_raw(link));
    }
}

/// # Safety
/// `text` must come from this library, and is invalid afterwards.
#[no_mangle]
pub unsafe extern "C" fn vrcu_link_free(text: *mut c_char) {
    if !text.is_null() {
        drop(CString::from_raw(text));
    }
}

#[cfg(feature = "jni")]
mod java {
    //! Natives for `se.vrcu.link.VrcuLink`, see `android/VrcuLink.java`.
    use super::*;
    use jni::{
        objects::{JClass, JObject, JString},
        sys::{jboolean, jint, jlong, jstring},
        JNIEnv,
    };

    fn read(env: &mut JNIEnv, s: &JString) -> String {
        env.get_string(s).map(Into::into).unwrap_or_default()
    }

    fn write(env: &mut JNIEnv, s: String) -> jstring {
        env.new_string(s).map_or(std::ptr::null_mut(), |s| s.into_raw())
    }

    /// Gives the network code access to Android's DNS settings. Call once, before anything else.
    #[no_mangle]
    pub extern "system" fn Java_se_vrcu_link_VrcuLink_nativeInit(env: JNIEnv, _: JClass, context: JObject) {
        #[cfg(target_os = "android")]
        if let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(context)) {
            // Both must live as long as the process.
            let context = std::mem::ManuallyDrop::new(context);
            unsafe {
                iroh::dns::install_android_jni_context(
                    vm.get_java_vm_pointer().cast(),
                    context.as_obj().as_raw().cast(),
                );
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = (env, context);
    }

    #[no_mangle]
    pub extern "system" fn Java_se_vrcu_link_VrcuLink_nativeDiscover(
        mut env: JNIEnv, _: JClass, dir: JString, seconds: jint,
    ) -> jstring {
        let dir = read(&mut env, &dir);
        write(&mut env, discover(&dir, seconds.max(0) as u32))
    }

    #[no_mangle]
    pub extern "system" fn Java_se_vrcu_link_VrcuLink_nativePair(
        mut env: JNIEnv, _: JClass, dir: JString, name: JString, place: JString, code: JString,
    ) -> jstring {
        let [dir, name, place, code] = [dir, name, place, code].map(|s| read(&mut env, &s));
        write(&mut env, pair(&dir, &name, &place, &code))
    }

    #[no_mangle]
    pub extern "system" fn Java_se_vrcu_link_VrcuLink_nativeStart(
        mut env: JNIEnv, _: JClass, dir: JString, name: JString, host: jboolean,
    ) -> jlong {
        let [dir, name] = [dir, name].map(|s| read(&mut env, &s));
        match start(&dir, &name, host != 0) {
            Ok(link) => Box::into_raw(Box::new(link)) as jlong,
            Err(e) => {
                env.throw_new("java/io/IOException", format!("{e:#}")).ok();
                0
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_se_vrcu_link_VrcuLink_nativeCommand(
        mut env: JNIEnv, _: JClass, link: jlong, request: JString,
    ) -> jstring {
        let request = read(&mut env, &request);
        let answer = match unsafe { (link as *const Link).as_ref() } {
            Some(link) => command(link, &request),
            None => r#"{"error":"not running"}"#.into(),
        };
        write(&mut env, answer)
    }

    #[no_mangle]
    pub extern "system" fn Java_se_vrcu_link_VrcuLink_nativeStop(_: JNIEnv, _: JClass, link: jlong) {
        unsafe { vrcu_link_stop(link as *mut Link) }
    }
}
