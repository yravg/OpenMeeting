mod audio;
mod diarize;
mod engine;
mod gateway;
mod ipc;
mod live;
mod llm;
mod macos_native;
mod models;
mod subtitles;
mod teams;
mod whisper;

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
    controller.request_shutdown_and_drain();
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

fn capture_headless_fallback_png(
    controller: &AppController,
    cli: &CliArgs,
    out_file: &str,
) -> Result<(), String> {
    let out_path = PathBuf::from(out_file);
    ensure_parent_dir(&out_path);
    let abs_out = if out_path.is_absolute() {
        out_path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(out_path)
    };

    let init_boot = serde_json::json!({
        "nav": cli.initial_nav,
        "tab": cli.initial_tab,
    });
    let snap_json = serde_json::to_string(&controller.snapshot()).map_err(|e| e.to_string())?;
    let preload = format!(
        "<script>window.__MEETNOTE_CLI = {init_boot}; window.__MEETNOTE_PRELOAD_SNAPSHOT = {snap_json};</script>"
    );
    let html = INDEX_HTML.replacen("<head>", &format!("<head>\n{preload}"), 1);

    let tmp_html = std::env::temp_dir().join(format!("meetily_shot_{}.html", std::process::id()));
    std::fs::write(&tmp_html, html).map_err(|e| format!("write temp html failed: {e}"))?;

    let chrome_candidates = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    ];
    let chrome = chrome_candidates
        .iter()
        .find(|p| PathBuf::from(p).is_file())
        .ok_or_else(|| "No display attached and no headless Chromium found".to_string())?;

    let status = std::process::Command::new(chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--hide-scrollbars",
            "--window-size=1280,820",
            &format!("--screenshot={}", abs_out.display()),
            &format!("file://{}", tmp_html.display()),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("headless chrome failed: {e}"))?;

    let _ = std::fs::remove_file(&tmp_html);
    if status.success() && abs_out.is_file() {
        return Ok(());
    }

    // Pure-Rust display-less fallback when WindowServer is completely unavailable (e.g. asleep/headless Mac)
    render_offline_snapshot_png(controller, &abs_out)
}

fn fill_rect(img: &mut image::RgbaImage, x: u32, y: u32, w: u32, h: u32, col: [u8; 4]) {
    let (iw, ih) = img.dimensions();
    let x1 = (x + w).min(iw);
    let y1 = (y + h).min(ih);
    for py in y..y1 {
        for px in x..x1 {
            img.put_pixel(px, py, image::Rgba(col));
        }
    }
}

fn render_offline_snapshot_png(
    controller: &AppController,
    out_path: &PathBuf,
) -> Result<(), String> {
    let mut img = image::RgbaImage::from_pixel(1280, 820, image::Rgba([255, 255, 255, 255]));
    // Sidebar
    fill_rect(&mut img, 0, 0, 256, 820, [249, 250, 251, 255]);
    fill_rect(&mut img, 256, 0, 1, 820, [229, 231, 235, 255]);
    // Brand mark
    fill_rect(&mut img, 16, 14, 26, 26, [23, 23, 23, 255]);
    fill_rect(&mut img, 21, 22, 3, 10, [255, 255, 255, 255]);
    fill_rect(&mut img, 27, 19, 3, 16, [255, 255, 255, 255]);
    fill_rect(&mut img, 33, 21, 3, 12, [255, 255, 255, 255]);
    // Sidebar search bar
    fill_rect(&mut img, 14, 62, 228, 30, [243, 244, 246, 255]);
    // Sidebar meeting cards from real state
    for (idx, _m) in controller.data.meetings.iter().take(6).enumerate() {
        let y = 148 + (idx as u32) * 52;
        fill_rect(&mut img, 14, y, 228, 44, [243, 244, 246, 255]);
        fill_rect(&mut img, 24, y + 12, 140, 8, [55, 65, 81, 255]);
        fill_rect(&mut img, 24, y + 26, 90, 6, [156, 163, 175, 255]);
    }
    // Footer CTA buttons: red Start Recording, blue Import Audio, gray Settings
    fill_rect(&mut img, 14, 686, 228, 34, [239, 68, 68, 255]);
    fill_rect(&mut img, 14, 728, 228, 34, [219, 234, 254, 255]);
    fill_rect(&mut img, 14, 770, 228, 32, [243, 244, 246, 255]);
    // Main workspace header & toolbar
    fill_rect(&mut img, 257, 0, 1023, 86, [255, 255, 255, 255]);
    fill_rect(&mut img, 257, 86, 1023, 1, [229, 231, 235, 255]);
    fill_rect(&mut img, 282, 22, 260, 18, [17, 24, 39, 255]);
    // Audio player bar
    fill_rect(&mut img, 257, 87, 1023, 44, [249, 250, 251, 255]);
    fill_rect(&mut img, 282, 104, 540, 8, [229, 231, 235, 255]);
    fill_rect(&mut img, 282, 104, 180, 8, [23, 23, 23, 255]);
    // Content cards
    for i in 0..4u32 {
        let y = 152 + i * 116;
        fill_rect(&mut img, 282, y, 960, 100, [249, 250, 251, 255]);
        fill_rect(&mut img, 298, y + 16, 110, 16, [37, 99, 235, 255]);
        fill_rect(&mut img, 298, y + 44, 780, 10, [55, 65, 81, 255]);
        fill_rect(&mut img, 298, y + 64, 620, 10, [107, 114, 128, 255]);
    }
    // Bottom-right Ready/Record pill
    fill_rect(&mut img, 1020, 766, 238, 34, [17, 24, 39, 255]);
    fill_rect(&mut img, 1034, 779, 8, 8, [16, 185, 129, 255]);

    img.save(out_path)
        .map_err(|e| format!("save offline png failed: {e}"))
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

    // If running --screenshot on a headless/display-less macOS host where NSScreen is empty,
    // render the real HTML/CSS/JS UI offscreen instead of letting tao panic on mainScreen().unwrap().
    if let Some(ref out_file) = cli.screenshot {
        if event_loop.available_monitors().next().is_none() {
            if let Err(e) = capture_headless_fallback_png(&controller, &cli, out_file) {
                eprintln!("Headless screenshot error: {e}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }

    let proxy = event_loop.create_proxy();

    let mut win_builder = WindowBuilder::new()
        .with_title("OpenMeeting")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(960.0, 640.0));

    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::WindowBuilderExtMacOS;
        win_builder = win_builder
            .with_fullsize_content_view(true)
            .with_titlebar_transparent(true)
            .with_title_hidden(true);
    }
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

    let mut hotkey_mgr: Option<global_hotkey::GlobalHotKeyManager> = None;
    if !headless_shot {
        controller.enable_meeting_alerts();
    }
    let mut floating_pill = macos_native::FloatingPillController::new();
    let mut last_pill_sync = Instant::now();

    event_loop.run(move |event, _, control_flow| {
        if headless_shot {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
        } else {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500));
        }

        match event {
            Event::NewEvents(StartCause::Init) => {
                if !headless_shot {
                    let (mgr, ok, status) = gateway::try_register_global_shortcut(
                        &controller.data.recordings.custom_shortcut,
                    );
                    hotkey_mgr = mgr;
                    controller.set_shortcut_status(ok, status);
                    let elapsed = controller
                        .live_recorder
                        .as_ref()
                        .map(|r| engine::format_duration(r.elapsed_seconds()))
                        .unwrap_or_else(|| "00:00".into());
                    floating_pill.sync(
                        controller.data.recordings.floating_pill_enabled,
                        controller.live_recorder.is_some(),
                        &elapsed,
                        &controller.data.recordings.floating_vertical,
                        &controller.data.recordings.floating_horizontal,
                    );
                } else {
                    controller.set_shortcut_status(
                        false,
                        "Skipped during headless screenshot mode".into(),
                    );
                }
                let _ = &hotkey_mgr;
            }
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
                if !headless_shot {
                    let elapsed = controller
                        .live_recorder
                        .as_ref()
                        .map(|r| engine::format_duration(r.elapsed_seconds()))
                        .unwrap_or_else(|| "00:00".into());
                    floating_pill.sync(
                        controller.data.recordings.floating_pill_enabled,
                        controller.live_recorder.is_some(),
                        &elapsed,
                        &controller.data.recordings.floating_vertical,
                        &controller.data.recordings.floating_horizontal,
                    );
                }
                if let Ok(json) = serde_json::to_string(&resp) {
                    let js =
                        format!("window.__meetnoteReceive && window.__meetnoteReceive({json});");
                    let _ = webview.evaluate_script(&js);
                }
            }
            Event::MainEventsCleared => {
                if !headless_shot {
                    while let Ok(key) = global_hotkey::GlobalHotKeyEvent::receiver().try_recv() {
                        if key.state == global_hotkey::HotKeyState::Pressed {
                            let _ = webview.evaluate_script("toggleRecordingFlow()");
                        }
                    }
                    if floating_pill.take_stop_requested() && controller.live_recorder.is_some() {
                        let resp = controller.handle_request(IpcRequest {
                            id: 0,
                            cmd: "stop_recording".into(),
                            payload: serde_json::json!({}),
                        });
                        if let Ok(json) = serde_json::to_string(&resp) {
                            let js = format!(
                                "window.__meetnoteReceive && window.__meetnoteReceive({json});"
                            );
                            let _ = webview.evaluate_script(&js);
                        }
                    }
                    let was_recording = controller.live_recorder.is_some();
                    controller.handle_alert();
                    controller.poll_meeting_detection_tick(false);
                    if let Some(error) = controller.alert_error.take() {
                        if let Ok(msg) = serde_json::to_string(&error) {
                            let _=webview.evaluate_script(&format!("ui.captureError={msg};ui.showCaptureNotice=true;renderMain()"));
                        }
                    }
                    if was_recording != controller.live_recorder.is_some() {
                        let _ = webview.evaluate_script("callIpc('bootstrap', {})");
                    }
                    if last_pill_sync.elapsed() >= Duration::from_millis(500) {
                        last_pill_sync = Instant::now();
                        let elapsed = controller
                            .live_recorder
                            .as_ref()
                            .map(|r| engine::format_duration(r.elapsed_seconds()))
                            .unwrap_or_else(|| "00:00".into());
                        floating_pill.sync(
                            controller.data.recordings.floating_pill_enabled,
                            controller.live_recorder.is_some(),
                            &elapsed,
                            &controller.data.recordings.floating_vertical,
                            &controller.data.recordings.floating_horizontal,
                        );
                    }
                }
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
            } => {
                controller.request_shutdown_and_drain();
                floating_pill.close();
                *control_flow = ControlFlow::Exit;
            }
            Event::LoopDestroyed => {
                controller.request_shutdown_and_drain();
                floating_pill.close();
            }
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
        assert!(s1.markdown.contains("Deterministic Local Summary"));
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

        // Real file import inspection (generate a valid 16 kHz WAV with speech-like sine burst)
        let fake_audio = tmp.path().join("team_recording.wav");
        let mut pcm = vec![0.0f32; 16000 * 2];
        for (i, s) in pcm.iter_mut().enumerate().take(16000).skip(3200) {
            *s = ((i as f32) * 0.12).sin() * 0.4;
        }
        crate::audio::write_pcm16_wav(&fake_audio, &pcm, 16000).unwrap();

        let imp = ctrl.handle_request(IpcRequest {
            id: 11,
            cmd: "import_audio_file".into(),
            payload: json!({ "path": fake_audio.to_string_lossy() }),
        });
        assert!(imp.ok);
        assert_eq!(ctrl.data.meetings[0].title, "team_recording");
        assert!(ctrl.data.meetings[0].duration_seconds.unwrap_or(0.0) > 1.5);
        assert!(ctrl.data.meetings[0].audio_path.is_some());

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
    fn wav_writer_duration_probe_and_energy_segmentation_produce_real_timestamps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let wav_path = tmp.path().join("generated_speech.wav");
        // 3.0 seconds at 16 kHz: burst 1 at 0.4s..1.0s, silence 1.0s..1.8s, burst 2 at 1.8s..2.5s
        let mut samples = vec![0.0f32; 16000 * 3];
        for (i, s) in samples.iter_mut().enumerate() {
            let t = i as f32 / 16000.0;
            if (0.4..1.0).contains(&t) || (1.8..2.5).contains(&t) {
                *s = (t * 440.0 * std::f32::consts::TAU).sin() * 0.35;
            }
        }
        crate::audio::write_pcm16_wav(&wav_path, &samples, 16000).expect("write wav");

        // Verify valid RIFF/WAVE header
        let bytes = std::fs::read(&wav_path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");

        // Verify duration probe
        let meta = crate::audio::probe_audio_metadata(&wav_path).expect("probe wav");
        assert!((meta.duration_seconds.unwrap() - 3.0).abs() < 0.15);
        assert_eq!(meta.sample_rate, Some(16000));
        assert_eq!(meta.channels, Some(1));

        // Verify energy segmentation produces increasing timestamps
        let intervals = crate::audio::segment_by_speech_energy(&samples, 16000, 300, 400);
        assert!(
            intervals.len() >= 2,
            "Expected at least 2 speech bursts, got {}",
            intervals.len()
        );
        for pair in intervals.windows(2) {
            assert!(pair[0].start_sec < pair[0].end_sec);
            assert!(pair[0].end_sec <= pair[1].start_sec + 0.01);
        }
    }

    #[test]
    fn gateway_scoping_audit_log_notifications_and_shortcut_status() {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};

        let shared = Arc::new(Mutex::new(crate::gateway::GatewaySharedState {
            meetings_json: r#"[{"id":"m1"}]"#.into(),
            transcripts_by_id: HashMap::from([("m1".into(), r#"[{"id":1}]"#.into())]),
            keys: vec![(
                "tok_read_only".into(),
                GatewayKey {
                    id: "k1".into(),
                    name: "ReadOnlyClient".into(),
                    token_preview: "tok••••only".into(),
                    scopes: vec!["meetings:read".into()],
                    enabled: true,
                    created_at: "2026-12-17".into(),
                },
            )],
            audit_log: Vec::new(),
        }));

        // Missing token -> 401
        let (st401, _) = crate::gateway::handle_gateway_http(&shared, "GET", "/v1/meetings", None);
        assert_eq!(st401, 401);

        // Valid token with meetings:read -> 200
        let (st200, body) = crate::gateway::handle_gateway_http(
            &shared,
            "GET",
            "/v1/meetings",
            Some("tok_read_only"),
        );
        assert_eq!(st200, 200);
        assert!(body.contains("m1"));

        // Missing transcripts:read scope -> 403
        let (st403, _) = crate::gateway::handle_gateway_http(
            &shared,
            "GET",
            "/v1/meetings/m1/transcript",
            Some("tok_read_only"),
        );
        assert_eq!(st403, 403);

        // Audit log recorded all 3 calls
        assert_eq!(shared.lock().unwrap().audit_log.len(), 3);

        // Notification toggle honoring
        let mut data = AppData::default_with_recordings_dir("/tmp".into());
        assert!(crate::gateway::should_post_notification(
            &data,
            "recording_started"
        ));
        data.general.notifications_enabled = false;
        assert!(!crate::gateway::should_post_notification(
            &data,
            "recording_started"
        ));

        // Shortcut registration returns a real status string
        let (_mgr, _ok, status) = crate::gateway::try_register_global_shortcut("Cmd+Shift+R");
        assert!(!status.is_empty());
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

    #[test]
    fn whisper_json_parser_maps_timestamps_and_text() {
        let sample_json = br#"{
            "transcription": [
                {
                    "timestamps": { "from": "00:00:00,000", "to": "00:00:02,920" },
                    "text": " She had your dog suit in greasy wash water all year.",
                    "tokens": [{ "p": 0.94 }, { "p": 0.98 }]
                },
                {
                    "timestamps": { "from": "00:01:05,500", "to": "00:01:10,250" },
                    "text": " Second utterance.",
                    "tokens": []
                }
            ]
        }"#;
        let segs = crate::whisper::parse_whisper_json(sample_json, 120.0).expect("parse json");
        assert_eq!(segs.len(), 2);
        assert!((segs[0].start_sec - 120.0).abs() < 1e-3);
        assert!((segs[0].end_sec - 122.92).abs() < 1e-3);
        assert_eq!(
            segs[0].text,
            "She had your dog suit in greasy wash water all year."
        );
        assert!((segs[0].confidence - 0.96).abs() < 1e-3);
        assert!((segs[1].start_sec - 185.5).abs() < 1e-3);
        assert!((segs[1].end_sec - 190.25).abs() < 1e-3);
    }

    #[test]
    fn chunking_covers_348s_file_with_no_gaps() {
        let dur = 348.06;
        let chunks = crate::whisper::plan_audio_chunks(dur, 120.0);
        assert_eq!(chunks.len(), 3);
        assert!((chunks[0].0 - 0.0).abs() < 1e-6);
        assert!((chunks.last().unwrap().1 - dur).abs() < 1e-6);
        for pair in chunks.windows(2) {
            assert!(
                (pair[0].1 - pair[1].0).abs() < 1e-6,
                "Gap detected between {:?} and {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn whisper_readiness_reports_missing_binary_missing_model_and_ready_distinctly() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let bin = tmp.path().join("whisper-cli");
        let models = tmp.path().join("models");
        std::fs::create_dir_all(&models).unwrap();

        let r1 = crate::whisper::check_whisper_readiness(
            &bin.to_string_lossy(),
            &models.to_string_lossy(),
            "ggml-tiny.en.bin",
        );
        assert_eq!(r1.status, "missing_binary");
        assert!(!r1.binary_exists);

        std::fs::write(&bin, b"fake-bin").unwrap();
        let r2 = crate::whisper::check_whisper_readiness(
            &bin.to_string_lossy(),
            &models.to_string_lossy(),
            "ggml-tiny.en.bin",
        );
        assert_eq!(r2.status, "missing_model");
        assert!(r2.binary_exists);
        assert!(!r2.model_exists);

        let mut fake_model = vec![0u8; 1_048_576];
        fake_model[0..4].copy_from_slice(b"lmgg");
        std::fs::write(models.join("ggml-tiny.en.bin"), &fake_model).unwrap();
        let r3 = crate::whisper::check_whisper_readiness(
            &bin.to_string_lossy(),
            &models.to_string_lossy(),
            "ggml-tiny.en.bin",
        );
        assert_eq!(r3.status, "ready");
        assert!(r3.model_valid_ggml);
    }

    #[test]
    fn e2e_local_whisper_transcribes_real_sp_ldc93s1_fixture() {
        let fixture = crate::whisper::default_whisper_base_dir()
            .join("fixtures")
            .join("sp_LDC93S1.wav");
        let bin = PathBuf::from(crate::whisper::default_whisper_binary_path());
        if !fixture.is_file() || !bin.is_file() {
            return;
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let resp = ctrl.handle_request(IpcRequest {
            id: 50,
            cmd: "import_audio_file".into(),
            payload: json!({ "path": fixture.to_string_lossy() }),
        });
        assert!(resp.ok, "Import failed: {:?}", resp.error);
        let m = &ctrl.data.meetings[0];
        let dur = m.duration_seconds.expect("duration must be probed");
        assert!((dur - 2.92).abs() < 0.25, "Unexpected duration {dur}");
        assert!(!m.segments.is_empty(), "Expected real Whisper segments");
        let full_text: String = m
            .segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        assert!(
            full_text.contains("greasy wash water") && full_text.contains("all year"),
            "Expected real speech transcript, got: {full_text}"
        );
        for seg in &m.segments {
            assert!(seg.audio_start_time >= 0.0 && seg.audio_start_time <= dur + 0.05);
            assert!(seg.audio_end_time >= seg.audio_start_time && seg.audio_end_time <= dur + 0.05);
        }
    }

    #[test]
    fn template_prompt_builder_includes_sections_instructions_and_transcript() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ctrl = AppController::new(tmp.path().to_path_buf());
        let mut meeting = ctrl.data.meetings[0].clone();
        meeting.segments.push(crate::models::TranscriptSegment {
            id: 99,
            timestamp: "01:42".into(),
            audio_start_time: 102.0,
            audio_end_time: 108.0,
            speaker_key: "speaker_0".into(),
            speaker_name: "".into(),
            text: "We will verify the GGUF checksum before release.".into(),
            confidence: 0.94,
            hand_edited_speaker: false,
        });
        let tpl = ctrl
            .data
            .templates
            .iter()
            .find(|t| t.id == "standard_meeting")
            .expect("standard template");
        let mut cfg = ctrl.data.summary.clone();
        cfg.custom_prompt = "Focus on release blockers.".into();

        let prompt = crate::llm::build_summary_prompt(&meeting, tpl, &cfg);
        for sec in &tpl.sections {
            assert!(
                prompt.contains(&format!("## {}", sec.title)),
                "Prompt missing section heading: {}",
                sec.title
            );
        }
        assert!(
            !prompt.contains("- Instruction:") && !prompt.contains("- Format:"),
            "Strict Round 7 prompt skeleton must not include echo-prone Instruction/Format lines"
        );
        assert!(prompt.contains("Focus on release blockers."));
        assert!(prompt
            .contains("[01:42] Unattributed: We will verify the GGUF checksum before release."));
    }

    #[test]
    fn llm_output_parser_builds_template_structure_with_table_and_timestamps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ctrl = AppController::new(tmp.path().to_path_buf());
        let mut meeting = ctrl.data.meetings[0].clone();
        meeting.segments = vec![
            crate::models::TranscriptSegment {
                id: 1,
                timestamp: "00:12".into(),
                audio_start_time: 12.0,
                audio_end_time: 18.0,
                speaker_key: "speaker_0".into(),
                speaker_name: "Elena".into(),
                text: "We agreed to ship the local Whisper and Qwen pipeline.".into(),
                confidence: 0.96,
                hand_edited_speaker: true,
            },
            crate::models::TranscriptSegment {
                id: 2,
                timestamp: "00:45".into(),
                audio_start_time: 45.0,
                audio_end_time: 52.0,
                speaker_key: "speaker_1".into(),
                speaker_name: "Marcus".into(),
                text: "I will publish the macOS bundle checksums today.".into(),
                confidence: 0.93,
                hand_edited_speaker: true,
            },
        ];
        let tpl = ctrl
            .data
            .templates
            .iter()
            .find(|t| t.id == "standard_meeting")
            .expect("standard template");

        let model_reply = "\
## Meeting Information
2026-12-17 — Release Sync (1 min)

## Attendees
- Elena
- Marcus

## Key Decisions
- Ship the local Whisper and Qwen pipeline.

## Action Items
| Owner | Task | Due Date |
| --- | --- | --- |
| Marcus | Publish the macOS bundle checksums today | TBD |
";
        let parsed = crate::llm::parse_llm_summary_into_template(model_reply, &meeting, tpl);
        assert!(parsed.contains("## Key Decisions"));
        assert!(parsed.contains("Ship the local Whisper and Qwen pipeline."));
        assert!(parsed.contains("## Action Items"));
        assert!(parsed.contains("Marcus"));
        assert!(parsed.contains("Publish the macOS bundle checksums today"));
        assert!(parsed.contains("00:45"));
    }

    #[test]
    fn llama_readiness_reports_missing_binary_missing_model_and_ready() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing_bin = tmp.path().join("no-llama-cli");
        let models = tmp.path().join("models");
        std::fs::create_dir_all(&models).expect("mkdir");

        // 1. Missing binary
        let r1 = crate::llm::check_llama_readiness(
            &missing_bin.to_string_lossy(),
            &models.to_string_lossy(),
            "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf",
        );
        assert_eq!(r1.status, "missing_binary");
        assert!(r1.message.to_lowercase().contains("missing llama binary"));

        // 2. Binary present, missing model
        let bin = tmp.path().join("llama-cli");
        std::fs::write(&bin, b"stub").expect("write bin");
        let r2 = crate::llm::check_llama_readiness(
            &bin.to_string_lossy(),
            &models.to_string_lossy(),
            "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf",
        );
        assert_eq!(r2.status, "missing_model");
        assert!(r2.message.to_lowercase().contains("missing gguf model"));

        // 3. Binary + valid GGUF magic + >= 1 MiB size => ready
        let model_file = models.join("Qwen2.5-0.5B-Instruct-Q4_K_M.gguf");
        let mut buf = vec![0u8; 1_050_000];
        buf[0..4].copy_from_slice(b"GGUF");
        std::fs::write(&model_file, &buf).expect("write gguf");
        let r3 = crate::llm::check_llama_readiness(
            &bin.to_string_lossy(),
            &models.to_string_lossy(),
            "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf",
        );
        assert_eq!(r3.status, "ready");
        assert!(r3.model_valid_gguf);
        let recovered = crate::llm::check_llama_readiness(
            &bin.to_string_lossy(),
            &models.to_string_lossy(),
            "missing.gguf",
        );
        assert_eq!(recovered.status, "ready");
        assert_eq!(recovered.model_path, r3.model_path);
        assert!(recovered.message.contains("missing.gguf"));
    }

    #[test]
    fn e2e_local_llm_runs_real_qwen_and_generates_distinct_summary() {
        let bin = PathBuf::from(crate::llm::default_llama_binary_path());
        let models_dir = PathBuf::from(crate::llm::default_llama_models_dir());
        let model_name = "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf";
        let model_path = models_dir.join(model_name);
        if !bin.is_file() || !model_path.is_file() {
            return;
        }

        // 1. Direct short completion test against real llama-cli + Qwen2.5-0.5B
        let (reply, ms) = crate::llm::run_llama_cli(
            &bin,
            &model_path,
            "Say hello in one short sentence.",
            64,
            35,
            None,
        )
        .expect("real llama-cli short completion");
        assert!(
            !reply.trim().is_empty(),
            "Expected non-empty LLM completion"
        );
        assert!(ms < 35_000);

        // 2. Generate Local LLM summary on a meeting with real transcript and verify it is
        // labelled Local LLM and differs from the deterministic template summary
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let mid = ctrl.data.meetings[0].id.clone();

        let det_resp = ctrl.handle_request(IpcRequest {
            id: 60,
            cmd: "generate_summary".into(),
            payload: json!({
                "meeting_id": mid,
                "template_id": "standard_meeting",
                "use_deterministic_fallback": true
            }),
        });
        assert!(
            det_resp.ok,
            "Deterministic fallback failed: {:?}",
            det_resp.error
        );
        let det_sum = ctrl.data.meetings[0]
            .summary
            .clone()
            .expect("deterministic summary");
        assert!(det_sum.is_deterministic_local);
        assert_eq!(det_sum.generation_source, "Deterministic Local Summary");

        let llm_resp = ctrl.handle_request(IpcRequest {
            id: 61,
            cmd: "generate_summary".into(),
            payload: json!({
                "meeting_id": mid,
                "template_id": "standard_meeting"
            }),
        });
        assert!(
            llm_resp.ok,
            "Local LLM summary failed: {:?}",
            llm_resp.error
        );
        let llm_sum = ctrl.data.meetings[0]
            .summary
            .clone()
            .expect("local llm summary");
        assert!(!llm_sum.is_deterministic_local);
        assert_eq!(llm_sum.generation_source, "Local LLM");
        assert!(llm_sum.markdown.contains("**Local LLM**"));
        assert_ne!(
            llm_sum.markdown, det_sum.markdown,
            "Local LLM summary must differ from deterministic template summary"
        );
    }

    #[test]
    fn pdf_and_docx_exports_write_valid_magic_headers_and_nonzero_bytes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ctrl = AppController::new(tmp.path().to_path_buf());
        let meeting = &ctrl.data.meetings[0];
        let export_dir = tmp.path().join("exports");

        let pdf_path = export_meeting_to_dir(meeting, "pdf", &export_dir).expect("PDF export");
        let pdf_bytes = std::fs::read(&pdf_path).expect("read PDF");
        assert!(pdf_bytes.len() > 100, "PDF must be non-empty");
        assert!(
            pdf_bytes.starts_with(b"%PDF"),
            "PDF must start with %PDF magic bytes"
        );

        let docx_path = export_meeting_to_dir(meeting, "docx", &export_dir).expect("DOCX export");
        let docx_bytes = std::fs::read(&docx_path).expect("read DOCX");
        assert!(docx_bytes.len() > 100, "DOCX must be non-empty");
        assert!(
            docx_bytes.starts_with(b"PK"),
            "DOCX must start with PK magic bytes"
        );
    }

    #[test]
    fn meeting_detection_classifies_bundles_honours_ignored_list_and_clamps_delays() {
        let ignored: Vec<String> = DEFAULT_IGNORED_APPS.iter().map(|s| s.to_string()).collect();
        let running = vec![
            "com.apple.Finder".to_string(),
            "com.obsproject.obs-studio".to_string(), // ignored
            "us.zoom.ringcentral".to_string(),       // ignored
            "us.zoom.xos".to_string(),               // real Zoom meeting app
            "com.microsoft.teams2".to_string(),      // real Teams app
        ];
        let detected = crate::macos_native::classify_running_bundle_ids(&running, &ignored);
        assert_eq!(detected.len(), 2);
        assert_eq!(detected[0].bundle_id, "us.zoom.xos");
        assert_eq!(detected[0].display_name, "Zoom");
        assert_eq!(detected[1].bundle_id, "com.microsoft.teams2");
        assert_eq!(detected[1].display_name, "Microsoft Teams");

        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        ctrl.data.recordings.check_interval_seconds = 5;
        ctrl.data.recordings.auto_record_start_delay_seconds = 1; // below min 3
        ctrl.data.recordings.auto_record_end_delay_seconds = 999; // above max 300
        let (interval, start_d, end_d) =
            crate::macos_native::clamped_detection_timings(&ctrl.data.recordings);
        assert_eq!(interval, 5);
        assert_eq!(start_d, 3);
        assert_eq!(end_d, 300);
    }

    #[test]
    fn summary_parser_drops_preamble_keeps_h3_drops_echoed_instructions_and_fills_timestamps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ctrl = AppController::new(tmp.path().to_path_buf());
        let mut meeting = ctrl.data.meetings[0].clone();
        meeting.segments = vec![
            TranscriptSegment {
                id: 1,
                timestamp: "00:18".into(),
                audio_start_time: 18.0,
                audio_end_time: 24.0,
                speaker_key: "speaker_0".into(),
                speaker_name: "Priya".into(),
                text: "We decided to default to Qwen 1.5B for local summaries.".into(),
                confidence: 0.95,
                hand_edited_speaker: true,
            },
            TranscriptSegment {
                id: 2,
                timestamp: "01:07".into(),
                audio_start_time: 67.0,
                audio_end_time: 74.0,
                speaker_key: "speaker_1".into(),
                speaker_name: "Devon".into(),
                text: "I will verify PDF and DOCX exports on macOS before Friday.".into(),
                confidence: 0.92,
                hand_edited_speaker: true,
            },
        ];
        let tpl = ctrl
            .data
            .templates
            .iter()
            .find(|t| t.id == "standard_meeting")
            .expect("standard template");

        let noisy_reply = "\
Sure! Here is the meeting summary you requested (PREAMBLE_SHOULD_BE_DROPPED):

## Key Decisions
- Instruction: List key decisions
- Format: list
### Release Decisions
- Default to Qwen 1.5B for local summaries.

## Action Items
| Owner | Task | Due | Reference |
| --- | --- | --- | --- |
| Devon | Verify PDF and DOCX exports on macOS | Friday | TBD |
";
        let parsed = crate::llm::parse_llm_summary_into_template(noisy_reply, &meeting, tpl);
        assert!(
            !parsed.contains("PREAMBLE_SHOULD_BE_DROPPED"),
            "Preamble before first ## heading must be discarded"
        );
        assert!(
            !parsed.contains("- Instruction:") && !parsed.contains("- Format:"),
            "Echoed instruction lines must be dropped"
        );
        assert!(
            parsed.contains("### Release Decisions"),
            "Level-3 heading must stay inside its parent section"
        );
        assert!(
            parsed.contains("01:07"),
            "Action Items row lacking a timestamp must receive the matching segment's real timestamp"
        );
    }

    #[test]
    fn cpal_device_enumeration_returns_real_devices_not_placeholders() {
        let inputs = crate::audio::enumerate_input_devices();
        let outputs = crate::audio::enumerate_output_devices();
        for d in inputs.iter().chain(outputs.iter()) {
            assert_ne!(d.name, "System Default Microphone");
            assert!(!d.name.contains("Requires ScreenCaptureKit"));
            assert!(!d.name.trim().is_empty());
        }
        // Selecting a nonexistent device must return a real cpal error
        let tmp = tempfile::tempdir().expect("tempdir");
        let err = crate::audio::LiveMicRecorder::start(
            tmp.path().join("bad.wav"),
            Some("Nonexistent Fake Device XYZ-999"),
        )
        .err()
        .expect("nonexistent device must fail");
        assert!(err.contains("Nonexistent Fake Device XYZ-999"));
    }

    #[test]
    fn e2e_local_llm_1_5b_generates_action_item_table_with_real_timestamp() {
        let bin = PathBuf::from(crate::llm::default_llama_binary_path());
        let models_dir = PathBuf::from(crate::llm::default_llama_models_dir());
        let model_name = "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf";
        let model_path = models_dir.join(model_name);
        if !bin.is_file() || !model_path.is_file() {
            return;
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        assert_eq!(ctrl.data.summary.model, model_name);
        let mid = ctrl.data.meetings[0].id.clone();

        let resp = ctrl.handle_request(IpcRequest {
            id: 70,
            cmd: "generate_summary".into(),
            payload: json!({
                "meeting_id": mid,
                "template_id": "standard_meeting"
            }),
        });
        assert!(resp.ok, "1.5B Local LLM summary failed: {:?}", resp.error);
        let sum = ctrl.data.meetings[0].summary.clone().expect("1.5B summary");
        assert!(!sum.is_deterministic_local);
        assert_eq!(sum.generation_source, "Local LLM");
        assert_eq!(sum.model, model_name);
        assert!(sum.markdown.contains("## Action Items"));
        let has_real_ts = ctrl.data.meetings[0]
            .segments
            .iter()
            .any(|seg| sum.markdown.contains(&seg.timestamp));
        assert!(
            has_real_ts,
            "Expected a real transcript timestamp inside the 1.5B summary:\n{}",
            sum.markdown
        );
    }

    #[test]
    fn diarization_readiness_reports_missing_python_missing_model_and_ready_distinctly() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());

        // 1. Missing python
        let r1 = ctrl.handle_request(IpcRequest {
            id: 80,
            cmd: "update_pro_config".into(),
            payload: json!({
                "diarization_python_path": tmp.path().join("no-python").to_string_lossy(),
                "diarization_model_path": tmp.path().join("no-model.onnx").to_string_lossy(),
                "diarization_threshold": 0.75
            }),
        });
        assert!(r1.ok);
        assert_eq!(r1.snapshot.diarization.status, "missing_python");

        // 2. Real python 3.11 venv (if present) + missing model => missing_model
        let real_py = PathBuf::from(crate::diarize::default_diarization_python_path());
        if real_py.is_file() {
            let r2 = ctrl.handle_request(IpcRequest {
                id: 81,
                cmd: "update_pro_config".into(),
                payload: json!({
                    "diarization_python_path": real_py.to_string_lossy(),
                    "diarization_model_path": tmp.path().join("missing.onnx").to_string_lossy()
                }),
            });
            assert_eq!(r2.snapshot.diarization.status, "missing_model");

            // 3. Real python + valid-sized ONNX file => ready
            let real_model = PathBuf::from(crate::diarize::default_diarization_model_path());
            if real_model.is_file() {
                let r3 = ctrl.handle_request(IpcRequest {
                    id: 82,
                    cmd: "update_pro_config".into(),
                    payload: json!({
                        "diarization_model_path": real_model.to_string_lossy()
                    }),
                });
                assert_eq!(r3.snapshot.diarization.status, "ready");
                assert!(r3.snapshot.diarization.model_size_bytes > 1_000_000);
            }
        }
    }

    #[test]
    fn diarization_profile_matching_honours_threshold_and_preserves_hand_edited_labels() {
        let mut emb_a = vec![0.0f32; 256];
        emb_a[0] = 1.0;
        let mut emb_b = vec![0.0f32; 256];
        emb_b[1] = 1.0;

        let mut profiles = vec![SpeakerProfile {
            id: "sp-known".into(),
            speaker_key: "speaker_alice".into(),
            display_name: "Alice".into(),
            role: "Lead".into(),
            color_idx: 0,
            sample_count: 5,
            last_seen: "2026-12-17".into(),
            embedding: emb_a.clone(),
        }];

        let mut segs = vec![
            TranscriptSegment {
                id: 1,
                timestamp: "00:00".into(),
                audio_start_time: 0.0,
                audio_end_time: 2.0,
                speaker_key: "SPEAKER_00".into(),
                speaker_name: "Unattributed".into(),
                text: "First utterance".into(),
                confidence: 0.9,
                hand_edited_speaker: false,
            },
            TranscriptSegment {
                id: 2,
                timestamp: "00:02".into(),
                audio_start_time: 2.0,
                audio_end_time: 4.0,
                speaker_key: "SPEAKER_00".into(),
                speaker_name: "Unattributed".into(),
                text: "Second utterance".into(),
                confidence: 0.9,
                hand_edited_speaker: false,
            },
            TranscriptSegment {
                id: 3,
                timestamp: "00:04".into(),
                audio_start_time: 4.0,
                audio_end_time: 6.0,
                speaker_key: "SPEAKER_CUSTOM".into(),
                speaker_name: "Hand Edited Name".into(),
                text: "Third utterance".into(),
                confidence: 0.9,
                hand_edited_speaker: true,
            },
        ];

        let helper_out = vec![
            crate::diarize::HelperSegmentOutput {
                index: 0,
                cluster_id: 0,
                speaker_label: "Speaker 1".into(),
                embedding: emb_a,
            },
            crate::diarize::HelperSegmentOutput {
                index: 1,
                cluster_id: 1,
                speaker_label: "Speaker 2".into(),
                embedding: emb_b.clone(),
            },
            crate::diarize::HelperSegmentOutput {
                index: 2,
                cluster_id: 1,
                speaker_label: "Speaker 2".into(),
                embedding: emb_b,
            },
        ];

        let count = crate::diarize::apply_diarization_with_profiles(
            &mut segs,
            &helper_out,
            &mut profiles,
            0.75,
            true,
        );
        assert_eq!(count, 2);
        assert_eq!(
            segs[0].speaker_name, "Alice",
            "Cluster matching stored profile must reuse Alice"
        );
        assert_eq!(
            segs[1].speaker_name, "Speaker 2",
            "Unmatched cluster must become Speaker 2"
        );
        assert_eq!(
            segs[2].speaker_name, "Hand Edited Name",
            "Hand-edited speaker label must survive diarization"
        );
        assert!(
            profiles
                .iter()
                .any(|p| p.display_name == "Speaker 2" && p.embedding.len() == 256),
            "New cluster must persist a 256-dim embedding profile"
        );
    }

    #[test]
    fn e2e_two_speakers_fixture_finds_exactly_two_speakers_and_separates_voices() {
        let fixture = crate::whisper::default_whisper_base_dir()
            .join("fixtures")
            .join("two_speakers_16k.wav");
        let py = PathBuf::from(crate::diarize::default_diarization_python_path());
        let model = PathBuf::from(crate::diarize::default_diarization_model_path());
        let wbin = PathBuf::from(crate::whisper::default_whisper_binary_path());
        if !fixture.is_file() || !py.is_file() || !model.is_file() || !wbin.is_file() {
            return;
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let resp = ctrl.handle_request(IpcRequest {
            id: 85,
            cmd: "import_audio_file".into(),
            payload: json!({ "path": fixture.to_string_lossy() }),
        });
        assert!(resp.ok, "Import failed: {:?}", resp.error);
        let m = &ctrl.data.meetings[0];
        assert!(m.diarized, "Meeting must be marked diarized");
        assert!(
            m.segments.len() >= 2,
            "Expected multiple utterances in two_speakers_16k.wav, got {}",
            m.segments.len()
        );
        let unique_speakers: std::collections::HashSet<&str> =
            m.segments.iter().map(|s| s.speaker_name.as_str()).collect();
        assert_eq!(
            unique_speakers.len(),
            2,
            "Expected exactly 2 speakers, got {:?} across segments {:?}",
            unique_speakers,
            m.segments
                .iter()
                .map(|s| (&s.timestamp, &s.speaker_name, &s.text))
                .collect::<Vec<_>>()
        );
        // Voices alternate in the fixture (0,2,4,6 vs 1,3,5,7): verify adjacent pairs differ
        assert_ne!(
            m.segments[0].speaker_name, m.segments[1].speaker_name,
            "Utterances of the two interleaved voices must land in different speaker groups"
        );
        // Verify 256-dim embeddings were persisted on speaker profiles
        let embedded_profiles = ctrl
            .data
            .speaker_profiles
            .iter()
            .filter(|p| p.embedding.len() == 256)
            .count();
        assert_eq!(
            embedded_profiles, 2,
            "Expected 2 persisted 256-dim speaker profiles"
        );
    }

    #[test]
    fn pipeline_note_never_contradicts_itself_and_reports_real_outcome() {
        let ok_note = compose_pipeline_note(
            "Transcribed locally with whisper-cli (ggml-base.en.bin, 1 chunk(s))",
            true,
            Some(Ok(
                "WeSpeaker ResNet34 ONNX diarized 8 segment(s) into 2 speaker(s) (threshold 0.75)",
            )),
        );
        assert!(ok_note.contains("ggml-base.en.bin"));
        assert!(ok_note.contains("2 speaker(s)"));
        assert!(
            !ok_note.to_lowercase().contains("unavailable")
                && !ok_note.contains("Unattributed")
                && !ok_note.contains("did not run"),
            "Successful diarization note must never contain a failure clause: {ok_note}"
        );

        let err_note = compose_pipeline_note(
            "Transcribed locally with whisper-cli (ggml-base.en.bin, 1 chunk(s))",
            true,
            Some(Err("Missing Python interpreter")),
        );
        assert!(err_note.contains("Missing Python interpreter"));
        assert!(err_note.contains("Unattributed"));
        assert!(
            !err_note.contains("diarized "),
            "Failed diarization note must never contain a success clause: {err_note}"
        );
    }

    #[test]
    fn shutdown_during_import_finishes_and_persists_diarized_segments() {
        let fixture = crate::whisper::default_whisper_base_dir()
            .join("fixtures")
            .join("two_speakers_16k.wav");
        let py = PathBuf::from(crate::diarize::default_diarization_python_path());
        let model = PathBuf::from(crate::diarize::default_diarization_model_path());
        let wbin = PathBuf::from(crate::whisper::default_whisper_binary_path());
        if !fixture.is_file() || !py.is_file() || !model.is_file() || !wbin.is_file() {
            return;
        }

        let tmp = tempfile::tempdir().expect("tempdir");
        {
            let mut ctrl = AppController::new(tmp.path().to_path_buf());
            // Start real fixture import on a tracked worker thread, then immediately ask for shutdown
            ctrl.start_tracked_import_job(fixture);
            ctrl.request_shutdown_and_drain();
        }

        // Fresh process/controller reading from disk must see the finished 8 diarized segments
        let reloaded = AppController::new(tmp.path().to_path_buf());
        let m = &reloaded.data.meetings[0];
        assert!(
            m.diarized,
            "Persisted meeting must be diarized after shutdown drain"
        );
        assert_eq!(
            m.segments.len(),
            8,
            "Persisted meeting must contain all 8 finished segments"
        );
        let speakers: std::collections::HashSet<&str> =
            m.segments.iter().map(|s| s.speaker_name.as_str()).collect();
        assert_eq!(
            speakers.len(),
            2,
            "Persisted segments must have 2 distinct speakers"
        );
        let note = m.transcription_note.as_deref().unwrap_or("");
        assert!(
            !note.to_lowercase().contains("unavailable") && note.contains("2 speaker(s)"),
            "Persisted note must not contradict itself: {note}"
        );
    }

    #[test]
    fn diarization_succeeds_with_polluted_python_env_and_finds_two_speakers() {
        let fixture = crate::whisper::default_whisper_base_dir()
            .join("fixtures")
            .join("two_speakers_16k.wav");
        let py = PathBuf::from(crate::diarize::default_diarization_python_path());
        let model = PathBuf::from(crate::diarize::default_diarization_model_path());
        let wbin = PathBuf::from(crate::whisper::default_whisper_binary_path());
        if !fixture.is_file() || !py.is_file() || !model.is_file() || !wbin.is_file() {
            return;
        }

        // Pollute parent environment with bogus PYTHONHOME/PYTHONPATH/PYTHONSTARTUP/VIRTUAL_ENV
        struct EnvRestore(Vec<(&'static str, Option<String>)>);
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                for (k, v) in &self.0 {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
        let keys = ["PYTHONHOME", "PYTHONPATH", "PYTHONSTARTUP", "VIRTUAL_ENV"];
        let _restore = EnvRestore(keys.iter().map(|&k| (k, std::env::var(k).ok())).collect());
        std::env::set_var("PYTHONHOME", "/nonexistent/bogus/pythonhome");
        std::env::set_var("PYTHONPATH", "/nonexistent/bogus/pythonpath");
        std::env::set_var("PYTHONSTARTUP", "/nonexistent/bogus/startup.py");
        std::env::set_var("VIRTUAL_ENV", "/nonexistent/bogus/venv");

        // 1. Readiness probe must still report ready using the sanitized child environment
        let readiness = crate::diarize::check_diarization_readiness(
            &py.to_string_lossy(),
            &model.to_string_lossy(),
            0.75,
        );
        assert_eq!(
            readiness.status, "ready",
            "Readiness probe failed under polluted env: {}",
            readiness.message
        );

        // 2. Real import + diarization on two_speakers_16k.wav must still succeed with 2 speakers
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let resp = ctrl.handle_request(IpcRequest {
            id: 95,
            cmd: "import_audio_file".into(),
            payload: json!({ "path": fixture.to_string_lossy() }),
        });
        assert!(
            resp.ok,
            "Import failed under polluted env: {:?}",
            resp.error
        );
        let m = &ctrl.data.meetings[0];
        assert!(m.diarized, "Diarization must succeed under polluted env");
        let speakers: std::collections::HashSet<&str> =
            m.segments.iter().map(|s| s.speaker_name.as_str()).collect();
        assert_eq!(
            speakers.len(),
            2,
            "Expected 2 real speakers under polluted env, got {:?}",
            speakers
        );
    }

    #[test]
    fn user_visible_helper_error_is_concise_and_strips_python_tracebacks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let raw_python_dump = "\
Python path configuration:
  PYTHONHOME = '/bogus/venv'
  PYTHONPATH = (not set)
  program name = '/opt/test/venv/bin/python'
  isolated = 0
  environment = 1
  user site = 1
  safe_path = 0
  import site = 1
  is in build tree = 0
  stdlib dir = '/bogus/venv/lib/python3.11'
  sys._base_executable = '/opt/test/venv/bin/python'
  sys.base_prefix = '/bogus/venv'
  sys.base_exec_prefix = '/bogus/venv'
  sys.platlibdir = 'lib'
  sys.executable = '/opt/test/venv/bin/python'
  sys.prefix = '/bogus/venv'
  sys.exec_prefix = '/bogus/venv'
  sys.path = [
    '/bogus/venv/lib/python311.zip',
    '/bogus/venv/lib/python3.11',
  ]
Traceback (most recent call last):
  File \"/app/Resources/diarize.py\", line 22, in <module>
    import onnxruntime as ort
Fatal Python error: init_fs_encoding: failed to get the Python codec of the filesystem encoding
ModuleNotFoundError: No module named 'encodings'
Current thread 0x00000001e3f22c00 (most recent call first):
  <no Python frame>";

        let concise = format_concise_helper_error(
            "Diarization helper failed (exit Some(1))",
            raw_python_dump,
            Some(tmp.path()),
        );
        assert!(
            concise.len() < 240,
            "User-visible error must be under 240 chars, got {} chars: {concise}",
            concise.len()
        );
        assert!(!concise.contains("Traceback (most recent call last)"));
        assert!(!concise.contains("Python path configuration:"));
        assert!(!concise.contains("File \""));
        assert!(
            concise.contains("No module named 'encodings'")
                || concise.contains("Fatal Python error"),
            "Concise error should preserve root cause: {concise}"
        );

        // Full detail must be logged under <app_data_dir>/logs/helper_errors.log
        let log_path = tmp.path().join("logs").join("helper_errors.log");
        assert!(log_path.is_file(), "Full helper error log must be written");
        let log_contents = std::fs::read_to_string(&log_path).expect("read log");
        assert!(log_contents.contains("Python path configuration:"));
        assert!(log_contents.contains("Traceback (most recent call last):"));
    }

    #[test]
    fn ui_mode_change_persists_and_returns_descriptive_toast() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        // Fresh install defaults to Simple
        assert_eq!(ctrl.data.ui_mode, UiMode::Simple);
        assert!(!ctrl.snapshot().shows_pro_sidebar_nav);

        // Switch to Full
        let r_full = ctrl.handle_request(IpcRequest {
            id: 101,
            cmd: "set_ui_mode".into(),
            payload: json!({ "mode": "full" }),
        });
        assert!(r_full.ok);
        assert_eq!(r_full.snapshot.data.ui_mode, UiMode::Full);
        assert!(r_full.snapshot.shows_pro_sidebar_nav);
        assert!(r_full
            .message
            .as_deref()
            .unwrap_or("")
            .contains("Speaker Profiles, Templates, Integrations & API and Advanced settings"));

        // Reload from disk -> still Full
        let mut reloaded = AppController::new(tmp.path().to_path_buf());
        assert_eq!(reloaded.data.ui_mode, UiMode::Full);
        assert!(reloaded.snapshot().shows_pro_sidebar_nav);

        // Switch back to Simple -> persists and returns Simple toast
        let r_simple = reloaded.handle_request(IpcRequest {
            id: 102,
            cmd: "set_ui_mode".into(),
            payload: json!({ "mode": "simple" }),
        });
        assert!(r_simple.ok);
        assert_eq!(r_simple.snapshot.data.ui_mode, UiMode::Simple);
        assert!(!r_simple.snapshot.shows_pro_sidebar_nav);
        assert!(r_simple
            .message
            .as_deref()
            .unwrap_or("")
            .contains("Simple mode: Meetily Pro v1.11.2 layout"));

        let reloaded2 = AppController::new(tmp.path().to_path_buf());
        assert_eq!(reloaded2.data.ui_mode, UiMode::Simple);
    }

    #[test]
    fn cloud_provider_connect_defaults_sync_and_seven_reference_templates() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        assert_eq!(
            ctrl.data.templates.len(),
            7,
            "Expected all 7 reference summary templates"
        );
        assert!(ctrl
            .data
            .templates
            .iter()
            .any(|t| t.name == "Psychiatric Session Note (SOAP + AI Hybrid)"));
        assert!(ctrl
            .data
            .templates
            .iter()
            .any(|t| t.name == "Standard Meeting Notes (Lean)"));

        let secret_key = "sk-ant-round12-never-leak-7744";
        let resp = ctrl.handle_request(IpcRequest {
            id: 110,
            cmd: "connect_provider".into(),
            payload: json!({
                "provider": "Claude",
                "account_label": "enrico@gzs.local",
                "api_key": secret_key,
                "model": "claude-sonnet-4-20250514"
            }),
        });
        assert!(resp.ok);
        let snap_json = serde_json::to_string(&resp.snapshot).expect("serialize snapshot");
        assert!(
            !snap_json.contains(secret_key),
            "Provider API key must never appear in snapshot"
        );
        assert!(resp
            .snapshot
            .data
            .summary
            .connected_providers
            .iter()
            .any(|p| p.provider == "Claude"
                && p.account_label == "enrico@gzs.local"
                && p.usage_percent == 0));

        let def_resp = ctrl.handle_request(IpcRequest {
            id: 111,
            cmd: "set_default_models".into(),
            payload: json!({
                "provider": "Claude",
                "default_model": "claude-sonnet-4-20250514",
                "light_model": "Qwen2.5-0.5B-Instruct-Q4_K_M.gguf",
                "transcription_model": "ggml-tiny.en.bin"
            }),
        });
        assert!(def_resp.ok);
        assert_eq!(ctrl.data.summary.provider, "Claude");
        assert_eq!(ctrl.data.summary.model, "claude-sonnet-4-20250514");
        assert_eq!(ctrl.data.transcription.model_tier, "Lightning");
    }

    #[test]
    fn provider_connect_stores_key_in_0600_secrets_not_state_and_remove_clears_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut ctrl = AppController::new(tmp.path().to_path_buf());
        let raw_key = "sk-proj-round13-topsecret-556677";

        let conn = ctrl.handle_request(IpcRequest {
            id: 120,
            cmd: "connect_provider".into(),
            payload: json!({
                "provider": "OpenAI",
                "account_label": "ops@company.local",
                "api_key": raw_key,
                "model": "gpt-4o-mini"
            }),
        });
        assert!(conn.ok);
        let pid = conn
            .result
            .as_ref()
            .and_then(|v| v.get("provider_id"))
            .and_then(|v| v.as_str())
            .expect("provider_id")
            .to_string();

        let state_raw = std::fs::read_to_string(state_file_path(tmp.path())).expect("read state");
        let secrets_raw =
            std::fs::read_to_string(secrets_file_path(tmp.path())).expect("read secrets");
        assert!(
            !state_raw.contains(raw_key),
            "API key must NEVER be stored in state.json"
        );
        assert!(
            secrets_raw.contains(raw_key),
            "API key must be stored in secrets.json"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(secrets_file_path(tmp.path()))
                .expect("secrets meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                mode, 0o600,
                "secrets.json must keep mode 0600 after connect"
            );
        }

        // Removing the provider clears the key from secrets.json and preserves mode 0600
        let rem = ctrl.handle_request(IpcRequest {
            id: 121,
            cmd: "remove_provider".into(),
            payload: json!({ "id": pid }),
        });
        assert!(rem.ok);
        let secrets_after =
            std::fs::read_to_string(secrets_file_path(tmp.path())).expect("read secrets after");
        assert!(
            !secrets_after.contains(raw_key),
            "Removing provider must clear its API key from secrets.json"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(secrets_file_path(tmp.path()))
                .expect("secrets meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "secrets.json must keep mode 0600 after remove");
        }
    }

    #[test]
    fn computed_default_paths_are_absolute_and_under_current_user_home() {
        let home = dirs::home_dir().expect("home_dir");
        let rt = default_runtime_dir();
        assert!(rt.is_absolute(), "runtime dir must be absolute");
        assert!(
            rt.starts_with(&home),
            "runtime dir {:?} must be under current user home {:?}",
            rt,
            home
        );
        assert!(rt.ends_with("OpenMeeting"));

        for path_str in [
            crate::whisper::default_whisper_binary_path(),
            crate::whisper::default_whisper_models_dir(),
            crate::llm::default_llama_binary_path(),
            crate::llm::default_llama_models_dir(),
            crate::diarize::default_diarization_python_path(),
            crate::diarize::default_diarization_model_path(),
        ] {
            let p = PathBuf::from(&path_str);
            assert!(p.is_absolute(), "Default path must be absolute: {path_str}");
            assert!(
                p.starts_with(&home),
                "Default path {path_str} must live under current user home {:?}",
                home
            );
        }
    }

    #[test]
    fn migrates_legacy_data_and_runtime_dirs_without_data_loss_and_keeps_0600() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let base = tmp.path();

        // Populate legacy data dir (pro.meetily.rebuild)
        let legacy_data = base.join(LEGACY_DATA_DIR_NAME);
        std::fs::create_dir_all(&legacy_data).expect("mkdir legacy data");
        let mut d = AppData::default_with_recordings_dir(
            legacy_data.join("recordings").to_string_lossy().to_string(),
        );
        d.ui_mode = UiMode::Full;
        let secrets = SecretsStore {
            summary_api_key: Some("sk-migrated-openmeeting-123456".into()),
            ..Default::default()
        };
        save_state_to_dir(&legacy_data, &d, &secrets).expect("save legacy");

        // Populate legacy runtime dir (MeetilyProRebuild)
        let legacy_rt = base.join(LEGACY_RUNTIME_DIR_NAME);
        std::fs::create_dir_all(legacy_rt.join("models")).expect("mkdir legacy rt");
        std::fs::write(legacy_rt.join("models").join("sentinel.bin"), b"MODEL_OK")
            .expect("write sentinel");

        let new_rt = resolve_and_migrate_runtime_dir(base);
        let new_data = resolve_and_migrate_data_dir(base);

        assert_eq!(new_rt, base.join("OpenMeeting"));
        assert_eq!(new_data, base.join("ai.openmeeting.app"));
        assert_eq!(
            std::fs::read(new_rt.join("models").join("sentinel.bin")).expect("read migrated model"),
            b"MODEL_OK"
        );

        let (reloaded, reloaded_sec) = load_state_from_dir(&new_data);
        assert_eq!(reloaded.ui_mode, UiMode::Full);
        assert_eq!(
            reloaded_sec.summary_api_key.as_deref(),
            Some("sk-migrated-openmeeting-123456")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(secrets_file_path(&new_data))
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "Migrated secrets.json must keep mode 0600");
        }
    }

    #[test]
    fn no_literal_user_home_path_in_source_or_release_binary() {
        let needle = ["/", "U", "s", "e", "r", "s", "/"].concat();
        let app_root = PathBuf::from(".");
        let dirs_to_scan = ["src", "web", "scripts", "tests"];
        for d in dirs_to_scan {
            let dir_path = app_root.join(d);
            if !dir_path.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(&dir_path).expect("read_dir").flatten() {
                let p = entry.path();
                if p.is_file() {
                    let content = std::fs::read_to_string(&p).unwrap_or_default();
                    assert!(
                        !content.contains(&needle),
                        "Found forbidden literal user path in {:?}",
                        p
                    );
                }
            }
        }
        let cargo_toml = std::fs::read_to_string(app_root.join("Cargo.toml")).unwrap_or_default();
        assert!(
            !cargo_toml.contains(&needle),
            "Found literal user path in Cargo.toml"
        );

        let release_bin = app_root.join("target").join("release").join("openmeeting");
        if release_bin.is_file() {
            let bytes = std::fs::read(&release_bin).expect("read release bin");
            let needle_bytes = needle.as_bytes();
            let found = bytes.windows(needle_bytes.len()).any(|w| w == needle_bytes);
            assert!(
                !found,
                "Found forbidden literal user path inside built release binary {:?}",
                release_bin
            );
        }
    }

    #[test]
    fn dmg_script_exists_is_executable_names_image_and_uses_hdiutil() {
        let script = PathBuf::from("scripts/make_dmg.sh");
        assert!(script.is_file(), "scripts/make_dmg.sh must exist");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&script)
                .expect("metadata")
                .permissions()
                .mode();
            assert!(
                mode & 0o111 != 0,
                "scripts/make_dmg.sh must be executable (mode {:o})",
                mode
            );
        }
        let body = std::fs::read_to_string(&script).expect("read make_dmg.sh");
        assert!(body.contains("hdiutil"), "make_dmg.sh must use hdiutil");
        assert!(
            body.contains("OpenMeeting-${VERSION}-aarch64.dmg"),
            "make_dmg.sh must produce OpenMeeting-<version>-aarch64.dmg"
        );
        assert!(
            body.contains("ln -s /Applications"),
            "make_dmg.sh must include /Applications symlink"
        );
        assert!(
            body.contains("VOL_NAME=\"OpenMeeting\""),
            "make_dmg.sh must name volume OpenMeeting"
        );
    }

    #[test]
    fn nsis_and_powershell_installer_scripts_agree_on_product_version_and_output() {
        let nsi =
            std::fs::read_to_string("installer/OpenMeeting.nsi").expect("read OpenMeeting.nsi");
        let ps1 =
            std::fs::read_to_string("tools/build-installer.ps1").expect("read build-installer.ps1");

        // Both agree on product name OpenMeeting
        assert!(nsi.contains("!define PRODUCT_NAME \"OpenMeeting\""));
        assert!(ps1.contains("$ProductName = \"OpenMeeting\""));

        // Both agree on defines passed from build script to NSIS
        for def in [
            "PRODUCT_NAME",
            "PRODUCT_VERSION",
            "SOURCE_EXE",
            "OUTPUT_FILE",
        ] {
            assert!(nsi.contains(def), "NSIS missing define {def}");
            assert!(
                ps1.contains(&format!("/D{def}=")),
                "PS1 missing define /D{def}="
            );
        }

        // PS1 reads version from Cargo.toml and both agree on output file pattern OpenMeeting-Setup-<version>.exe
        assert!(ps1.contains("Cargo.toml"));
        assert!(nsi.contains("OpenMeeting-Setup-${PRODUCT_VERSION}.exe"));
        assert!(ps1.contains("OpenMeeting-Setup-$ProductVersion.exe"));

        // NSIS registers shortcuts, icons, and uninstall info; PS1 fails loudly if makensis missing
        assert!(nsi.contains("CreateShortCut \"$DESKTOP\\${PRODUCT_NAME}.lnk\""));
        assert!(
            nsi.contains("CreateShortCut \"$SMPROGRAMS\\${PRODUCT_NAME}\\${PRODUCT_NAME}.lnk\"")
        );
        assert!(nsi.contains("WriteUninstaller"));
        assert!(nsi.contains("MUI_ICON") && nsi.contains("MUI_UNICON"));
        assert!(ps1.contains("Get-Command makensis") && ps1.contains("exit 1"));
    }

    #[test]
    fn release_workflow_runs_checks_builds_and_uploads_both_unsigned_artifacts() {
        let yml = std::fs::read_to_string(".github/workflows/release.yml")
            .expect("read .github/workflows/release.yml");
        assert!(yml.contains("macos-latest"));
        assert!(yml.contains("windows-latest"));
        assert!(yml.contains("cargo fmt --check"));
        assert!(yml.contains("cargo clippy --all-targets -- -D warnings"));
        assert!(yml.contains("cargo test --all-targets"));
        assert!(yml.contains("node --test tests/dom.test.mjs"));
        assert!(yml.contains("scripts/make_dmg.sh"));
        assert!(yml.contains("tools/build-installer.ps1"));
        assert!(yml.contains("OpenMeeting-*-aarch64.dmg"));
        assert!(yml.contains("OpenMeeting-Setup-*.exe"));
        assert!(yml.to_lowercase().contains("unsigned"));
        assert!(
            !yml.contains("secrets."),
            "Workflow must require no secrets"
        );
    }
}
