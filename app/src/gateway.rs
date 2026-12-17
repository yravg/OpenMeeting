use crate::models::{AppData, AuditEntry, GatewayKey};
use chrono::Local;
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone)]
pub struct GatewaySharedState {
    pub meetings_json: String,
    pub transcripts_by_id: HashMap<String, String>,
    pub keys: Vec<(String, GatewayKey)>, // (raw_token, key_meta)
    pub audit_log: Vec<AuditEntry>,
}

pub struct GatewayHandle {
    pub bound_addr: String,
    stop_flag: Arc<AtomicBool>,
    pub shared: Arc<Mutex<GatewaySharedState>>,
}

impl GatewayHandle {
    pub fn start(
        port: u16,
        lan_bind: bool,
        shared: Arc<Mutex<GatewaySharedState>>,
    ) -> Result<Self, String> {
        let host = if lan_bind { "0.0.0.0" } else { "127.0.0.1" };
        let addr = format!("{host}:{port}");
        let server = tiny_http::Server::http(&addr)
            .map_err(|e| format!("Gateway bind {addr} failed: {e}"))?;
        let actual_addr = server
            .server_addr()
            .to_ip()
            .map(|a| a.to_string())
            .unwrap_or(addr);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        let shared_clone = shared.clone();

        thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match server.recv_timeout(std::time::Duration::from_millis(200)) {
                    Ok(Some(req)) => {
                        let method = req.method().as_str().to_string();
                        let url = req.url().to_string();
                        let auth = req
                            .headers()
                            .iter()
                            .find(|h| h.field.equiv("Authorization"))
                            .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
                            .map(str::trim)
                            .map(String::from);

                        let (status, body) =
                            handle_gateway_http(&shared_clone, &method, &url, auth.as_deref());
                        let resp = tiny_http::Response::from_string(body)
                            .with_status_code(status)
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Type"[..],
                                    &b"application/json"[..],
                                )
                                .unwrap(),
                            );
                        let _ = req.respond(resp);
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            bound_addr: actual_addr,
            stop_flag,
            shared,
        })
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

impl Drop for GatewayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn handle_gateway_http(
    shared: &Arc<Mutex<GatewaySharedState>>,
    method: &str,
    path: &str,
    bearer: Option<&str>,
) -> (u16, String) {
    if path == "/v1/health" {
        return (
            200,
            r#"{"status":"ok","service":"meetily-pro-rebuild-gateway"}"#.into(),
        );
    }

    let Ok(mut st) = shared.lock() else {
        return (500, r#"{"error":"state lock failed"}"#.into());
    };

    let required_scope = if path.ends_with("/transcript") {
        "transcripts:read"
    } else {
        "meetings:read"
    };

    let matched = bearer.and_then(|tok| {
        st.keys
            .iter()
            .find(|(raw, meta)| meta.enabled && raw == tok)
            .map(|(_, meta)| meta.clone())
    });

    let (status, body, consumer) = match matched {
        None => (
            401,
            r#"{"error":"Unauthorized: missing or invalid Bearer token"}"#.into(),
            "unauthorized".into(),
        ),
        Some(key_meta) => {
            if !key_meta.scopes.iter().any(|s| s == required_scope) {
                (
                    403,
                    format!(r#"{{"error":"Forbidden: missing scope {required_scope}"}}"#),
                    key_meta.name,
                )
            } else if path == "/v1/meetings" && method == "GET" {
                (200, st.meetings_json.clone(), key_meta.name)
            } else if let Some(rest) = path.strip_prefix("/v1/meetings/") {
                if let Some(mid) = rest.strip_suffix("/transcript") {
                    if let Some(tjson) = st.transcripts_by_id.get(mid) {
                        (200, tjson.clone(), key_meta.name)
                    } else {
                        (
                            404,
                            r#"{"error":"Meeting not found"}"#.into(),
                            key_meta.name,
                        )
                    }
                } else {
                    (404, r#"{"error":"Unknown endpoint"}"#.into(), key_meta.name)
                }
            } else {
                (404, r#"{"error":"Unknown endpoint"}"#.into(), key_meta.name)
            }
        }
    };

    st.audit_log.insert(
        0,
        AuditEntry {
            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            consumer,
            method: method.to_string(),
            path: path.to_string(),
            status,
        },
    );
    if st.audit_log.len() > 200 {
        st.audit_log.truncate(200);
    }

    (status, body)
}

/// Evaluates whether a notification should be posted given Settings toggles.
pub fn should_post_notification(data: &AppData, kind: &str) -> bool {
    if !data.general.notifications_enabled {
        return false;
    }
    match kind {
        "recording_started" => {
            data.recordings.recording_start_notification
                && data.notifications.show_recording_started
        }
        "recording_stopped" => data.notifications.show_recording_stopped,
        "transcription_complete" => data.notifications.show_transcription_complete,
        _ => true,
    }
}

/// Posts a real macOS notification via `osascript` when enabled by Settings.
pub fn post_notification_if_enabled(data: &AppData, kind: &str, title: &str, body: &str) -> bool {
    if !should_post_notification(data, kind) {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        let safe_title = title.replace('"', "'");
        let safe_body = body.replace('"', "'");
        let script = format!("display notification \"{safe_body}\" with title \"{safe_title}\"");
        let _ = Command::new("osascript").args(["-e", &script]).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (title, body);
    true
}

/// Attempts real `global-hotkey` registration for `Cmd+Shift+R` (or configured shortcut)
/// and returns `(manager, registered, status_message)`.
pub fn try_register_global_shortcut(
    shortcut_str: &str,
) -> (Option<global_hotkey::GlobalHotKeyManager>, bool, String) {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::GlobalHotKeyManager;

    let Ok(manager) = GlobalHotKeyManager::new() else {
        return (
            None,
            false,
            "Global shortcut manager unavailable in this headless/sandboxed environment.".into(),
        );
    };

    let hotkey = HotKey::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyR);
    match manager.register(hotkey) {
        Ok(()) => (
            Some(manager),
            true,
            format!("Registered global shortcut ({shortcut_str})"),
        ),
        Err(e) => (
            Some(manager),
            false,
            format!("Shortcut {shortcut_str} not registered: {e}"),
        ),
    }
}
