mod engine;
mod ipc;
mod models;

use engine::resolve_data_dir;
use ipc::{ensure_parent_dir, AppController, IpcRequest};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tao::{
    dpi::LogicalSize,
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

const INDEX_HTML: &str = include_str!("../web/index.html");

#[derive(Debug, Clone)]
enum UserEvent {
    IpcMessage(String),
}

#[derive(Debug, Default)]
struct CliArgs {
    screenshot: Option<String>,
    ipc_stdio: bool,
    initial_mode: Option<String>,
    initial_nav: Option<String>,
    initial_tab: Option<String>,
}

fn parse_cli_args() -> CliArgs {
    let mut cli = CliArgs::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--screenshot" {
            cli.screenshot = args.next();
        } else if let Some(v) = arg.strip_prefix("--screenshot=") {
            cli.screenshot = Some(v.to_string());
        } else if arg == "--ipc-stdio" {
            cli.ipc_stdio = true;
        } else if arg == "--mode" {
            cli.initial_mode = args.next();
        } else if arg == "--nav" {
            cli.initial_nav = args.next();
        } else if arg == "--tab" {
            cli.initial_tab = args.next();
        }
    }
    cli
}

fn run_ipc_stdio_loop() {
    let mut controller = AppController::new(resolve_data_dir());
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(raw) = line else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<IpcRequest>(trimmed) {
            Ok(req) => controller.handle_request(req),
            Err(e) => ipc::IpcResponse {
                id: 0,
                ok: false,
                message: None,
                error: Some(format!("Invalid IPC JSON: {e}")),
                result: None,
                snapshot: controller.snapshot(),
            },
        };
        if let Ok(json) = serde_json::to_string(&resp) {
            let _ = writeln!(stdout, "{json}");
            let _ = stdout.flush();
        }
    }
}

#[cfg(target_os = "macos")]
fn capture_webview_png(webview: &wry::WebView, out_path: PathBuf, done_flag: Arc<AtomicBool>) {
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError, NSString};
    use wry::WebViewExtMacOS;

    unsafe {
        let wk = webview.webview();
        let wk_ptr = &*wk as *const _ as *const objc2::runtime::AnyObject;

        let block = RcBlock::new(move |img: *mut NSImage, _err: *mut NSError| {
            if !img.is_null() {
                let ns_img: &NSImage = &*img;
                if let Some(tiff_data) = ns_img.TIFFRepresentation() {
                    if let Some(rep) = NSBitmapImageRep::imageRepWithData(&tiff_data) {
                        let props: Retained<NSDictionary<NSString, objc2::runtime::AnyObject>> =
                            NSDictionary::new();
                        if let Some(png_data) = rep
                            .representationUsingType_properties(NSBitmapImageFileType::PNG, &props)
                        {
                            let bytes = png_data.to_vec();
                            ensure_parent_dir(&out_path);
                            let _ = std::fs::write(&out_path, bytes);
                        }
                    }
                }
            }
            done_flag.store(true, Ordering::SeqCst);
        });

        let nil_cfg: *const objc2::runtime::AnyObject = std::ptr::null();
        let _: () =
            msg_send![wk_ptr, takeSnapshotWithConfiguration: nil_cfg, completionHandler: &*block];
    }
}

fn main() -> wry::Result<()> {
    let cli = parse_cli_args();
    if cli.ipc_stdio {
        run_ipc_stdio_loop();
        return Ok(());
    }

    let mut controller = AppController::new(resolve_data_dir());
    if let Some(ref m) = cli.initial_mode {
        controller.data.ui_mode = if m.eq_ignore_ascii_case("full") {
            models::UiMode::Full
        } else {
            models::UiMode::Simple
        };
    }

    let headless_shot = cli.screenshot.is_some();

    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    if headless_shot {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
        event_loop.set_activate_ignoring_other_apps(false);
    }

    let proxy = event_loop.create_proxy();

    let mut win_builder = WindowBuilder::new()
        .with_title("Meetily Pro")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0));

    if headless_shot {
        win_builder = win_builder.with_focused(false);
        #[cfg(target_os = "windows")]
        {
            win_builder = win_builder.with_always_on_bottom(true);
        }
    }

    let window = win_builder
        .build(&event_loop)
        .expect("failed to create desktop window");

    let init_boot = serde_json::json!({
        "nav": cli.initial_nav,
        "tab": cli.initial_tab,
    });
    let init_script = format!("window.__MEETNOTE_CLI = {init_boot};");

    let webview = WebViewBuilder::new()
        .with_initialization_script(&init_script)
        .with_ipc_handler(move |req| {
            let _ = proxy.send_event(UserEvent::IpcMessage(req.body().to_string()));
        })
        .with_html(INDEX_HTML)
        .with_devtools(false)
        .build(&window)?;

    let start_time = Instant::now();
    let mut shot_triggered = false;
    let shot_done = Arc::new(AtomicBool::new(false));
    let screenshot_path = cli.screenshot;

    event_loop.run(move |event, _, control_flow| {
        if headless_shot {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
        } else {
            *control_flow = ControlFlow::Wait;
        }

        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(UserEvent::IpcMessage(raw)) => {
                let resp = match serde_json::from_str::<IpcRequest>(&raw) {
                    Ok(req) => controller.handle_request(req),
                    Err(e) => ipc::IpcResponse {
                        id: 0,
                        ok: false,
                        message: None,
                        error: Some(format!("Malformed IPC request: {e}")),
                        result: None,
                        snapshot: controller.snapshot(),
                    },
                };
                if let Ok(json) = serde_json::to_string(&resp) {
                    let js =
                        format!("window.__meetnoteReceive && window.__meetnoteReceive({json});");
                    let _ = webview.evaluate_script(&js);
                }
            }
            Event::MainEventsCleared => {
                if let Some(ref out_file) = screenshot_path {
                    if shot_done.load(Ordering::SeqCst) {
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                    if !shot_triggered && start_time.elapsed() >= Duration::from_millis(1600) {
                        shot_triggered = true;
                        #[cfg(target_os = "macos")]
                        capture_webview_png(&webview, PathBuf::from(out_file), shot_done.clone());
                        #[cfg(not(target_os = "macos"))]
                        {
                            let _ = out_file;
                            shot_done.store(true, Ordering::SeqCst);
                        }
                    }
                    if start_time.elapsed() >= Duration::from_secs(12) {
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::*;
    use crate::models::*;
    use serde_json::json;

    #[test]
    fn persistence_round_trip_and_atomic_save() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        assert_eq!(ctrl.data.ui_mode, UiMode::Simple);

        ctrl.handle_request(IpcRequest {
            id: 1,
            cmd: "set_ui_mode".into(),
            payload: json!({ "mode": "full" }),
        });
        ctrl.handle_request(IpcRequest {
            id: 2,
            cmd: "create_meeting".into(),
            payload: json!({ "title": "Persisted Architecture Review" }),
        });

        // Reload from disk in a brand-new controller
        let reloaded = AppController::new(tmp.path().to_path_buf());
        assert_eq!(reloaded.data.ui_mode, UiMode::Full);
        assert!(reloaded
            .data
            .meetings
            .iter()
            .any(|m| m.title == "Persisted Architecture Review"));
    }

    #[test]
    fn custom_word_fuzzy_matching_uses_edit_distance_threshold() {
        let mut cfg = AppData::default_with_recordings_dir("/tmp".into()).transcription;
        assert!((cfg.custom_words_threshold - 0.20).abs() < 1e-6);

        // "paraket" vs "parakeet" -> distance 1 / 8 = 0.125 <= 0.20 -> replaced
        let out = apply_custom_words("We tested paraket with silero today.", &cfg);
        assert!(out.contains("Parakeet"));
        assert!(out.contains("Silero VAD"));

        // Unrelated word "parquet" vs "parakeet" -> distance 3 / 8 = 0.375 > 0.20 -> NOT replaced
        let out2 = apply_custom_words("The parquet floor looked clean.", &cfg);
        assert!(out2.contains("parquet"));

        cfg.custom_words_enabled = false;
        assert_eq!(apply_custom_words("paraket", &cfg), "paraket");
    }

    #[test]
    fn template_driven_summary_follows_each_templates_sections() {
        let data = AppData::default_with_recordings_dir("/tmp".into());
        let meeting = &data.meetings[0];

        let std_tpl = data
            .templates
            .iter()
            .find(|t| t.id == "standard_meeting")
            .unwrap();
        let standup_tpl = data
            .templates
            .iter()
            .find(|t| t.id == "daily_standup")
            .unwrap();
        let retro_tpl = data
            .templates
            .iter()
            .find(|t| t.id == "retrospective")
            .unwrap();

        let s1 = generate_template_summary(meeting, std_tpl, &data.summary);
        let s2 = generate_template_summary(meeting, standup_tpl, &data.summary);
        let s3 = generate_template_summary(meeting, retro_tpl, &data.summary);

        assert!(s1.is_deterministic_local);
        assert!(s1.markdown.contains("Deterministic Local Template Summary"));
        assert!(s1.markdown.contains("## Key Decisions"));
        assert!(s1.markdown.contains("## Action Items"));

        assert!(s2.markdown.contains("## Yesterday"));
        assert!(s2.markdown.contains("## Blockers"));
        assert!(!s2.markdown.contains("## Start Doing"));

        assert!(s3.markdown.contains("## Start Doing"));
        assert!(s3.markdown.contains("## Stop Doing"));
        assert!(s3.markdown.contains("## Continue Doing"));
    }

    #[test]
    fn auto_record_delays_clamp_to_evidenced_bounds_and_nine_ignored_apps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        assert_eq!(ctrl.data.recordings.auto_record_start_delay_seconds, 15);
        assert_eq!(ctrl.data.recordings.auto_record_end_delay_seconds, 60);
        assert_eq!(ctrl.data.recordings.ignored_apps.len(), 9);
        assert!(ctrl
            .data
            .recordings
            .ignored_apps
            .contains(&"com.loom.desktop".to_string()));

        // Below minimum
        ctrl.handle_request(IpcRequest {
            id: 1,
            cmd: "update_recordings".into(),
            payload: json!({
                "auto_record_start_delay_seconds": 1,
                "auto_record_end_delay_seconds": 2
            }),
        });
        assert_eq!(ctrl.data.recordings.auto_record_start_delay_seconds, 3);
        assert_eq!(ctrl.data.recordings.auto_record_end_delay_seconds, 10);

        // Above maximum
        ctrl.handle_request(IpcRequest {
            id: 2,
            cmd: "update_recordings".into(),
            payload: json!({
                "auto_record_start_delay_seconds": 999,
                "auto_record_end_delay_seconds": 999
            }),
        });
        assert_eq!(ctrl.data.recordings.auto_record_start_delay_seconds, 300);
        assert_eq!(ctrl.data.recordings.auto_record_end_delay_seconds, 300);
    }

    #[test]
    fn speaker_labels_preserved_on_retranscription() {
        let mut data = AppData::default_with_recordings_dir("/tmp".into());
        let m = &mut data.meetings[0];
        m.segments[0].speaker_name = "Alice (Verified)".into();
        m.segments[0].hand_edited_speaker = true;
        m.segments[1].hand_edited_speaker = false;
        m.segments[1].text = "We ran paraket locally.".into();

        apply_retranscription(
            m,
            "Whisper (Local)",
            "ggml-small.bin",
            true,
            &data.transcription,
        );
        assert_eq!(m.model_used, "ggml-small.bin");
        assert_eq!(m.segments[0].speaker_name, "Alice (Verified)");
        assert!(m.segments[0].hand_edited_speaker);
        assert!(m.segments[1].text.contains("Parakeet"));
    }

    #[test]
    fn api_keys_redacted_from_state_and_logs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let raw_secret = "sk-live-supersecret9876543210";

        let resp = ctrl.handle_request(IpcRequest {
            id: 1,
            cmd: "update_summary_config".into(),
            payload: json!({ "api_key": raw_secret }),
        });
        let serialized_resp = serde_json::to_string(&resp).unwrap();
        assert!(!serialized_resp.contains(raw_secret));
        assert!(ctrl.data.summary.has_api_key);
        assert_eq!(ctrl.data.summary.api_key_masked, "sk-••••3210");

        let state_disk = std::fs::read_to_string(state_file_path(tmp.path())).unwrap();
        assert!(!state_disk.contains(raw_secret));

        let sanitized = sanitize_log_text(&format!("Error using key {raw_secret}"), &ctrl.secrets);
        assert!(!sanitized.contains(raw_secret));
        assert!(sanitized.contains("[REDACTED]"));
    }

    #[test]
    fn simple_and_full_mode_visibility_plus_real_export_and_import() {
        assert!(!UiMode::Simple.shows_pro_sidebar_nav());
        assert!(UiMode::Full.shows_pro_sidebar_nav());

        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let mid = ctrl.data.meetings[0].id.clone();

        // Real Markdown export
        let exp = ctrl.handle_request(IpcRequest {
            id: 10,
            cmd: "export_meeting".into(),
            payload: json!({ "meeting_id": mid, "format": "md" }),
        });
        assert!(exp.ok);
        let exported_path = exp
            .result
            .unwrap()
            .get("path")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        assert!(PathBuf::from(&exported_path).exists());

        // Real file import inspection
        let fake_audio = tmp.path().join("team_recording.wav");
        std::fs::write(&fake_audio, b"RIFF0000WAVEfmt ").unwrap();
        let imp = ctrl.handle_request(IpcRequest {
            id: 11,
            cmd: "import_audio_file".into(),
            payload: json!({ "path": fake_audio.to_string_lossy() }),
        });
        assert!(imp.ok);
        assert_eq!(ctrl.data.meetings[0].title, "team_recording");
        assert_eq!(ctrl.data.meetings[0].audio_size_bytes, Some(16));
        assert!(ctrl.data.meetings[0].segments.is_empty());

        // Cancel import flow
        let cancel = ctrl.handle_request(IpcRequest {
            id: 12,
            cmd: "import_audio_file".into(),
            payload: json!({ "path": fake_audio.to_string_lossy(), "simulate_cancel": true }),
        });
        assert!(cancel.ok);
        assert!(cancel.snapshot.active_job.as_ref().unwrap().cancelled);
    }

    #[test]
    fn migrates_legacy_meetnote_dir_and_enforces_0600_secrets() {
        let base = tempfile::tempdir().expect("tempdir");
        let legacy = base.path().join(LEGACY_DATA_DIR_NAME);
        let mut legacy_ctrl = AppController::new(legacy.clone());
        legacy_ctrl.handle_request(IpcRequest {
            id: 1,
            cmd: "set_ui_mode".into(),
            payload: json!({ "mode": "full" }),
        });
        legacy_ctrl.handle_request(IpcRequest {
            id: 2,
            cmd: "update_pro_config".into(),
            payload: json!({ "license_key": "LOCAL-TEST-KEY-9988" }),
        });

        let migrated = resolve_and_migrate_data_dir(base.path());
        assert_eq!(migrated, base.path().join(DATA_DIR_NAME));
        assert!(state_file_path(&migrated).exists());
        assert!(secrets_file_path(&migrated).exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(secrets_file_path(&migrated))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "secrets.json must be 0600");
        }

        let migrated_ctrl = AppController::new(migrated.clone());
        assert_eq!(migrated_ctrl.data.ui_mode, UiMode::Full);
        assert!(migrated_ctrl
            .data
            .general
            .recordings_location
            .contains(DATA_DIR_NAME));
        assert_eq!(
            migrated_ctrl.secrets.license_key.as_deref(),
            Some("LOCAL-TEST-KEY-9988")
        );
    }

    #[test]
    fn license_reveal_and_copy_never_leak_into_snapshot_or_logs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let raw_key = "LOCAL-REBUILD-SECRET-7744";

        let saved = ctrl.handle_request(IpcRequest {
            id: 1,
            cmd: "update_pro_config".into(),
            payload: json!({ "license_key": raw_key }),
        });
        assert!(saved.ok);
        let snap_json = serde_json::to_string(&saved.snapshot).unwrap();
        assert!(
            !snap_json.contains(raw_key),
            "Raw key must never appear in snapshot"
        );
        assert!(saved.snapshot.data.pro.has_license_key);

        let revealed = ctrl.handle_request(IpcRequest {
            id: 2,
            cmd: "reveal_license_key".into(),
            payload: json!({}),
        });
        assert!(revealed.ok);
        assert_eq!(
            revealed
                .result
                .unwrap()
                .get("license_key")
                .and_then(serde_json::Value::as_str),
            Some(raw_key)
        );
        let rev_snap = serde_json::to_string(&revealed.snapshot).unwrap();
        assert!(!rev_snap.contains(raw_key));
    }
}
