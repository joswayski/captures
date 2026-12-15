//! Native update checks and explicit verified acquisition/installation intent.
//! Replacement belongs to the external supervisor or installed Preview helper.
use std::{
    ffi::{CStr, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::Arc,
};

use captures_app::updater::{
    Renderer, ShutdownIntentDestination,
    checks::{CheckWorker, client_from_key_file},
};
use serde::Deserialize;
use serde_json::json;

pub struct CapturesUpdateChecks {
    worker: CheckWorker,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    endpoint: Option<String>,
    key_file: Option<PathBuf>,
    renderer: Renderer,
    current_version: Option<String>,
    staging_directory: Option<PathBuf>,
    base_archive: Option<PathBuf>,
    #[serde(default)]
    install_request: bool,
    #[serde(default)]
    preview: bool,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Check {
        show_changelog: Option<bool>,
        /// A capture or editor is open: an installing update warns it closes them.
        #[serde(default)]
        open_captures: bool,
        /// Update now was pressed: a verified package installs and restarts.
        #[serde(default)]
        installing: bool,
        #[serde(default)]
        automatic: bool,
    },
    Poll {
        show_changelog: Option<bool>,
        #[serde(default)]
        open_captures: bool,
        #[serde(default)]
        installing: bool,
    },
    DownloadVerify {
        show_changelog: Option<bool>,
        #[serde(default)]
        open_captures: bool,
        #[serde(default)]
        installing: bool,
    },
    CancelDownload {
        show_changelog: Option<bool>,
        #[serde(default)]
        open_captures: bool,
        #[serde(default)]
        installing: bool,
    },
    InstallPreview {
        show_changelog: Option<bool>,
        #[serde(default)]
        open_captures: bool,
        #[serde(default)]
        installing: bool,
        restart: captures_app::updater::RestartIntent,
    },
    /// The user's Quit: hand a downloaded update to the helper, which
    /// installs it once Captures exits, without reopening it.
    InstallOnQuit {
        show_changelog: Option<bool>,
        #[serde(default)]
        open_captures: bool,
        #[serde(default)]
        installing: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShutdownRequest {
    path: PathBuf,
    history_root: PathBuf,
    settings_file: PathBuf,
    status: Option<captures_app::updater::checks::CheckStatus>,
    restart: Option<captures_app::updater::RestartIntent>,
    install_session: Option<String>,
}

/// Validate an explicit development-only shutdown destination, or publish a
/// previously captured staged status/visibility after the host's accepted drain.
/// No HTTP, replacement, enrollment or settings migration. Not authentication.
///
/// # Safety
/// `request_json` is readable NUL-terminated UTF-8 for this call. Free the owned
/// response exactly once with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_update_shutdown_intent_v1(
    request_json: *const c_char,
) -> *mut c_char {
    let value = catch_unwind(AssertUnwindSafe(|| {
        let result = (|| {
            if request_json.is_null() {
                return Err("Shutdown intent request is null.".to_owned());
            }
            // SAFETY: Caller upholds the documented string lifetime.
            let bytes = unsafe { CStr::from_ptr(request_json) }.to_bytes();
            if bytes.len() > 256 * 1024 {
                return Err("Shutdown intent request exceeds 256 KiB.".to_owned());
            }
            let request: ShutdownRequest = serde_json::from_slice(bytes)
                .map_err(|_| "Invalid shutdown intent command.".to_owned())?;
            let destination = ShutdownIntentDestination::new(
                &request.path,
                &request.history_root,
                &request.settings_file,
            )
            .map_err(|error| error.to_string())?;
            let session = request
                .install_session
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(|_| "Invalid installation session.".to_owned())?;
            let written = match (request.status, request.restart) {
                (None, None) if session.is_none() => false,
                (Some(status), Some(restart)) => destination
                    .write(&status, restart, session)
                    .map_err(|error| error.to_string())?,
                _ => {
                    return Err(
                        "Shutdown intent needs both staged status and restart intent.".into(),
                    );
                }
            };
            Ok(json!({"written":written}))
        })();
        match result {
            Ok(result) => json!({"ok":true,"result":result}),
            Err(error) => json!({"ok":false,"error":error}),
        }
    }))
    .unwrap_or_else(|_| json!({"ok":false,"error":"Shutdown intent bridge failed."}));
    crate::region::response(value)
}

/// Construct an idle checker from explicit configuration, without HTTP.
///
/// # Safety
/// `configuration_json` must be readable NUL-terminated UTF-8 for this call.
/// Exclusively own the returned handle and free it once with the matching free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_update_checks_create_v1(
    configuration_json: *const c_char,
) -> *mut CapturesUpdateChecks {
    catch_unwind(AssertUnwindSafe(|| {
        if configuration_json.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: Caller upholds the documented string lifetime.
        let bytes = unsafe { CStr::from_ptr(configuration_json) }.to_bytes();
        if bytes.len() > 64 * 1024 {
            return std::ptr::null_mut();
        }
        let Ok(config) = serde_json::from_slice::<Configuration>(bytes) else {
            return std::ptr::null_mut();
        };
        if config.preview {
            if config.endpoint.is_some()
                || config.key_file.is_some()
                || config.current_version.is_some()
                || config.staging_directory.is_some()
                || config.base_archive.is_some()
                || config.install_request
            {
                return std::ptr::null_mut();
            }
            return CheckWorker::preview(config.renderer, Arc::new(|| {}))
                .map(|worker| Box::into_raw(Box::new(CapturesUpdateChecks { worker })))
                .unwrap_or(std::ptr::null_mut());
        }
        if config.install_request && config.staging_directory.is_none() {
            return std::ptr::null_mut();
        }
        let (Some(endpoint), Some(key_file), Some(version)) =
            (config.endpoint, config.key_file, config.current_version)
        else {
            return std::ptr::null_mut();
        };
        let Ok(client) = client_from_key_file(&endpoint, &key_file, config.renderer, &version)
        else {
            return std::ptr::null_mut();
        };
        let client = if let Some(path) = config.base_archive {
            if config.staging_directory.is_none() {
                return std::ptr::null_mut();
            }
            let Ok(client) = client.with_base_archive(path) else {
                return std::ptr::null_mut();
            };
            client
        } else {
            client
        };
        let Ok(mut worker) = CheckWorker::new(client, Arc::new(|| {}), config.staging_directory)
        else {
            return std::ptr::null_mut();
        };
        if config.install_request {
            worker.enable_install_request();
        }
        Box::into_raw(Box::new(CapturesUpdateChecks { worker }))
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Nonblocking Check/Poll on the owning UI thread. Parse errors never echo input.
///
/// # Safety
/// `handle` is live and exclusively accessed; `request_json` is readable
/// NUL-terminated UTF-8. Free the returned owned JSON with captures_settings_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_update_checks_request_v1(
    handle: *mut CapturesUpdateChecks,
    request_json: *const c_char,
) -> *mut c_char {
    let value = catch_unwind(AssertUnwindSafe(|| {
        let result = (|| {
            if handle.is_null() || request_json.is_null() {
                return Err("Update-check pointer is null.");
            }
            // SAFETY: Caller upholds the exclusive handle/string contracts.
            let bytes = unsafe { CStr::from_ptr(request_json) }.to_bytes();
            if bytes.len() > 256 * 1024 {
                return Err("Update-check request exceeds 256 KiB.");
            }
            let request = serde_json::from_slice::<Request>(bytes)
                .map_err(|_| "Invalid update-check command.")?;
            let worker = &mut unsafe { &mut *handle }.worker;
            worker.poll();
            let (show_changelog, open_captures, installing) = match request {
                Request::Check {
                    show_changelog,
                    open_captures,
                    installing,
                    ..
                }
                | Request::Poll {
                    show_changelog,
                    open_captures,
                    installing,
                }
                | Request::DownloadVerify {
                    show_changelog,
                    open_captures,
                    installing,
                }
                | Request::CancelDownload {
                    show_changelog,
                    open_captures,
                    installing,
                }
                | Request::InstallPreview {
                    show_changelog,
                    open_captures,
                    installing,
                    ..
                }
                | Request::InstallOnQuit {
                    show_changelog,
                    open_captures,
                    installing,
                } => (show_changelog.unwrap_or(true), open_captures, installing),
            };
            let accepted = match request {
                Request::Check { automatic, .. } => {
                    if automatic {
                        worker.check_automatically()
                    } else {
                        worker.check()
                    }
                }
                Request::DownloadVerify { .. } => worker.download(),
                Request::CancelDownload { .. } => worker.cancel_download(),
                Request::Poll { .. } => false,
                Request::InstallOnQuit { .. } => worker.install_on_quit(),
                Request::InstallPreview { restart, .. } => {
                    worker
                        .launch_preview_install(restart)
                        .map_err(|_| "Could not start the verified installer; check again.")?;
                    true
                }
            };
            Ok(json!({"accepted":accepted, "checking":worker.checking(),
                "status":worker.status(), "presentation":worker.presentation(),
                "generation":worker.generation(), "notice":worker.notice(show_changelog, open_captures, installing)}))
        })();
        match result {
            Ok(result) => json!({"ok":true, "result":result}),
            Err(error) => json!({"ok":false, "error":error}),
        }
    }))
    .unwrap_or_else(|_| json!({"ok":false, "error":"Update-check bridge failed."}));
    crate::region::response(value)
}

/// Cancel/join bounded HTTP off the UI thread before host termination.
///
/// # Safety
/// `handle` is null or an exclusively owned live handle from create. No requests
/// may overlap freeing or use it afterwards. A blocked request can take 60 s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn captures_update_checks_free_v1(handle: *mut CapturesUpdateChecks) {
    crate::ffi_catch((), || {
        if !handle.is_null() {
            // SAFETY: Caller transfers exclusive ownership exactly once.
            drop(unsafe { Box::from_raw(handle) });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::ffi::CString;
    use std::net::TcpListener;

    fn call(handle: *mut CapturesUpdateChecks, request: &str) -> Value {
        let input = CString::new(request).unwrap();
        let pointer = unsafe { captures_update_checks_request_v1(handle, input.as_ptr()) };
        let value = serde_json::from_slice(unsafe { CStr::from_ptr(pointer) }.to_bytes()).unwrap();
        unsafe { crate::captures_settings_free_v1(pointer) };
        value
    }

    #[test]
    fn idle_poll_and_rejected_install_commands_never_request_or_expose_configuration() {
        let root = tempfile::tempdir().unwrap();
        let key_file = root.path().join("public.key");
        // Public key from the upstream Minisign compatibility fixture.
        std::fs::write(&key_file, "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let config = json!({"endpoint":format!("http://{}/private-endpoint", listener.local_addr().unwrap()),
            "key_file":key_file, "renderer":"wgpu", "current_version":"2026.9.99"});
        let input = CString::new(config.to_string()).unwrap();
        let handle = unsafe { captures_update_checks_create_v1(input.as_ptr()) };
        assert!(!handle.is_null());
        let reply = call(handle, r#"{"operation":"poll"}"#);
        assert_eq!(reply["result"]["status"]["state"], "idle");
        assert_eq!(
            reply["result"]["presentation"]["version"],
            "Native development 2026.9.99"
        );
        assert_eq!(reply["result"]["checking"], false);
        assert_eq!(reply["result"]["generation"], 0);
        assert!(reply["result"]["notice"].is_null());
        assert!(!reply.to_string().contains("private-endpoint"));
        for request in [
            r#"{"operation":"download_verify"}"#,
            r#"{"operation":"cancel_download"}"#,
            // Development endpoints never install on quit.
            r#"{"operation":"install_on_quit"}"#,
        ] {
            let reply = call(handle, request);
            assert_eq!(reply["result"]["accepted"], false);
            assert_eq!(reply["result"]["generation"], 0);
            assert!(reply["result"]["presentation"]["acquisition"].is_null());
        }
        for request in [
            r#"{"operation":"install"}"#,
            r#"{"operation":"download"}"#,
            r#"{"operation":"check","endpoint":"private-secret"}"#,
        ] {
            assert_eq!(
                call(handle, request),
                json!({"ok":false,"error":"Invalid update-check command."})
            );
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        unsafe { captures_update_checks_free_v1(handle) };
        let mut invalid = config.clone();
        invalid["install_request"] = json!(true);
        let input = CString::new(invalid.to_string()).unwrap();
        assert!(unsafe { captures_update_checks_create_v1(input.as_ptr()) }.is_null());
        for path in [
            "relative".into(),
            key_file.clone(),
            root.path().join("missing"),
        ] {
            let mut invalid = config.clone();
            invalid["staging_directory"] = json!(path);
            let input = CString::new(invalid.to_string()).unwrap();
            assert!(unsafe { captures_update_checks_create_v1(input.as_ptr()) }.is_null());
        }
        let mut staged = config.clone();
        staged["staging_directory"] = json!(root.path());
        let input = CString::new(staged.to_string()).unwrap();
        let handle = unsafe { captures_update_checks_create_v1(input.as_ptr()) };
        assert!(!handle.is_null());
        assert!(
            call(handle, r#"{"operation":"poll"}"#)["result"]["presentation"]["acquisition"]
                .is_null()
        );
        unsafe { captures_update_checks_free_v1(handle) };
        for (staging, base) in [
            (false, root.path().join("unread-base")),
            (true, "relative".into()),
        ] {
            let mut invalid = config.clone();
            invalid["base_archive"] = json!(base);
            if staging {
                invalid["staging_directory"] = json!(root.path());
            }
            let input = CString::new(invalid.to_string()).unwrap();
            assert!(unsafe { captures_update_checks_create_v1(input.as_ptr()) }.is_null());
        }
        let mut delta = config.clone();
        delta["staging_directory"] = json!(root.path());
        delta["base_archive"] = json!(root.path().join("unread-base"));
        let input = CString::new(delta.to_string()).unwrap();
        let handle = unsafe { captures_update_checks_create_v1(input.as_ptr()) };
        assert!(!handle.is_null());
        let reply = call(handle, r#"{"operation":"poll"}"#);
        assert_eq!(reply["result"]["status"]["state"], "idle");
        assert!(!reply.to_string().contains("unread-base"));
        assert!(!root.path().join("unread-base").exists());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        unsafe { captures_update_checks_free_v1(handle) };
        let mut invalid = config;
        invalid["current_version"] = json!("invalid");
        let input = CString::new(invalid.to_string()).unwrap();
        assert!(unsafe { captures_update_checks_create_v1(input.as_ptr()) }.is_null());
    }
}
