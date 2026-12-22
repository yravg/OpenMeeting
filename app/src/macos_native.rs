use crate::models::{
    RecordingsConfig, AUTO_RECORD_END_MAX_SECS, AUTO_RECORD_END_MIN_SECS,
    AUTO_RECORD_START_MAX_SECS, AUTO_RECORD_START_MIN_SECS,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedMeetingApp {
    pub bundle_id: String,
    pub display_name: String,
}

const KNOWN_MEETING_BUNDLE_IDS: &[(&str, &str)] = &[
    ("us.zoom.xos", "Zoom"),
    ("com.microsoft.teams", "Microsoft Teams"),
    ("com.microsoft.teams2", "Microsoft Teams"),
    ("com.cisco.webexmeetingsapp", "Webex"),
    ("com.webex.meetingmanager", "Webex"),
    ("com.apple.FaceTime", "FaceTime"),
    ("com.hnc.Discord", "Discord"),
    ("com.skype.skype", "Skype"),
    ("com.gotomeeting.GoToMeeting", "GoToMeeting"),
    ("com.ringcentral.glip", "RingCentral"),
    ("com.logmein.GoTo", "GoTo"),
    ("com.whereby.app", "Whereby"),
];

/// Pure classifier for running bundle identifiers: honours the ignored bundle list
/// (including the 9 default ignored bundle IDs from `mechanics.json`) and returns
/// recognized meeting apps.
pub fn classify_running_bundle_ids(
    running_bundles: &[String],
    ignored_apps: &[String],
) -> Vec<DetectedMeetingApp> {
    let mut found = Vec::new();
    for raw in running_bundles {
        let bid = raw.trim();
        if bid.is_empty() {
            continue;
        }
        if ignored_apps
            .iter()
            .any(|ig| ig.trim().eq_ignore_ascii_case(bid))
        {
            continue;
        }
        if let Some((_, display)) = KNOWN_MEETING_BUNDLE_IDS
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(bid))
        {
            if !found
                .iter()
                .any(|d: &DetectedMeetingApp| d.bundle_id.eq_ignore_ascii_case(bid))
            {
                found.push(DetectedMeetingApp {
                    bundle_id: bid.to_string(),
                    display_name: (*display).to_string(),
                });
            }
        }
    }
    found
}

/// Returns `(check_interval_secs, clamped_start_delay_secs, clamped_end_delay_secs)`
/// matching `MeetingDetectionConfig::clamp_auto_record_delays` (`0x100c2d498`).
pub fn clamped_detection_timings(cfg: &RecordingsConfig) -> (u32, u32, u32) {
    let check_interval = cfg.check_interval_seconds.clamp(1, 300);
    let start_delay = cfg
        .auto_record_start_delay_seconds
        .clamp(AUTO_RECORD_START_MIN_SECS, AUTO_RECORD_START_MAX_SECS);
    let end_delay = cfg
        .auto_record_end_delay_seconds
        .clamp(AUTO_RECORD_END_MIN_SECS, AUTO_RECORD_END_MAX_SECS);
    (check_interval, start_delay, end_delay)
}

/// Computes `(x, y)` in macOS screen coordinates (bottom-left origin) for the floating pill
/// given the persisted `vertical` (`top`/`bottom`) and `horizontal` (`left`/`center`/`right`) anchor.
pub fn compute_pill_origin(
    screen_rect: (f64, f64, f64, f64),
    pill_size: (f64, f64),
    vertical: &str,
    horizontal: &str,
) -> (f64, f64) {
    let (screen_x, screen_y, screen_w, screen_h) = screen_rect;
    let (pill_w, pill_h) = pill_size;
    let margin = 24.0;
    let x = match horizontal.to_lowercase().as_str() {
        "left" => screen_x + margin,
        "right" => screen_x + (screen_w - pill_w - margin).max(margin),
        _ => screen_x + ((screen_w - pill_w) / 2.0).max(margin),
    };
    let y = match vertical.to_lowercase().as_str() {
        "bottom" => screen_y + margin,
        _ => screen_y + (screen_h - pill_h - margin - 28.0).max(margin),
    };
    (x, y)
}

/// Polls running applications via `NSWorkspace.sharedWorkspace().runningApplications` on macOS.
#[cfg(target_os = "macos")]
pub fn poll_running_bundle_ids() -> Result<Vec<String>, String> {
    if let Ok(path) = std::env::current_exe() {
        let helper = path.with_file_name("meeting_alert");
        if helper.is_file() {
            let output = std::process::Command::new(helper)
                .arg("--active")
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err("Unable to check active microphone clients".into());
            }
            return Ok(String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::to_owned)
                .collect());
        }
    }
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    let apps = workspace.runningApplications();
    let mut ids = Vec::new();
    for app in apps.iter() {
        if let Some(bid) = app.bundleIdentifier() {
            let s = bid.to_string();
            if !s.is_empty() {
                ids.push(s);
            }
        }
    }
    Ok(ids)
}

#[cfg(not(target_os = "macos"))]
pub fn poll_running_bundle_ids() -> Result<Vec<String>, String> {
    Err("NSWorkspace meeting detection is only available on macOS".to_string())
}

// ---------------------------------------------------------------------------
// Native always-on-top draggable NSPanel floating recording pill (macOS)
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod pill_macos {
    use super::compute_pill_origin;
    use objc2::rc::Retained;
    use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSBackingStoreType, NSBezelStyle, NSButton, NSColor, NSFloatingWindowLevel, NSFont,
        NSPanel, NSScreen, NSTextField, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
    };
    use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    pub struct StopTargetIvars {
        stop_requested: Arc<AtomicBool>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = StopTargetIvars]
        pub struct PillStopTarget;

        unsafe impl NSObjectProtocol for PillStopTarget {}

        impl PillStopTarget {
            #[unsafe(method(handleStop:))]
            fn handle_stop(&self, _sender: Option<&NSObject>) {
                self.ivars().stop_requested.store(true, Ordering::SeqCst);
            }
        }
    );

    impl PillStopTarget {
        pub fn new(mtm: MainThreadMarker, stop_requested: Arc<AtomicBool>) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(StopTargetIvars { stop_requested });
            unsafe { msg_send![super(this), init] }
        }
    }

    pub struct NativePillInner {
        panel: Retained<NSPanel>,
        label: Retained<NSTextField>,
        stop_btn: Retained<NSButton>,
        _target: Retained<PillStopTarget>,
        last_anchor: (String, String),
    }

    impl NativePillInner {
        pub fn create(
            mtm: MainThreadMarker,
            vertical: &str,
            horizontal: &str,
            stop_requested: Arc<AtomicBool>,
        ) -> Option<Self> {
            let screen = NSScreen::mainScreen(mtm)?;
            let frame = screen.visibleFrame();
            let pill_w = 240.0;
            let pill_h = 40.0;
            let (x, y) = compute_pill_origin(
                (
                    frame.origin.x,
                    frame.origin.y,
                    frame.size.width,
                    frame.size.height,
                ),
                (pill_w, pill_h),
                vertical,
                horizontal,
            );
            let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(pill_w, pill_h));
            let mask = NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Borderless;
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(mtm),
                rect,
                mask,
                NSBackingStoreType::Buffered,
                false,
            );
            panel.setLevel(NSFloatingWindowLevel);
            panel.setFloatingPanel(true);
            panel.setHidesOnDeactivate(false);
            panel.setBecomesKeyOnlyIfNeeded(true);
            panel.setMovableByWindowBackground(true);
            panel.setOpaque(false);
            panel.setHasShadow(true);
            panel.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
            let bg = NSColor::colorWithSRGBRed_green_blue_alpha(0.09, 0.09, 0.11, 0.94);
            panel.setBackgroundColor(Some(&bg));

            let content_rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(pill_w, pill_h));
            let content = NSView::initWithFrame(NSView::alloc(mtm), content_rect);
            content.setWantsLayer(true);

            let label = NSTextField::labelWithString(&NSString::from_str("● Ready"), mtm);
            label.setFrame(NSRect::new(
                NSPoint::new(14.0, 10.0),
                NSSize::new(150.0, 20.0),
            ));
            label.setTextColor(Some(&NSColor::whiteColor()));
            label.setFont(Some(&NSFont::boldSystemFontOfSize(12.0)));
            content.addSubview(&label);

            let target = PillStopTarget::new(mtm, stop_requested);
            let stop_btn = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str("Stop"),
                    Some(&target),
                    Some(objc2::sel!(handleStop:)),
                    mtm,
                )
            };
            stop_btn.setBezelStyle(NSBezelStyle::Push);
            stop_btn.setFrame(NSRect::new(
                NSPoint::new(172.0, 7.0),
                NSSize::new(56.0, 26.0),
            ));
            stop_btn.setHidden(true);
            content.addSubview(&stop_btn);

            panel.setContentView(Some(&content));
            // Order front without stealing focus
            panel.orderFrontRegardless();

            Some(Self {
                panel,
                label,
                stop_btn,
                _target: target,
                last_anchor: (vertical.to_string(), horizontal.to_string()),
            })
        }

        pub fn update(
            &mut self,
            mtm: MainThreadMarker,
            is_recording: bool,
            elapsed_label: &str,
            vertical: &str,
            horizontal: &str,
        ) {
            let text = if is_recording {
                format!("● Recording {elapsed_label}")
            } else {
                "● Ready".to_string()
            };
            self.label.setStringValue(&NSString::from_str(&text));
            self.stop_btn.setHidden(!is_recording);

            if self.last_anchor.0 != vertical || self.last_anchor.1 != horizontal {
                if let Some(screen) = NSScreen::mainScreen(mtm) {
                    let frame = screen.visibleFrame();
                    let cur = self.panel.frame();
                    let (x, y) = compute_pill_origin(
                        (
                            frame.origin.x,
                            frame.origin.y,
                            frame.size.width,
                            frame.size.height,
                        ),
                        (cur.size.width, cur.size.height),
                        vertical,
                        horizontal,
                    );
                    self.panel.setFrameOrigin(NSPoint::new(x, y));
                }
                self.last_anchor = (vertical.to_string(), horizontal.to_string());
            }
            self.panel.orderFrontRegardless();
        }

        pub fn close(&self) {
            self.panel.orderOut(None);
            self.panel.close();
        }
    }
}

pub struct FloatingPillController {
    #[cfg(target_os = "macos")]
    inner: Option<pill_macos::NativePillInner>,
    pub stop_requested: Arc<AtomicBool>,
}

impl FloatingPillController {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            inner: None,
            stop_requested: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn take_stop_requested(&self) -> bool {
        self.stop_requested.swap(false, Ordering::SeqCst)
    }

    #[cfg(target_os = "macos")]
    pub fn sync(
        &mut self,
        enabled: bool,
        is_recording: bool,
        elapsed_label: &str,
        vertical: &str,
        horizontal: &str,
    ) {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        if !enabled {
            self.close();
            return;
        }
        if self.inner.is_none() {
            self.inner = pill_macos::NativePillInner::create(
                mtm,
                vertical,
                horizontal,
                self.stop_requested.clone(),
            );
        }
        if let Some(ref mut pill) = self.inner {
            pill.update(mtm, is_recording, elapsed_label, vertical, horizontal);
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn sync(
        &mut self,
        _enabled: bool,
        _is_recording: bool,
        _elapsed_label: &str,
        _vertical: &str,
        _horizontal: &str,
    ) {
    }

    pub fn close(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(pill) = self.inner.take() {
            pill.close();
        }
    }
}

impl Drop for FloatingPillController {
    fn drop(&mut self) {
        self.close();
    }
}
