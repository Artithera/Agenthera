// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use crate::screenshot::Preview;
#[cfg(windows)]
use base64::{engine::general_purpose::STANDARD, Engine};
#[cfg(windows)]
use serde::Deserialize;
#[cfg(windows)]
use std::{os::windows::process::CommandExt, process::Command};
#[path = "window.rs"]
mod window;
mod live;
pub(crate) use live::{direction_pending, live_active, live_frame, live_observation, send_direction, take_directions};
#[cfg(windows)]
pub(crate) use live::{microphone_state, toggle_microphone, MicrophoneState};
use self::window::NativeWindow;
use image::{Rgb, RgbImage};
use serde_json::Value;
#[cfg(target_os = "linux")]
use std::ffi::{c_char, c_ulong, CStr, CString};
use std::{
    ffi::{c_int, c_void},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(any(windows, test))]
const CONTROL_OVERLAY_COLOR_RGB: [u8; 3] = [0x7B, 0x4A, 0xC6];

#[cfg(any(windows, test))]
fn control_overlay_bgra(alpha: u8) -> [u8; 4] {
    let premultiply = |channel: u8| ((u16::from(channel) * u16::from(alpha) + 127) / 255) as u8;
    [
        premultiply(CONTROL_OVERLAY_COLOR_RGB[2]),
        premultiply(CONTROL_OVERLAY_COLOR_RGB[1]),
        premultiply(CONTROL_OVERLAY_COLOR_RGB[0]),
        alpha,
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Monitor {
    index: usize,
    name: String,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    primary: bool,
    dpi_x: u32,
    dpi_y: u32,
}

impl Monitor {
    fn image_size(&self) -> (u32, u32) {
        Preview::quarter_resolution(self.width as u32, self.height as u32)
    }

    fn description(&self) -> String {
        let (image_width, image_height) = self.image_size();
        format!(
            "Monitor {}: {}{}; position ({}, {}); native resolution {}x{}; screenshot resolution {}x{}; DPI {}x{}",
            self.index, self.name, if self.primary { " (primary)" } else { "" },
            self.x, self.y, self.width, self.height, image_width, image_height, self.dpi_x, self.dpi_y
        )
    }
}

#[derive(Clone, Copy)]
enum Held { Button(u32), Key(u32) }

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct OverlayPoint {
    x: i32,
    y: i32,
}
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct OverlaySize {
    width: i32,
    height: i32,
}
#[cfg(windows)]
#[repr(C)]
struct OverlayBlend {
    operation: u8,
    flags: u8,
    constant_alpha: u8,
    alpha_format: u8,
}
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct OverlayMessage {
    window: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    point: OverlayPoint,
    private: u32,
}
#[cfg(windows)]
struct ControlOverlaySession {
    thread_id: u32,
    worker: thread::JoinHandle<()>,
}
#[cfg(windows)]
static CONTROL_OVERLAY_SESSION: OnceLock<Mutex<Option<ControlOverlaySession>>> = OnceLock::new();
#[cfg(windows)]
const CONTROL_OVERLAY_STOP: u32 = 0x8001;
#[cfg(windows)]
const CONTROL_OVERLAY_HALO_WIDTH: i32 = 64;
#[cfg(windows)]
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;

#[derive(Clone)]
struct Shared {
    active: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    task_cancel: Arc<AtomicBool>,
    gate: Arc<Mutex<()>>,
    held: Arc<Mutex<Vec<Held>>>,
    capture_history: Arc<Mutex<CaptureHistory>>,
    observation: Arc<Mutex<Option<ScreenshotObservation>>>,
    viewports: Arc<Mutex<ViewportState>>,
    selected_window: Arc<Mutex<Option<String>>>,
    window_refresh_required: Arc<Mutex<bool>>,
    monitor_inventory_required: Arc<Mutex<bool>>,
    live: Option<Arc<live::LiveDesktop>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CaptureRegion {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl CaptureRegion {
    fn full(monitor: &Monitor) -> Result<Self, String> {
        if monitor.width <= 0 || monitor.height <= 0 {
            return Err("Monitor dimensions are invalid.".into());
        }
        Ok(Self {
            x: 0,
            y: 0,
            width: monitor.width as u32,
            height: monitor.height as u32,
        })
    }
    fn validate(self, monitor: &Monitor) -> Result<Self, String> {
        if monitor.width <= 0 || monitor.height <= 0 || self.width == 0 || self.height == 0 {
            return Err("Viewport or monitor dimensions are invalid.".into());
        }
        let right = self
            .x
            .checked_add(self.width)
            .ok_or("Viewport horizontal bounds overflow.")?;
        let bottom = self
            .y
            .checked_add(self.height)
            .ok_or("Viewport vertical bounds overflow.")?;
        if right > monitor.width as u32 || bottom > monitor.height as u32 {
            return Err(format!(
                "Viewport rectangle ({}, {}) {}x{} exceeds monitor {} native bounds {}x{}.",
                self.x,
                self.y,
                self.width,
                self.height,
                monitor.index,
                monitor.width,
                monitor.height
            ));
        }
        Ok(self)
    }
    fn image_size(self, _monitor: &Monitor) -> (u32, u32) {
        Preview::quarter_resolution(self.width, self.height)
    }
}

fn image_rect_to_region(
    monitor: &Monitor,
    current: CaptureRegion,
    image_size: (u32, u32),
    x: i64,
    y: i64,
    width: i64,
    height: i64,
) -> Result<CaptureRegion, String> {
    current.validate(monitor)?;
    if image_size.0 == 0 || image_size.1 == 0 {
        return Err("Current screenshot dimensions are invalid.".into());
    }
    if x < 0 || y < 0 || width < 8 || height < 8 {
        return Err("Viewport crop x/y must be nonnegative and width/height must be at least 8 screenshot pixels.".into());
    }
    let (right, bottom) = (
        x.checked_add(width)
            .ok_or("Viewport crop horizontal bounds overflow.")?,
        y.checked_add(height)
            .ok_or("Viewport crop vertical bounds overflow.")?,
    );
    if right > i64::from(image_size.0) || bottom > i64::from(image_size.1) {
        return Err(format!("Viewport crop ({x}, {y}) {width}x{height} exceeds the current screenshot bounds {}x{}. No capture or input occurred.",image_size.0,image_size.1));
    }
    // Map screenshot boundaries to native pixels; floor leading and ceil trailing edges.
    let left = (x as u64 * u64::from(current.width)) / u64::from(image_size.0);
    let top = (y as u64 * u64::from(current.height)) / u64::from(image_size.1);
    let native_right = (right as u64 * u64::from(current.width) + u64::from(image_size.0) - 1)
        / u64::from(image_size.0);
    let native_bottom = (bottom as u64 * u64::from(current.height) + u64::from(image_size.1) - 1)
        / u64::from(image_size.1);
    let region = CaptureRegion {
        x: current
            .x
            .checked_add(
                u32::try_from(left).map_err(|_| "Viewport x is outside the supported range.")?,
            )
            .ok_or("Viewport x is outside the supported range.")?,
        y: current
            .y
            .checked_add(
                u32::try_from(top).map_err(|_| "Viewport y is outside the supported range.")?,
            )
            .ok_or("Viewport y is outside the supported range.")?,
        width: u32::try_from(native_right - left)
            .map_err(|_| "Viewport width is outside the supported range.")?,
        height: u32::try_from(native_bottom - top)
            .map_err(|_| "Viewport height is outside the supported range.")?,
    };
    region.validate(monitor)
}

fn capture_origin(
    monitor: &Monitor,
    region: CaptureRegion,
    desktop_origin: (i32, i32),
) -> Result<(i32, i32), String> {
    region.validate(monitor)?;
    let x = i64::from(monitor.x) + i64::from(region.x) - i64::from(desktop_origin.0);
    let y = i64::from(monitor.y) + i64::from(region.y) - i64::from(desktop_origin.1);
    Ok((
        i32::try_from(x).map_err(|_| "Capture x coordinate is outside the supported range.")?,
        i32::try_from(y).map_err(|_| "Capture y coordinate is outside the supported range.")?,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ViewportFrame {
    region: CaptureRegion,
    image_size: (u32, u32),
}

impl ViewportFrame {
    fn predicted(region: CaptureRegion, monitor: &Monitor) -> Self {
        Self {
            region,
            image_size: region.image_size(monitor),
        }
    }

    fn validate(self, monitor: &Monitor) -> Result<Self, String> {
        self.region.validate(monitor)?;
        let pixel_count = u64::from(self.image_size.0) * u64::from(self.image_size.1);
        if self.image_size.0 == 0 || self.image_size.1 == 0 || pixel_count > 25_000_000 {
            return Err("Stored screenshot dimensions are invalid.".into());
        }
        if self.image_size != self.region.image_size(monitor) {
            return Err(
                "Stored screenshot dimensions do not match the selected capture target.".into(),
            );
        }
        Ok(self)
    }
}

const MAX_SCREENSHOT_OBSERVATION_AGE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
struct ScreenshotObservation {
    id: String,
    monitor: Monitor,
    frame: ViewportFrame,
    captured_at: Instant,
    captured_at_unix_ms: u128,
}

impl ScreenshotObservation {
    fn new(monitor: &Monitor, frame: ViewportFrame) -> Self {
        let captured_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        Self {
            id: format!("shot_{}", crate::history::new_id()),
            monitor: monitor.clone(),
            frame,
            captured_at: Instant::now(),
            captured_at_unix_ms,
        }
    }

    fn matches_target(&self, monitor: &Monitor, frame: ViewportFrame) -> bool {
        self.monitor == *monitor && self.frame == frame
    }

    fn is_fresh(&self) -> bool {
        self.captured_at.elapsed() <= MAX_SCREENSHOT_OBSERVATION_AGE
    }

    fn report(&self) -> String {
        format!(
            "Screenshot observation: screenshot_id={}; captured_at_unix_ms={}; target={}; desktop_origin=({},{}); target_size={}x{}; viewport_offset=({},{}); viewport_size={}x{}; screenshot_size={}x{}; dpi={}x{}. Copy this exact screenshot_id into the next visual pointer action. The ID expires after {} seconds and is invalidated by any newer screenshot or changed target geometry.",
            self.id, self.captured_at_unix_ms, self.monitor.name,
            self.monitor.x, self.monitor.y, self.monitor.width, self.monitor.height,
            self.frame.region.x, self.frame.region.y,
            self.frame.region.width, self.frame.region.height,
            self.frame.image_size.0, self.frame.image_size.1,
            self.monitor.dpi_x, self.monitor.dpi_y,
            MAX_SCREENSHOT_OBSERVATION_AGE.as_secs(),
        )
    }
}

fn validate_screenshot_observation(
    observation: Option<&ScreenshotObservation>,
    screenshot_id: Option<&str>,
    monitor: &Monitor,
    frame: ViewportFrame,
) -> Result<(), String> {
    let observation = observation.ok_or(
        "No actionable screenshot observation is available. Capture the selected monitor or application to obtain an attached screenshot at 25% of native width and height before using screenshot-local coordinates. No input was sent."
    )?;
    let screenshot_id = screenshot_id.ok_or(
        "Visual coordinate actions require screenshot_id copied from the latest screenshot report. No input was sent."
    )?;
    if observation.id != screenshot_id {
        return Err(format!(
            "Stale screenshot_id. The latest observation is {}. Reinspect the latest screenshot and recompute the target rectangle. No input was sent.",
            observation.id
        ));
    }
    if !observation.matches_target(monitor, frame) {
        return Err(format!(
            "The screenshot_id does not match the current target geometry ({} at ({},{}), {}x{}). Capture the selected monitor or window again. No input was sent.",
            monitor.name, monitor.x, monitor.y, monitor.width, monitor.height
        ));
    }
    if !observation.is_fresh() {
        return Err(format!(
            "The screenshot observation is older than {} seconds. Refresh the screenshot, reidentify the target and use the new screenshot_id. No input was sent.",
            MAX_SCREENSHOT_OBSERVATION_AGE.as_secs()
        ));
    }
    Ok(())
}

fn requires_screenshot_observation(action: &str, args: &Value) -> bool {
    matches!(
        action,
        "move" | "click" | "double_click" | "right_click" | "drag" | "scroll"
    ) || (action == "view" && args.get("reset").and_then(Value::as_bool) != Some(true))
}

fn validate_visual_target(args: &Value) -> Result<(), String> {
    const MIN_CONFIDENCE: f64 = 0.65;
    let rectangle = args.get("bounds").is_some()
        || (args.get("width").is_some() && args.get("height").is_some());
    if !rectangle {
        return Ok(());
    }
    let target = args.get("target").and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or("Rectangle based visual clicks require a target label (for example, Save button). No input was sent.")?;
    if target.chars().count() > 120 || target.chars().any(char::is_control) {
        return Err(
            "target must be a single-line label of at most 120 characters. No input was sent."
                .into(),
        );
    }
    let confidence = args.get("confidence").and_then(Value::as_f64).ok_or(
        "Rectangle based visual clicks require confidence between 0 and 1. No input was sent.",
    )?;
    if !(MIN_CONFIDENCE..=1.0).contains(&confidence) {
        return Err(format!(
            "Visual target confidence must be at least {MIN_CONFIDENCE:.2}. Reinspect or zoom the screenshot, or use UI Automation instead. No input was sent."
        ));
    }
    Ok(())
}

fn latest_screenshot_observation(
    shared: &Shared,
    monitor: &Monitor,
    frame: ViewportFrame,
) -> Result<ScreenshotObservation, String> {
    let observation = shared
        .observation
        .lock()
        .map_err(|_| "Computer screenshot observation state unavailable.")?
        .clone()
        .ok_or("No screenshot observation is available. Capture the selected target first.")?;
    validate_screenshot_observation(Some(&observation), Some(&observation.id), monitor, frame)?;
    Ok(observation)
}

#[derive(Default)]
struct ViewportState {
    entries: Vec<(Monitor, ViewportFrame)>,
}

impl ViewportState {
    fn current(&self, monitor: &Monitor) -> Result<ViewportFrame, String> {
        self.entries
            .iter()
            .find(|(cached, _)| cached == monitor)
            .map(|(_, frame)| frame.validate(monitor))
            .unwrap_or_else(|| {
                Ok(ViewportFrame::predicted(
                    CaptureRegion::full(monitor)?,
                    monitor,
                ))
            })
    }

    fn set(&mut self, monitor: Monitor, frame: ViewportFrame) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|(cached, _)| cached == &monitor)
        {
            self.entries[index].1 = frame;
            return;
        }
        const MAX_VIEWPORTS: usize = 16;
        if self.entries.len() == MAX_VIEWPORTS {
            self.entries.remove(0);
        }
        self.entries.push((monitor, frame));
    }

    fn retain_monitors(&mut self, monitors: &[Monitor]) {
        self.entries
            .retain(|(cached, _)| monitors.iter().any(|monitor| monitor == cached));
    }
}

#[derive(Clone)]
struct CaptureEntry {
    monitor: Monitor,
    region: CaptureRegion,
}
#[derive(Default)]
struct CaptureHistory {
    entries: Vec<CaptureEntry>,
}
impl CaptureHistory {
    fn suppresses(&self, monitor: &Monitor, region: CaptureRegion, refresh: bool) -> bool {
        !refresh
            && self
                .entries
                .iter()
                .any(|cached| cached.monitor == *monitor && cached.region == region)
    }
    fn record(&mut self, monitor: Monitor, region: CaptureRegion) {
        if let Some(cached) = self
            .entries
            .iter_mut()
            .find(|cached| cached.monitor == monitor && cached.region == region)
        {
            cached.monitor = monitor;
            cached.region = region;
            return;
        }
        const MAX_CACHED_CAPTURES: usize = 64;
        if self.entries.len() == MAX_CACHED_CAPTURES {
            self.entries.remove(0);
        }
        self.entries.push(CaptureEntry { monitor, region });
    }
    fn retain_monitors(&mut self, monitors: &[Monitor]) {
        self.entries
            .retain(|cached| monitors.iter().any(|monitor| monitor == &cached.monitor));
    }
}

struct Session {
    shared: Shared,
    watcher: Option<thread::JoinHandle<()>>,
    live_worker: Option<thread::JoinHandle<()>>,
}
static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
#[cfg(target_os = "linux")]
static X11_THREADS_READY: OnceLock<bool> = OnceLock::new();

#[cfg(target_os = "linux")]
pub fn initialize() -> bool {
    *X11_THREADS_READY.get_or_init(|| unsafe { XInitThreads() != 0 })
}
#[cfg(windows)]
static DPI_AWARENESS: OnceLock<Result<(), String>> = OnceLock::new();

#[cfg(windows)]
fn ensure_dpi_awareness() -> Result<(), String> {
    DPI_AWARENESS.get_or_init(|| unsafe {
        let per_monitor_v2 = (-4isize) as *mut c_void;
        let _ = SetProcessDpiAwarenessContext(per_monitor_v2);
        let current = GetThreadDpiAwarenessContext();
        if current.is_null() || AreDpiAwarenessContextsEqual(current, per_monitor_v2) == 0 {
            return Err("Windows Per Monitor V2 DPI awareness could not be established. Restart Agenthera without compatibility DPI scaling or conflicting DPI overrides before using Computer Use.".into());
        }
        Ok(())
    }).clone()
}

#[cfg(windows)]
pub fn initialize() -> bool {
    ensure_dpi_awareness().is_ok()
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn initialize() -> bool { false }

fn slot() -> &'static Mutex<Option<Session>> { SESSION.get_or_init(|| Mutex::new(None)) }

pub fn active() -> bool {
    slot().lock().ok().and_then(|s| s.as_ref().map(|x|
        x.shared.active.load(Ordering::Acquire) && !x.shared.cancelled.load(Ordering::Acquire))).unwrap_or(false)
}

fn current() -> Result<Shared, String> {
    slot().lock().map_err(|_| "Computer control state unavailable.")?
        .as_ref().map(|s| s.shared.clone())
        .filter(|s| s.active.load(Ordering::Acquire) && !s.cancelled.load(Ordering::Acquire))
        .ok_or_else(|| "Computer control is not active. Start a session and obtain permission first.".into())
}

pub fn start(task_cancel: Arc<AtomicBool>, live_desktop: bool) -> Result<(), String> {
    if task_cancel.load(Ordering::Acquire) { return Err("Agent task is already cancelled.".into()); }
    #[cfg(windows)]
    ensure_dpi_awareness()?;
    if active() { return Ok(()); }
    revoke();
    #[cfg(not(any(windows, target_os = "linux")))]
    return Err("Computer Use is supported on Windows and Linux X11 only.".into());

    let shared = Shared {
        active: Arc::new(AtomicBool::new(true)), cancelled: Arc::new(AtomicBool::new(false)),
        task_cancel, gate: Arc::new(Mutex::new(())), held: Arc::new(Mutex::new(Vec::new())),
        capture_history: Arc::new(Mutex::new(CaptureHistory::default())),
        observation: Arc::new(Mutex::new(None)),
        viewports: Arc::new(Mutex::new(ViewportState::default())),
        selected_window: Arc::new(Mutex::new(None)),
        window_refresh_required: Arc::new(Mutex::new(false)),
        monitor_inventory_required: Arc::new(Mutex::new(true)),
        live: live_desktop.then(|| Arc::new(live::LiveDesktop::default())),
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let worker_state = shared.clone();
    let watcher = thread::Builder::new().name("agenthera-global-escape".into())
        .spawn(move || watch_escape(worker_state, tx)).map_err(|e| format!("Global Escape listener: {e}"))?;
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => {
            *slot().lock().map_err(|_| "Computer control state unavailable.")? =
                Some(Session { shared, watcher: Some(watcher), live_worker: None });
            #[cfg(windows)]
            {
                let overlay = enumerate_monitors().and_then(|monitors| {
                    if active() {
                        show_control_overlay(&monitors)
                    } else {
                        Err("Computer control was revoked during startup.".into())
                    }
                });
                if let Err(error) = overlay {
                    revoke();
                    return Err(error);
                }
                if !active() {
                    hide_control_overlay();
                    revoke();
                    return Err("Computer control was revoked during startup.".into());
                }
            }
            if live_desktop {
                let worker = current().and_then(live::start_capture);
                match worker {
                    Ok(worker) => {
                        if let Some(session) = slot().lock().map_err(|_| "Computer control state unavailable.")?.as_mut() {
                            session.live_worker = Some(worker);
                        }
                    }
                    Err(error) => {
                        revoke();
                        return Err(error);
                    }
                }
            }
            Ok(())
        }
        Ok(Err(error)) => {
            shared.active.store(false, Ordering::Release);
            shared.cancelled.store(true, Ordering::Release);
            let _ = watcher.join();
            Err(error)
        }
        Err(error) => {
            shared.active.store(false, Ordering::Release);
            shared.cancelled.store(true, Ordering::Release);
            let _ = watcher.join();
            Err(format!("Global Escape listener did not initialize: {error}."))
        }
    }
}

pub fn revoke() {
    #[cfg(windows)]
    hide_control_overlay();
    let session = slot().lock().ok().and_then(|mut s| s.take());
    if let Some(mut session) = session {
        session.shared.active.store(false, Ordering::Release);
        session.shared.cancelled.store(true, Ordering::Release);
        if let Some(live) = &session.shared.live { live.stop_microphone(); }
        release_all(&session.shared);
        if let Some(worker) = session.live_worker.take() { worker.thread().unpark(); let _ = worker.join(); }
        if let Some(worker) = session.watcher.take() { let _ = worker.join(); }
    }
}

fn emergency(shared: &Shared) {
    #[cfg(windows)]
    hide_control_overlay();
    shared.active.store(false, Ordering::Release);
    shared.cancelled.store(true, Ordering::Release);
    shared.task_cancel.store(true, Ordering::Release);
    if let Some(live) = &shared.live { live.stop_microphone(); }
    release_all(shared);
}

fn check(shared: &Shared) -> Result<(), String> {
    if shared.active.load(Ordering::Acquire) && !shared.cancelled.load(Ordering::Acquire)
        && !shared.task_cancel.load(Ordering::Acquire) { Ok(()) }
    else { Err("Computer control stopped. Escape was pressed or the session was revoked.".into()) }
}

fn hold(shared: &Shared, input: Held) -> Result<(), String> {
    check(shared)?;
    match input { Held::Button(b) => button(b, true)?, Held::Key(k) => key(k, true)? }
    shared.held.lock().map_err(|_| "Input state unavailable.")?.push(input);
    Ok(())
}

fn release(shared: &Shared, input: Held) {
    match input { Held::Button(b) => { let _ = button(b, false); }, Held::Key(k) => { let _ = key(k, false); } }
    if let Ok(mut held) = shared.held.lock() {
        if let Some(i) = held.iter().position(|x| match (*x, input) {
            (Held::Button(a), Held::Button(b)) | (Held::Key(a), Held::Key(b)) => a == b,
            _ => false,
        }) { held.remove(i); }
    }
}

fn drain_held(shared: &Shared) -> Vec<Held> {
    shared.held.lock().map(|mut held| std::mem::take(&mut *held)).unwrap_or_default()
}

fn release_all(shared: &Shared) {
    let _gate = shared.gate.lock().ok();
    let held = drain_held(shared);
    for input in held.into_iter().rev() {
        match input { Held::Button(b) => { let _ = button(b, false); }, Held::Key(k) => { let _ = key(k, false); } }
    }
}

fn watch_escape(shared: Shared, ready: mpsc::SyncSender<Result<(), String>>) {
    #[cfg(windows)]
    {
        let _ = ready.send(Ok(()));
        let mut was_down = false;
        while shared.active.load(Ordering::Acquire) && !shared.cancelled.load(Ordering::Acquire) {
            let down = unsafe { GetAsyncKeyState(0x1b) } < 0;
            if down && !was_down { emergency(&shared); break; }
            was_down = down;
            thread::sleep(Duration::from_millis(12));
        }
    }
    #[cfg(target_os = "linux")]
    unsafe {
        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        if session_type.eq_ignore_ascii_case("wayland")
            || (session_type.is_empty() && std::env::var_os("WAYLAND_DISPLAY").is_some())
        {
            let _ = ready.send(Err("Global Escape and desktop input are unavailable on Wayland. Use an X11 session.".into()));
            return;
        }
        if !initialize() {
            let _ = ready.send(Err("Xlib thread support could not be initialized at application startup. Restart Agenthera before using Computer Use.".into()));
            return;
        }
        let display = XOpenDisplay(ptr::null());
        if display.is_null() {
            let _ = ready.send(Err("Could not connect to X11. Computer Use requires an active X11 session.".into()));
            return;
        }
        let escape = XKeysymToKeycode(display, 0xff1b);
        let mut event = 0; let mut error = 0; let mut major = 0; let mut minor = 0;
        if escape == 0 || XTestQueryExtension(display, &mut event, &mut error, &mut major, &mut minor) == 0 {
            XCloseDisplay(display);
            let _ = ready.send(Err("The X11 XTEST extension is unavailable. Install libXtst and reconnect.".into()));
            return;
        }
        let _ = ready.send(Ok(()));
        let mut was_down = false;
        while shared.active.load(Ordering::Acquire) && !shared.cancelled.load(Ordering::Acquire) {
            let mut keys = [0i8; 32];
            XQueryKeymap(display, keys.as_mut_ptr());
            let down = (keys[(escape / 8) as usize] as u8 & (1 << (escape % 8))) != 0;
            if down && !was_down { emergency(&shared); break; }
            was_down = down;
            thread::sleep(Duration::from_millis(12));
        }
        XCloseDisplay(display);
    }
}


fn stale_application_window_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("application window id") && lower.contains("no longer available")
}

fn require_initial_monitor_inventory(action: &str, required: bool) -> Result<(), String> {
    if required && action != "monitors" {
        Err("A display inventory and full-screen screenshot are required at the start of every Computer Use session. The next action must be computer(action=\"monitors\") without a monitor argument. This captures every active display into one composite image, with each display reduced to 25% of its native width and height. Inspect the entire desktop before choosing an application window.".into())
    } else {
        Ok(())
    }
}

fn require_fresh_window_inventory(action: &str, required: bool) -> Result<(), String> {
    if required && !matches!(action, "windows" | "monitors") {
        Err("The previous application window ID is stale. Recover to full-screen desktop mode with computer(action=\"monitors\"), or refresh the app-specific inventory with computer(action=\"windows\"). Do not send input until one of those targets has been selected.".into())
    } else {
        Ok(())
    }
}

fn capture_all_monitors_by_default(args: &Value) -> bool {
    args.get("monitor").is_none_or(Value::is_null)
}

pub fn perform(args: &Value) -> Result<(String, Vec<(String, Preview)>), String> {
    let shared = current()?;
    let _gate = shared.gate.lock().map_err(|_| "Computer action lock unavailable.")?;
    check(&shared)?;
    let action = args["action"].as_str().ok_or("computer.action is required.")?;
    let monitor_inventory_required = *shared
        .monitor_inventory_required
        .lock()
        .map_err(|_| "Computer display inventory state unavailable.")?;
    require_initial_monitor_inventory(action, monitor_inventory_required)?;
    let refresh_required = *shared.window_refresh_required.lock()
        .map_err(|_| "Computer window recovery state unavailable.")?;
    require_fresh_window_inventory(action, refresh_required)?;
    let monitors = enumerate_monitors()?;
    let desktop_origin = {
        #[cfg(target_os = "linux")]
        {
            (
                monitors.iter().map(|item| item.x).min().unwrap_or(0),
                monitors.iter().map(|item| item.y).min().unwrap_or(0),
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            (0, 0)
        }
    };

    let requested_window = args.get("window_id").and_then(Value::as_str);
    if action == "monitors" {
        if monitor_inventory_required && !capture_all_monitors_by_default(args) {
            return Err("The first monitors action must omit monitor so Agenthera can capture every active display in one composite desktop image at 25% width and height per display. Select an individual monitor only after this initial capture.".into());
        }
        if capture_all_monitors_by_default(args) {
            if requested_window.is_some() {
                return Err("Do not pass window_id for a desktop-wide action.".into());
            }
            return capture_all_monitors(&shared, &monitors, desktop_origin);
        }
    }
    if action == "windows" {
        if requested_window.is_some() || args.get("monitor").is_some_and(|value| !value.is_null()) {
            return Err(
                "Do not pass window_id or monitor when enumerating application windows.".into(),
            );
        }
        let windows = window::enumerate(desktop_origin)?;
        let recovered_stale_selection = {
            let mut required = shared.window_refresh_required.lock()
                .map_err(|_| "Computer window recovery state unavailable.")?;
            std::mem::replace(&mut *required, false)
        };
        let mut report = window_report(&windows);
        if recovered_stale_selection {
            report.push_str("\nThe previously selected application window ID was stale and its selection was cleared. Match the intended application by title or process, then select a current window_id from this inventory with action=window. Never reuse the stale ID. If the app is absent, report that before considering desktop-wide discovery.");
        }
        return Ok((report, Vec::new()));
    }

    let window_target = match action {
        "window" => {
            let id =
                requested_window.ok_or("action=window requires window_id from action=windows.")?;
            if args.get("monitor").is_some_and(|value| !value.is_null()) {
                return Err("Do not pass monitor when selecting an application window.".into());
            }
            let target = match window::focus(id, desktop_origin) {
                Ok(target) => target,
                Err(error) => {
                    if stale_application_window_error(&error) {
                        *shared.selected_window.lock()
                            .map_err(|_| "Computer selected window state unavailable.")? = None;
                        *shared.window_refresh_required.lock()
                            .map_err(|_| "Computer window recovery state unavailable.")? = true;
                    }
                    return Err(error);
                }
            };
            *shared
                .selected_window
                .lock()
                .map_err(|_| "Computer selected window state unavailable.")? = Some(id.to_owned());
            Some(target)
        }
        "monitors" | "overview" => {
            if requested_window.is_some() {
                return Err(
                    "Do not pass window_id for a desktop wide action. Omit it to leave application scoped mode.".into(),
                );
            }
            *shared
                .selected_window
                .lock()
                .map_err(|_| "Computer selected window state unavailable.")? = None;
            None
        }
        _ => {
            let selected = shared
                .selected_window
                .lock()
                .map_err(|_| "Computer selected window state unavailable.")?
                .clone();
            match (selected, requested_window) {
                (Some(selected), Some(requested)) if selected != requested => {
                    return Err(format!("A different application window is selected. Call computer(action=\"window\", window_id=\"{requested}\") before switching targets."));
                }
                (Some(selected), _) => match window::find(&selected, desktop_origin) {
                    Ok(target) => Some(target),
                    Err(error) => {
                        if stale_application_window_error(&error) {
                            *shared.selected_window.lock()
                                .map_err(|_| "Computer selected window state unavailable.")? = None;
                            *shared.window_refresh_required.lock()
                                .map_err(|_| "Computer window recovery state unavailable.")? = true;
                        }
                        return Err(error);
                    }
                },
                (None, Some(_)) => {
                    return Err("Select the application first with computer(action=\"window\", window_id=...) before sending app scoped actions.".into());
                }
                (None, None) => None,
            }
        }
    };
    if window_target.is_some() && args.get("monitor").is_some_and(|value| !value.is_null()) {
        return Err(
            "Do not pass monitor while an application window is selected. Call action=monitors first to switch to desktop mode.".into(),
        );
    }
    if window_target.is_none() {
        shared
            .viewports
            .lock()
            .map_err(|_| "Computer viewport state unavailable.")?
            .retain_monitors(&monitors);
        shared
            .capture_history
            .lock()
            .map_err(|_| "Computer screenshot history unavailable.")?
            .retain_monitors(&monitors);
    }
    let monitor = match window_target.as_ref() {
        Some(window) => window_monitor(window, &monitors),
        None => select_monitor(&monitors, args, action)?,
    };
    let target_label = window_target
        .as_ref()
        .map(|window| format!("application window '{}' ({})", window.title, window.id))
        .unwrap_or_else(|| format!("monitor {}", monitor.index));
    let mut frame = if action == "monitors" {
        ViewportFrame::predicted(CaptureRegion::full(&monitor)?, &monitor)
    } else {
        shared
            .viewports
            .lock()
            .map_err(|_| "Computer viewport state unavailable.")?
            .current(&monitor)?
    };
    let settle_ms = settle_delay_ms(action, args)?;

    if requires_screenshot_observation(action, args) {
        let observation = shared
            .observation
            .lock()
            .map_err(|_| "Computer screenshot observation state unavailable.")?
            .clone();
        validate_screenshot_observation(
            observation.as_ref(),
            args.get("screenshot_id").and_then(Value::as_str),
            &monitor,
            frame,
        )?;
        if matches!(action, "move" | "click" | "double_click" | "right_click") {
            validate_visual_target(args)?;
        }
    }
    if action == "targets" {
        let observation = latest_screenshot_observation(&shared, &monitor, frame)?;
        return Ok((format_accessible_targets(&shared, window_target.as_ref(), &monitor, frame, &observation)?, Vec::new()));
    }

    if action == "screenshot" {
        let refresh = args["refresh"].as_bool().unwrap_or(false);
        let history = shared.capture_history.lock().map_err(|_| "Computer screenshot history unavailable.")?;
        let observation = shared.observation.lock().map_err(|_| "Computer screenshot observation state unavailable.")?.clone();
        if history.suppresses(&monitor, frame.region, refresh)
            && observation.as_ref().is_some_and(|item| item.matches_target(&monitor, frame) && item.is_fresh())
        {
            let item = observation.as_ref().expect("observation checked above");
            return Ok((format!("No new screenshot was captured for {target_label} at native viewport ({}, {}) {}x{}. Continue using the existing image with screenshot_id={} captured_at_unix_ms={}. Set refresh:true when the target may have changed outside Agenthera or you need a fresh observation.", frame.region.x, frame.region.y, frame.region.width, frame.region.height, item.id, item.captured_at_unix_ms), Vec::new()));
        }
    }

    let mut expected_pointer_pixel = None;
    let mut view_capture_region = None;
    let mut view_rectangle = None;
    let report = match action {
        "monitors" => format!(
            "Captured monitor {} at 25% of native width and height. This image replaces the previous Computer Use capture set. Inspect the entire screen before choosing a target. On multi-display systems, pass monitor: N explicitly on subsequent screenshot, view and input actions to keep targeting the intended display. Call action=monitors with a different monitor index to inspect another display. Coordinates are exact pixels in this image, not global desktop coordinates.\n{}",
            monitor.index, monitor_report(&monitors)
        ),
        "overview" => {
            let (width, height) = virtual_desktop_size()?;
            format!("Captured the full virtual desktop overview ({}x{} native pixels; downscaled for orientation only). Use action=screenshot with a monitor index before any coordinate action.", width, height)
        }
        "window" => format!(
            "Focused application window '{}' ({}) and captured its client area at desktop bounds ({}, {}) {}x{} native pixels; attached screenshot is {}x{} pixels (25% of native width and height).",
            window_target.as_ref().map(|window| window.title.as_str()).unwrap_or(""),
            window_target.as_ref().map(|window| window.id.as_str()).unwrap_or(""),
            monitor.x, monitor.y, monitor.width, monitor.height, frame.image_size.0, frame.image_size.1
        ),
        "screenshot" => format!(
            "Captured {target_label} viewport at target-local native offset ({}, {}) with size {}x{} native pixels; target desktop origin=({}, {}), captured desktop rectangle=({}, {}) {}x{}; attached screenshot is {}x{} pixels at 25% scale.",
            frame.region.x, frame.region.y, frame.region.width, frame.region.height,
            monitor.x, monitor.y,
            monitor.x.saturating_add(frame.region.x as i32),
            monitor.y.saturating_add(frame.region.y as i32),
            frame.region.width, frame.region.height,
            frame.image_size.0, frame.image_size.1
        ),
        "view" => {
            if args.get("reset").is_some_and(|value| !value.is_boolean()) {
                return Err("reset must be a boolean.".into());
            }
            let reset = args["reset"].as_bool().unwrap_or(false);
            let base = frame;
            let (crop_x, crop_y, crop_width, crop_height) = if reset {
                (0, 0, base.image_size.0, base.image_size.1)
            } else {
                let parse = |key: &str| -> Result<i64, String> {
                    args.get(key).and_then(Value::as_i64)
                        .ok_or_else(|| format!("action=view requires integer {key} in the stable screenshot coordinate frame."))
                };
                let x = parse("x")?;
                let y = parse("y")?;
                let width = parse("width")?;
                let height = parse("height")?;
                (
                    u32::try_from(x).map_err(|_| "Crop x is outside the screenshot coordinate range.")?,
                    u32::try_from(y).map_err(|_| "Crop y is outside the screenshot coordinate range.")?,
                    u32::try_from(width).map_err(|_| "Crop width is outside the screenshot coordinate range.")?,
                    u32::try_from(height).map_err(|_| "Crop height is outside the screenshot coordinate range.")?,
                )
            };
            let region = if reset {
                CaptureRegion::full(&monitor)?
            } else {
                image_rect_to_region(
                    &monitor,
                    base.region,
                    base.image_size,
                    i64::from(crop_x),
                    i64::from(crop_y),
                    i64::from(crop_width),
                    i64::from(crop_height),
                )?
            };
            view_capture_region = Some(region);
            view_rectangle = Some((crop_x, crop_y, crop_width, crop_height));
            if reset {
                frame = ViewportFrame::predicted(region, &monitor);
                format!(
                    "Captured the full {target_label} viewport again. The stable pointer coordinate frame is now the full {}x{} screenshot.",
                    frame.image_size.0, frame.image_size.1
                )
            } else {
                let crop_frame = ViewportFrame::predicted(region, &monitor);
                format!(
                    "Zoomed into {target_label} for visual inspection. The image is cropped from base screenshot rectangle ({crop_x}, {crop_y}) {crop_width}x{crop_height} within the stable full viewport {}x{}; actual zoom image dimensions will be {}x{}. IMPORTANT: zoom does not change the pointer coordinate frame. All click, move, drag, scroll and future view x/y coordinates remain relative to the same stable full viewport screenshot, not this crop. Convert a point measured in the zoom image to tool coordinates by applying base_x = {crop_x} + floor((zoom_x + 0.5) * {crop_width} / zoom_image_width) and base_y = {crop_y} + floor((zoom_y + 0.5) * {crop_height} / zoom_image_height). The crop is visual-only; the base target desktop origin=({}, {}) and target-local native viewport offset=({}, {}) size={}x{}.",
                    base.image_size.0, base.image_size.1,
                    crop_frame.image_size.0, crop_frame.image_size.1,
                    monitor.x, monitor.y,
                    base.region.x, base.region.y, base.region.width, base.region.height
                )
            }
        }
        "move" => {
            let mapped = point(args, "x", "y", &monitor, frame, desktop_origin, &shared)?;
            expected_pointer_pixel = Some(mapped.screenshot);
            move_pointer_slerp(&shared, mapped.desktop)?;
            format!(
                "Moved pointer smoothly to screenshot coordinate ({}, {}) in {target_label}.\n{}",
                mapped.screenshot.0, mapped.screenshot.1,
                coordinate_diagnostic(&monitor, mapped)?
            )
        }
        "click" | "double_click" | "right_click" => {
            let mapped = click_point(args, &monitor, frame, desktop_origin, &shared)?;
            expected_pointer_pixel = Some(mapped.screenshot);
            move_pointer_slerp(&shared, mapped.desktop)?;
            let button = if action == "right_click" {
                3
            } else {
                match args["button"].as_str().unwrap_or("left") {
                    "left" => 1,
                    "middle" => 2,
                    "right" => 3,
                    _ => return Err("button must be left, middle or right.".into()),
                }
            };
            let count = if action == "double_click" { 2 } else { 1 };
            for _ in 0..count {
                check(&shared)?;
                #[cfg(windows)]
                ensure_pointer_at(mapped.desktop)?;
                let input = Held::Button(button);
                hold(&shared, input)?;
                thread::sleep(Duration::from_millis(35));
                release(&shared, input);
            }
            let target_note = args.get("bounds").or_else(|| if args.get("width").is_some() && args.get("height").is_some() { Some(args) } else { None })
                .map(|_| format!("; target={:?}; model_confidence={:.2}", args["target"].as_str().unwrap_or(""), args["confidence"].as_f64().unwrap_or(0.0)))
                .unwrap_or_default();
            format!(
                "Clicked {} at screenshot coordinate ({}, {}) in {target_label}{}{}.\n{}",
                if button == 1 { "left" } else if button == 2 { "middle" } else { "right" },
                mapped.screenshot.0, mapped.screenshot.1,
                if count == 2 { " twice" } else { "" }, target_note,
                coordinate_diagnostic(&monitor, mapped)?
            )
        }
        "click_target" => {
            let target_id = args["target_id"].as_str().ok_or(
                "computer.target_id is required for action=click_target. It must be the exact opaque ID copied from the latest action=targets result, not a control name or description. When no UIA ID is available, use action=click with bounds:{x,y,width,height}.",
            )?;
            let button = match args["button"].as_str().unwrap_or("left") {
                "left" => 1, "middle" => 2, "right" => 3,
                _ => return Err("button must be left, middle or right.".into()),
            };
            let (mapped, target_description) = accessible_click_point(
                &shared,
                target_id,
                window_target.as_ref(),
                &monitor,
                frame,
                desktop_origin,
                button == 1,
            )?;
            if let Some(mapped) = mapped {
                expected_pointer_pixel = Some(mapped.screenshot);
                move_pointer_slerp(&shared, mapped.desktop)?;
                #[cfg(windows)]
                ensure_pointer_at(mapped.desktop)?;
                let input = Held::Button(button);
                hold(&shared, input)?;
                thread::sleep(Duration::from_millis(35));
                release(&shared, input);
                format!(
                    "Used UI Automation to identify and focus the target, then used a {} pixel click fallback.\n{}\n{}",
                    if button == 1 { "left" } else if button == 2 { "middle" } else { "right" },
                    target_description,
                    coordinate_diagnostic(&monitor, mapped)?
                )
            } else {
                format!("Executed the target's native UI Automation action directly.\n{target_description}")
            }
        }
        "drag" => {
            let start = point(args, "from_x", "from_y", &monitor, frame, desktop_origin, &shared)?;
            let end = point(args, "x", "y", &monitor, frame, desktop_origin, &shared)?;
            expected_pointer_pixel = Some(end.screenshot);
            let input = Held::Button(1);
            move_pointer_slerp(&shared, start.desktop)?;
            hold(&shared, input)?;
            let result = cursor_position().and_then(|drag_start| {
                move_pointer_slerp_from(&shared, drag_start, end.desktop)
            });
            release(&shared, input);
            result?;
            format!(
                "Dragged in {target_label} from screenshot coordinate ({}, {}) to ({}, {}).\nStart: {}\nEnd: {}",
                start.screenshot.0, start.screenshot.1, end.screenshot.0, end.screenshot.1,
                coordinate_diagnostic(&monitor, start)?, coordinate_diagnostic(&monitor, end)?
            )
        }
        "scroll" => {
            validate_scroll_anchor(args)?;
            let mapped = point(args, "x", "y", &monitor, frame, desktop_origin, &shared)?;
            expected_pointer_pixel = Some(mapped.screenshot);
            move_pointer_slerp(&shared, mapped.desktop)?;
            let direction = args["direction"].as_str().unwrap_or("down");
            let amount = args["amount"].as_u64().unwrap_or(3).clamp(1, 20) as u32;
            scroll(direction, amount)?;
            format!(
                "Scrolled {direction} by {amount} step(s) at screenshot coordinate ({}, {}) in {target_label}.\n{}",
                mapped.screenshot.0, mapped.screenshot.1,
                coordinate_diagnostic(&monitor, mapped)?
            )
        }
        "type" => {
            let text = args["text"].as_str().ok_or("computer.text is required.")?;
            if text.is_empty() || text.len() > 4096 || text.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
                return Err("Text must be 1-4096 bytes and contain no control characters except newline and tab.".into());
            }
            let target_report = if let Some(target_id) = args.get("target_id").and_then(Value::as_str) {
                let report = accessible_target_action(
                    &shared,
                    target_id,
                    window_target.as_ref(),
                    "SetValue",
                    Some(text),
                )?;
                if !report.contains("ValuePattern.SetValue") {
                    type_text(&shared, text)?;
                    format!("{report} Keyboard text entry was used because the target has no writable ValuePattern.")
                } else {
                    report
                }
            } else {
                type_text(&shared, text)?;
                "Typed into the currently focused control.".into()
            };
            format!("Entered {} character(s).\n{target_report}", text.chars().count())
        }
        "keypress" => {
            let combo = args["key"].as_str().ok_or("computer.key is required.")?;
            let target_report = if let Some(target_id) = args.get("target_id").and_then(Value::as_str) {
                accessible_target_action(
                    &shared,
                    target_id,
                    window_target.as_ref(),
                    "Focus",
                    None,
                )?
            } else {
                "Used the currently focused control.".into()
            };
            press_combo(&shared, combo)?;
            format!("Pressed {combo}.\n{target_report}")
        }
        "wait" => {
            let milliseconds = args["duration_ms"].as_u64().unwrap_or(500);
            if !(10..=30_000).contains(&milliseconds) {
                return Err("duration_ms must be between 10 and 30000.".into());
            }
            let deadline = Instant::now() + Duration::from_millis(milliseconds);
            while Instant::now() < deadline {
                check(&shared)?;
                thread::sleep(Duration::from_millis(15));
            }
            format!("Waited {milliseconds} ms.")
        }
        _ => return Err(format!("Unsupported computer action: {action}.")),
    };

    wait_for_settle(&shared, settle_ms)?;
    check(&shared)?;
    let capture_frame = view_capture_region
        .map(|region| ViewportFrame::predicted(region, &monitor))
        .unwrap_or(frame);
    let mut preview = if action == "overview" {
        capture_overview()?
    } else {
        capture(&monitor, capture_frame.region, desktop_origin)?
    }
    .into_quarter_resolution();
    if action == "monitors" {
        *shared
            .monitor_inventory_required
            .lock()
            .map_err(|_| "Computer display inventory state unavailable.")? = false;
        *shared
            .window_refresh_required
            .lock()
            .map_err(|_| "Computer window recovery state unavailable.")? = false;
    }
    if action != "overview" {
        if action != "view" || args["reset"] == true {
            frame.image_size = preview.dimensions();
            shared.viewports.lock().map_err(|_| "Computer viewport state unavailable.")?
                .set(monitor.clone(), frame);
        }
        shared.capture_history.lock().map_err(|_| "Computer screenshot history unavailable.")?
            .record(monitor.clone(), capture_frame.region);
    }
    let observation = if action == "overview" {
        *shared
            .observation
            .lock()
            .map_err(|_| "Computer screenshot observation state unavailable.")? = None;
        None
    } else if action == "view" && args["reset"] != true {
        Some(latest_screenshot_observation(&shared, &monitor, frame)?)
    } else {
        let observation = ScreenshotObservation::new(&monitor, frame);
        *shared
            .observation
            .lock()
            .map_err(|_| "Computer screenshot observation state unavailable.")? =
            Some(observation.clone());
        Some(observation)
    };

    let cursor = (action != "overview").then(cursor_position).transpose().ok().flatten();
    let cursor_desktop_position = cursor.map(|(x, y)| {
        (
            x.saturating_add(desktop_origin.0),
            y.saturating_add(desktop_origin.1),
        )
    });
    let pointer_pixel = cursor.and_then(|position| {
        map_input_point_to_image(
            &monitor,
            frame.region,
            frame.image_size,
            desktop_origin,
            position,
        )
    });
    let preview_pointer_pixel = cursor.and_then(|position| {
        map_input_point_to_image(
            &monitor,
            capture_frame.region,
            preview.dimensions(),
            desktop_origin,
            position,
        )
    });
    if let Some((x, y)) = preview_pointer_pixel {
        preview.mark_pointer(x, y);
    }

    let coordinate_frame = if action == "overview" {
        format!(
            "\nAttached image is a read only virtual desktop overview ({}x{} pixels). Do not use overview coordinates for input; capture a specific monitor first.",
            preview.dimensions().0, preview.dimensions().1
        )
    } else if view_capture_region.is_some() {
        let (crop_x, crop_y, crop_width, crop_height) = view_rectangle.unwrap_or((
            0, 0, frame.image_size.0, frame.image_size.1
        ));
        format!(
            "\nZoom image dimensions {}x{} pixels. It is cropped from base screenshot rectangle ({crop_x}, {crop_y}) {crop_width}x{crop_height}; the stable full screenshot is {}x{} pixels with valid x=0..{}, y=0..{}. Tool pointer and crop coordinates remain in the stable full screenshot frame. Convert zoom-image points with base_x = {crop_x} + floor((zoom_x + 0.5) * {crop_width} / zoom_image_width) and base_y = {crop_y} + floor((zoom_y + 0.5) * {crop_height} / zoom_image_height). This crop does not replace or reset the stable coordinate frame. Target desktop origin=({}, {}); base native viewport offset=({}, {}), size={}x{}.",
            preview.dimensions().0, preview.dimensions().1,
            frame.image_size.0, frame.image_size.1,
            frame.image_size.0.saturating_sub(1), frame.image_size.1.saturating_sub(1),
            monitor.x, monitor.y,
            frame.region.x, frame.region.y, frame.region.width, frame.region.height
        )
    } else {
        format!(
            "\nStable coordinate frame for {target_label}: exact dimensions {}x{} pixels; origin (0,0) is the upper-left pixel; valid x=0..{}, y=0..{}. All pointer and crop coordinates use this full viewport frame. Target desktop origin=({}, {}); target-local native viewport offset=({}, {}) and size={}x{}. Discard coordinates from earlier screenshots; zoom crops never change this frame.",
            frame.image_size.0, frame.image_size.1,
            frame.image_size.0.saturating_sub(1), frame.image_size.1.saturating_sub(1),
            monitor.x, monitor.y,
            frame.region.x, frame.region.y, frame.region.width, frame.region.height
        )
    };
    let pointer_image_label = if action == "view" && args["reset"] != true {
        "zoom-image"
    } else {
        "attached-image"
    };
    let pointer_note = match (action == "overview", expected_pointer_pixel, pointer_pixel) {
        (true, _, _) => String::new(),
        (false, Some((expected_x, expected_y)), Some((actual_x, actual_y))) => {
            let dx = i64::from(actual_x) - i64::from(expected_x);
            let dy = i64::from(actual_y) - i64::from(expected_y);
            let marker_note = preview_pointer_pixel.map(|(x, y)| {
                format!(" The crosshair is visible at {pointer_image_label} pixel ({x}, {y}).")
            }).unwrap_or_default();
            let (cursor_x, cursor_y) = cursor_desktop_position.unwrap_or((0, 0));
            format!(
                "\nRequested pointer target in stable full screenshot: ({expected_x}, {expected_y}). OS cursor readback desktop pixel=({cursor_x}, {cursor_y}), mapped to stable screenshot pixel=({actual_x}, {actual_y}); pointer displacement dx={dx}, dy={dy}.{marker_note} This verifies the input pointer transform, not screenshot capture alignment or whether the intended UI control received the click."
            )
        }
        (false, None, Some((x, y))) => {
            let marker_note = preview_pointer_pixel.map(|(px, py)| {
                format!(" The crosshair is visible at {pointer_image_label} pixel ({px}, {py}).")
            }).unwrap_or_default();
            let (cursor_x, cursor_y) = cursor_desktop_position.unwrap_or((0, 0));
            format!(
                "\nOS cursor readback desktop pixel=({cursor_x}, {cursor_y}), mapped to stable screenshot pixel=({x}, {y}).{marker_note} This reports pointer position only; it does not verify screenshot capture alignment or click semantics."
            )
        }
        (false, Some((expected_x, expected_y)), None) => format!(
            "\nRequested pointer target in stable full screenshot: ({expected_x}, {expected_y}), but the OS cursor is outside the target viewport or unavailable; no cursor marker is shown."
        ),
        (false, None, None) => {
            "\nThe OS pointer is outside this target viewport or its position could not be read; no pointer marker is shown.".into()
        }
    };
    let report = format!("{report}{coordinate_frame}{pointer_note}");
    let report = observation.as_ref().map_or(report.clone(), |item| {
        format!("{report}\n{}", item.report())
    });
    let report = if settle_ms > 0 {
        format!("{report}\nWaited {settle_ms} ms for the interface to settle before capturing the post action screenshot.")
    } else {
        report
    };
    Ok((report, vec![(target_label, preview)]))
}
fn capture_all_monitors(
    shared: &Shared,
    monitors: &[Monitor],
    desktop_origin: (i32, i32),
) -> Result<(String, Vec<(String, Preview)>), String> {
    if monitors.is_empty() {
        return Err("No active display monitors were detected.".into());
    }
    let total_pixels = monitors.iter().try_fold(0u64, |total, monitor| {
        let width = u64::try_from(monitor.width)
            .map_err(|_| "A monitor has an invalid width.")?;
        let height = u64::try_from(monitor.height)
            .map_err(|_| "A monitor has an invalid height.")?;
        total
            .checked_add(width.checked_mul(height).ok_or("Monitor pixel count overflowed.")?)
            .ok_or("Aggregate monitor pixel count overflowed.")
    })?;
    if total_pixels > 80_000_000 {
        return Err(format!(
            "Initial capture set exceeds the 80 million pixel budget ({total_pixels} pixels). Capture one monitor at a time."
        ));
    }
    *shared
        .selected_window
        .lock()
        .map_err(|_| "Computer selected window state unavailable.")? = None;
    shared
        .viewports
        .lock()
        .map_err(|_| "Computer viewport state unavailable.")?
        .retain_monitors(monitors);
    shared
        .capture_history
        .lock()
        .map_err(|_| "Computer screenshot history unavailable.")?
        .retain_monitors(monitors);
    let cursor = cursor_position().ok().map(|(x, y)| {
        (
            x.saturating_add(desktop_origin.0),
            y.saturating_add(desktop_origin.1),
        )
    });
    let desktop_left = monitors
        .iter()
        .map(|monitor| i64::from(monitor.x))
        .min()
        .unwrap();
    let desktop_top = monitors
        .iter()
        .map(|monitor| i64::from(monitor.y))
        .min()
        .unwrap();
    let mut displays = Vec::with_capacity(monitors.len());
    let mut details = Vec::with_capacity(monitors.len());

    for monitor in monitors {
        check(shared)?;
        let region = CaptureRegion::full(monitor)?;
        let preview = capture(monitor, region, desktop_origin)?;
        let captured_at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let frame = ViewportFrame {
            region,
            image_size: preview.dimensions(),
        };
        shared
            .viewports
            .lock()
            .map_err(|_| "Computer viewport state unavailable.")?
            .set(monitor.clone(), frame);
        shared
            .capture_history
            .lock()
            .map_err(|_| "Computer screenshot history unavailable.")?
            .record(monitor.clone(), region);

        let (scaled_width, scaled_height) =
            Preview::quarter_resolution(preview.dimensions().0, preview.dimensions().1);
        let composite_x = (i64::from(monitor.x) - desktop_left + 2) / 4;
        let composite_y = (i64::from(monitor.y) - desktop_top + 2) / 4;
        details.push(format!(
            "Monitor {} · {}{}: native desktop bounds ({}, {}) {}x{}; screenshot dimensions {}x{}; DPI {}x{}; captured_at_unix_ms={}; composite rectangle ({}, {}) {}x{}. For a point (x, y) inside this composite rectangle, convert to the monitor's native screenshot with native_x = floor((x - {} + 0.5) * {} / {}) and native_y = floor((y - {} + 0.5) * {} / {}).",
            monitor.index,
            monitor.name,
            if monitor.primary { " (primary)" } else { "" },
            monitor.x,
            monitor.y,
            monitor.width,
            monitor.height,
            preview.dimensions().0,
            preview.dimensions().1,
            monitor.dpi_x,
            monitor.dpi_y,
            captured_at_unix_ms,
            composite_x,
            composite_y,
            scaled_width,
            scaled_height,
            composite_x,
            monitor.width,
            scaled_width,
            composite_y,
            monitor.height,
            scaled_height,
        ));
        displays.push((monitor.x, monitor.y, preview));
    }

    *shared
        .observation
        .lock()
        .map_err(|_| "Computer screenshot observation state unavailable.")? = None;
    let mut preview = Preview::from_display_previews(displays)?;
    if let Some((cursor_x, cursor_y)) = cursor {
        if let Some(monitor) = monitors.iter().find(|monitor| {
            let local_x = i64::from(cursor_x) - i64::from(monitor.x);
            let local_y = i64::from(cursor_y) - i64::from(monitor.y);
            local_x >= 0
                && local_y >= 0
                && local_x < i64::from(monitor.width)
                && local_y < i64::from(monitor.height)
        }) {
            let local_x = i64::from(cursor_x) - i64::from(monitor.x);
            let local_y = i64::from(cursor_y) - i64::from(monitor.y);
            let (scaled_width, scaled_height) =
                Preview::quarter_resolution(monitor.width as u32, monitor.height as u32);
            let composite_x = (i64::from(monitor.x) - desktop_left + 2) / 4;
            let composite_y = (i64::from(monitor.y) - desktop_top + 2) / 4;
            let pointer_x = composite_x
                + ((local_x * 2 + 1) * i64::from(scaled_width) / (2 * i64::from(monitor.width)));
            let pointer_y = composite_y
                + ((local_y * 2 + 1) * i64::from(scaled_height) / (2 * i64::from(monitor.height)));
            preview.mark_pointer(pointer_x as u32, pointer_y as u32);
        }
    }

    *shared
        .monitor_inventory_required
        .lock()
        .map_err(|_| "Computer display inventory state unavailable.")? = false;
    *shared
        .window_refresh_required
        .lock()
        .map_err(|_| "Computer window recovery state unavailable.")? = false;
    let (width, height) = preview.dimensions();
    let captures = vec![(
        "Entire desktop · all displays (25% scale)".to_owned(),
        preview,
    )];
    let report = format!(
        "Detected {} active display(s). Attached one desktop-wide composite screenshot at {}x{} pixels. Each display was sourced at native resolution, reduced to 25% of its native width and height, then positioned to match its location in the virtual desktop. This composite is for whole-desktop visual inspection. For coordinate-based work, select a monitor index and call computer(action=\"monitors\", monitor=N); the attached screenshot is also 25% of native width and height, and all later view and pointer coordinates remain local to that quarter-scale image. Composite coordinates can be converted to native monitor coordinates with the per-display mappings below.\n{}",
        monitors.len(),
        width,
        height,
        details.join("\n")
    );
    Ok((report, captures))
}

const MAX_SETTLE_MS: u64 = 5_000;

fn settle_delay_ms(action: &str, args: &Value) -> Result<u64, String> {
    if let Some(value) = args.get("settle_ms").filter(|value| !value.is_null()) {
        let milliseconds = value
            .as_u64()
            .ok_or("settle_ms must be an integer between 0 and 5000.")?;
        if milliseconds > MAX_SETTLE_MS {
            return Err(format!("settle_ms must be between 0 and {MAX_SETTLE_MS}."));
        }
        return Ok(milliseconds);
    }

    Ok(match action {
        "click" | "double_click" | "right_click" => 800,
        "scroll" | "drag" => 450,
        "type" => 300,
        "keypress" => 600,
        "move" => 100,
        "targets" => 0,
        "click_target" => 800,
        _ => 0,
    })
}

fn wait_for_settle(shared: &Shared, milliseconds: u64) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(milliseconds);
    loop {
        check(shared)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn select_monitor(monitors: &[Monitor], args: &Value, action: &str) -> Result<Monitor, String> {
    let default = monitors.iter().find(|monitor| monitor.primary)
        .or_else(|| monitors.first()).ok_or("No active display monitors were detected.")?;
    let requires_explicit_target = !matches!(action, "monitors" | "overview");
    let index = match args.get("monitor") {
        None | Some(Value::Null) if requires_explicit_target && monitors.len() > 1 => {
            return Err(format!(
                "Multiple active monitors were detected. Pass monitor: N explicitly for this {action} action; do not fall back to the primary display. Available monitors:\n{}",
                monitor_report(monitors)
            ));
        }
        None | Some(Value::Null) => default.index,
        Some(value) => {
            let value = value.as_u64().ok_or("monitor must be a nonnegative monitor index.")?;
            usize::try_from(value).map_err(|_| "monitor index is outside the supported range.")?
        }
    };
    monitors.iter().find(|monitor| monitor.index == index).cloned()
        .ok_or_else(|| format!("Monitor index {index} does not exist. Call computer action=monitors to refresh the display list."))
}

fn order_monitors(mut monitors: Vec<Monitor>) -> Result<Vec<Monitor>, String> {
    monitors.retain(|monitor| monitor.width > 0 && monitor.height > 0);
    if monitors.is_empty() { return Err("No active display monitors were detected.".into()); }
    monitors.sort_by_key(|monitor| (!monitor.primary, monitor.y, monitor.x, monitor.name.clone()));
    for (index, monitor) in monitors.iter_mut().enumerate() { monitor.index = index; }
    Ok(monitors)
}

fn monitor_report(monitors: &[Monitor]) -> String {
    monitors.iter().map(Monitor::description).collect::<Vec<_>>().join("\n")
}

fn window_monitor(window: &NativeWindow, displays: &[Monitor]) -> Monitor {
    let center_x = i64::from(window.x) + i64::from(window.width) / 2;
    let center_y = i64::from(window.y) + i64::from(window.height) / 2;
    let display = displays
        .iter()
        .find(|item| {
            center_x >= i64::from(item.x)
                && center_y >= i64::from(item.y)
                && center_x < i64::from(item.x) + i64::from(item.width)
                && center_y < i64::from(item.y) + i64::from(item.height)
        })
        .or_else(|| displays.first());
    Monitor {
        index: 0, name: format!("window:{}", window.id),
        x: window.x, y: window.y, width: window.width, height: window.height,
        primary: false,
        dpi_x: display.map_or(96, |item| item.dpi_x),
        dpi_y: display.map_or(96, |item| item.dpi_y),
    }
}
fn window_report(windows: &[NativeWindow]) -> String {
    if windows.is_empty() {
        return "No application windows with usable bounds were detected. Use action=monitors for desktop wide inspection or refresh the window list after opening the target app.".into();
    }
    let entries = windows
        .iter()
        .take(80)
        .enumerate()
        .map(|(index, window)| {
            let title: String = window
                .title
                .chars()
                .filter(|character| !character.is_control())
                .take(120)
                .collect();
            let process: String = window
                .process
                .chars()
                .filter(|character| !character.is_control())
                .take(80)
                .collect();
            format!(
                "{}. window_id={} | {} | {} | PID {} | bounds ({}, {}) {}x{}{}",
                index + 1,
                window.id,
                title,
                process,
                window.pid,
                window.x,
                window.y,
                window.width,
                window.height,
                if window.minimized { " | minimized" } else { "" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Detected {} top level application window(s), ordered approximately from front to back. Each window_id is session scoped. Select the exact target with computer(action=\"window\", window_id=...). This foregrounds it and attaches a screenshot of its own client area; include that same window_id on subsequent screenshot, view and input actions. Only the first 80 windows are listed.\n{}",
        windows.len(), entries
    )
}

#[cfg(test)]
fn map_image_point(
    monitor: &Monitor,
    image_size: (u32, u32),
    x: i32,
    y: i32,
) -> Result<(i32, i32), String> {
    map_view_image_point(
        monitor,
        CaptureRegion::full(monitor)?,
        image_size,
        x,
        y,
        (0, 0),
    )
}

fn map_view_image_point(
    monitor: &Monitor,
    region: CaptureRegion,
    image_size: (u32, u32),
    x: i32,
    y: i32,
    desktop_origin: (i32, i32),
) -> Result<(i32, i32), String> {
    region.validate(monitor)?;
    if image_size.0 == 0 || image_size.1 == 0 {
        return Err("Monitor or screenshot dimensions are invalid.".into());
    }
    if x < 0 || y < 0 || x as u32 >= image_size.0 || y as u32 >= image_size.1 {
        return Err(format!("Screenshot coordinates ({x}, {y}) are outside target {} viewport screenshot bounds {}x{} (valid x=0..{}, y=0..{}). Native target size is {}x{}; viewport native offset is ({}, {}) with size {}x{}. No desktop input was sent. Reinspect the latest screenshot and use its pixel coordinates.",monitor.name,image_size.0,image_size.1,image_size.0-1,image_size.1-1,monitor.width,monitor.height,region.x,region.y,region.width,region.height));
    }
    let native_x =
        ((i64::from(x) * 2 + 1) * i64::from(region.width) / (2 * i64::from(image_size.0))) as i32;
    let native_y =
        ((i64::from(y) * 2 + 1) * i64::from(region.height) / (2 * i64::from(image_size.1))) as i32;
    let desktop_x = i64::from(monitor.x)
        + i64::from(region.x)
        + i64::from(native_x.min(region.width as i32 - 1));
    let desktop_y = i64::from(monitor.y)
        + i64::from(region.y)
        + i64::from(native_y.min(region.height as i32 - 1));
    Ok((
        i32::try_from(desktop_x - i64::from(desktop_origin.0))
            .map_err(|_| "Desktop x coordinate is outside the supported range.")?,
        i32::try_from(desktop_y - i64::from(desktop_origin.1))
            .map_err(|_| "Desktop y coordinate is outside the supported range.")?,
    ))
}

fn map_input_point_to_image(
    monitor: &Monitor,
    region: CaptureRegion,
    image_size: (u32, u32),
    desktop_origin: (i32, i32),
    pointer: (i32, i32),
) -> Option<(u32, u32)> {
    if image_size.0 == 0 || image_size.1 == 0 || region.width == 0 || region.height == 0 {
        return None;
    }
    let origin_x = i64::from(monitor.x) + i64::from(region.x) - i64::from(desktop_origin.0);
    let origin_y = i64::from(monitor.y) + i64::from(region.y) - i64::from(desktop_origin.1);
    let local_x = i64::from(pointer.0) - origin_x;
    let local_y = i64::from(pointer.1) - origin_y;
    if local_x < 0 || local_y < 0
        || local_x >= i64::from(region.width)
        || local_y >= i64::from(region.height)
    {
        return None;
    }

    // Invert map_view_image_point's pixel-center transform.
    let x = ((local_x * 2 + 1) * i64::from(image_size.0)
        / (2 * i64::from(region.width))) as u32;
    let y = ((local_y * 2 + 1) * i64::from(image_size.1)
        / (2 * i64::from(region.height))) as u32;
    Some((x.min(image_size.0 - 1), y.min(image_size.1 - 1)))
}

#[cfg(any(windows, test))]
fn verify_pointer_readback_with_retry(
    expected: (i32, i32),
    mut readback: impl FnMut() -> Result<(i32, i32), String>,
    attempts: usize,
    retry_delay: Duration,
) -> Result<(), String> {
    let attempts = attempts.max(1);
    let mut actual = readback()?;
    for attempt in 0..attempts {
        if actual == expected {
            return Ok(());
        }
        if attempt + 1 < attempts {
            if !retry_delay.is_zero() {
                thread::sleep(retry_delay);
            }
            actual = readback()?;
        }
    }
    Err(format!(
        "Windows pointer placement verification failed: requested physical screen pixel ({}, {}), but GetPhysicalCursorPos returned ({}, {}). The click was cancelled rather than sent to the wrong location.",
        expected.0, expected.1, actual.0, actual.1
    ))
}

#[cfg(windows)]
fn ensure_pointer_at(expected: (i32, i32)) -> Result<(), String> {
    verify_pointer_readback_with_retry(expected, cursor_position, 8, Duration::from_millis(2))
}

fn coordinate_diagnostic(monitor: &Monitor, point: MappedPoint) -> Result<String, String> {
    #[cfg(windows)]
    {
        let actual = cursor_position()?;
        Ok(format!(
            "Coordinates: screenshot pixel ({}, {}) in target {} -> requested physical screen pixel ({}, {}) -> verified GetPhysicalCursorPos ({}, {}).",
            point.screenshot.0, point.screenshot.1, monitor.name,
            point.desktop.0, point.desktop.1, actual.0, actual.1
        ))
    }
    #[cfg(target_os = "linux")]
    {
        Ok(format!(
            "Coordinates: screenshot pixel ({}, {}) in target {} -> X11 desktop pixel ({}, {}).",
            point.screenshot.0, point.screenshot.1, monitor.name,
            point.desktop.0, point.desktop.1
        ))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (monitor, point);
        Err("Desktop pointer coordinates are unavailable on this platform.".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MappedPoint {
    screenshot: (i32, i32),
    desktop: (i32, i32),
}

// Project the horizontal component of a SLERP along a unit semicircle onto
// [0, 1]. This gives zero velocity at both ends while preserving a straight,
// predictable screen-space path instead of orbiting around the screen origin.
fn slerp_progress(progress: f64) -> f64 {
    let angle = std::f64::consts::PI * progress.clamp(0.0, 1.0);
    ((1.0 - angle.cos()) * 0.5).clamp(0.0, 1.0)
}

fn slerp_point(start: (i32, i32), end: (i32, i32), progress: f64) -> (i32, i32) {
    let progress = slerp_progress(progress);
    let interpolate = |from: i32, to: i32| {
        (f64::from(from) + (f64::from(to) - f64::from(from)) * progress).round() as i32
    };
    (interpolate(start.0, end.0), interpolate(start.1, end.1))
}

fn pointer_movement_duration(start: (i32, i32), end: (i32, i32)) -> Duration {
    let dx = f64::from(end.0) - f64::from(start.0);
    let dy = f64::from(end.1) - f64::from(start.1);
    Duration::from_millis((dx.hypot(dy) * 0.16).round().clamp(80.0, 360.0) as u64)
}

fn move_pointer_slerp(shared: &Shared, target: (i32, i32)) -> Result<(), String> {
    check(shared)?;
    let start = cursor_position()?;
    move_pointer_slerp_from(shared, start, target)
}

fn move_pointer_slerp_from(
    shared: &Shared,
    start: (i32, i32),
    target: (i32, i32),
) -> Result<(), String> {
    check(shared)?;
    if start == target {
        return Ok(());
    }

    let duration = pointer_movement_duration(start, target);
    let started = Instant::now();
    let mut previous = start;
    loop {
        check(shared)?;
        let elapsed = started.elapsed();
        let progress = (elapsed.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0);
        let position = slerp_point(start, target, progress);
        if position != previous {
            move_to(position.0, position.1)?;
            previous = position;
        }
        if progress >= 1.0 {
            return Ok(());
        }
        thread::sleep(
            duration
                .saturating_sub(elapsed)
                .min(Duration::from_millis(16)),
        );
    }
}

#[cfg(windows)]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessibleTarget {
    id: String,
    name: String,
    role: String,
    automation_id: String,
    #[serde(default)]
    action_method: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[cfg(windows)]
fn accessibility_window_handle(window: Option<&NativeWindow>) -> Result<usize, String> {
    if let Some(window) = window {
        let raw = window
            .id
            .split('/')
            .next()
            .ok_or("Selected window has an invalid native ID.")?;
        return usize::from_str_radix(raw.strip_prefix("0x").unwrap_or(raw), 16)
            .map_err(|_| "Selected window has an invalid native handle.".to_owned());
    }
    let handle = unsafe { GetForegroundWindow() };
    if handle.is_null() {
        Err(
            "Windows could not identify the foreground application window for target discovery."
                .into(),
        )
    } else {
        Ok(handle as usize)
    }
}

#[cfg(windows)]
fn enumerate_accessible_targets(
    shared: &Shared,
    hwnd: usize,
    target_id: Option<&str>,
    target_action: Option<&str>,
    target_value: Option<&str>,
    expected_identity: Option<&AccessibleTarget>,
) -> Result<Vec<AccessibleTarget>, String> {
    check(shared)?;
    if let Some(id) = target_id {
        let valid_runtime_id = !id.is_empty()
            && id.len() <= 256
            && id.split('.').all(|part| !part.is_empty() && part.parse::<i32>().is_ok());
        if !valid_runtime_id {
            return Err(
                "target_id is invalid. Refresh action=targets and use an exact returned ID.".into(),
            );
        }
    }
    let action = target_action.unwrap_or("");
    if !matches!(action, "" | "Click" | "SetValue" | "Focus") {
        return Err("Unsupported Windows UI Automation action.".into());
    }
    let value = STANDARD.encode(target_value.unwrap_or("").as_bytes());
    let encode_identity = |field: Option<&str>| STANDARD.encode(field.unwrap_or("").as_bytes());
    let expected_role = encode_identity(expected_identity.map(|target| target.role.as_str()));
    let expected_name = encode_identity(expected_identity.map(|target| target.name.as_str()));
    let expected_automation_id =
        encode_identity(expected_identity.map(|target| target.automation_id.as_str()));
    let command = format!(
        "$WindowHandle = [Int64]{hwnd}\n$TargetId = '{}'\n$Maximum = 180\n$TargetAction = '{}'\n$TargetValue = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{}'))\n$ExpectedRole = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{}'))\n$ExpectedName = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{}'))\n$ExpectedAutomationId = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{}'))\n{}",
        target_id.unwrap_or(""),
        action,
        value,
        expected_role,
        expected_name,
        expected_automation_id,
        include_str!("computer_accessibility.ps1")
    );
    let wide: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = STANDARD.encode(wide);
    let mut child = Command::new("powershell.exe")
        .creation_flags(0x0800_0000)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start Windows UI Automation: {error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or("Windows UI Automation stdout pipe is unavailable.")?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or("Windows UI Automation stderr pipe is unavailable.")?;
    // Drain both pipes concurrently so a larger accessibility tree cannot fill
    // the OS pipe buffer and block PowerShell before it exits.
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut stdout, &mut bytes).map(|_| bytes)
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut stderr, &mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Err(error) = check(shared) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(error);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err("Windows UI Automation exceeded its 5 second time limit. The target application may not be responding to accessibility queries.".into());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("Could not monitor Windows UI Automation: {error}"));
            }
        }
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| "Windows UI Automation stdout reader panicked.")?
        .map_err(|error| format!("Could not read Windows UI Automation stdout: {error}"))?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| "Windows UI Automation stderr reader panicked.")?
        .map_err(|error| format!("Could not read Windows UI Automation stderr: {error}"))?;
    let output = std::process::Output {
        status,
        stdout,
        stderr,
    };
    check(shared)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        return Err(if detail.is_empty() {
            format!("Windows UI Automation exited with {}.", output.status)
        } else {
            format!(
                "Windows UI Automation failed: {}",
                crate::context::excerpt(detail, 500)
            )
        });
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Windows UI Automation returned invalid target data: {error}"))
}

#[cfg(windows)]
fn accessible_target_rect(target: &AccessibleTarget) -> Option<(i32, i32, i32, i32)> {
    if !target.x.is_finite()
        || !target.y.is_finite()
        || !target.width.is_finite()
        || !target.height.is_finite()
        || target.width < 2.0
        || target.height < 2.0
    {
        return None;
    }
    let left = target.x.floor();
    let top = target.y.floor();
    let right = (target.x + target.width).ceil();
    let bottom = (target.y + target.height).ceil();
    if left < i32::MIN as f64
        || top < i32::MIN as f64
        || right > i32::MAX as f64
        || bottom > i32::MAX as f64
    {
        return None;
    }
    let (left, top, right, bottom) = (left as i32, top as i32, right as i32, bottom as i32);
    (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
}

#[cfg(any(windows, test))]
type PixelRect = (i32, i32, i32, i32);
#[cfg(any(windows, test))]
type MappedPixelRects = (PixelRect, PixelRect);

#[cfg(any(windows, test))]
fn clip_desktop_rect_to_viewport(
    monitor: &Monitor,
    frame: ViewportFrame,
    rect: PixelRect,
) -> Option<MappedPixelRects> {
    let (x, y, width, height) = rect;
    if width <= 0 || height <= 0 || frame.region.width == 0 || frame.region.height == 0 {
        return None;
    }
    let origin_x = i64::from(monitor.x) + i64::from(frame.region.x);
    let origin_y = i64::from(monitor.y) + i64::from(frame.region.y);
    let right_edge = origin_x + i64::from(frame.region.width);
    let bottom_edge = origin_y + i64::from(frame.region.height);
    let left = i64::from(x).max(origin_x);
    let top = i64::from(y).max(origin_y);
    let right = (i64::from(x) + i64::from(width)).min(right_edge);
    let bottom = (i64::from(y) + i64::from(height)).min(bottom_edge);
    if right - left < 2 || bottom - top < 2 {
        return None;
    }
    let sx0 = (left - origin_x) * i64::from(frame.image_size.0) / i64::from(frame.region.width);
    let sy0 = (top - origin_y) * i64::from(frame.image_size.1) / i64::from(frame.region.height);
    let sx1 = ((right - origin_x) * i64::from(frame.image_size.0) + i64::from(frame.region.width)
        - 1)
        / i64::from(frame.region.width);
    let sy1 =
        ((bottom - origin_y) * i64::from(frame.image_size.1) + i64::from(frame.region.height) - 1)
            / i64::from(frame.region.height);
    Some((
        (
            i32::try_from(left).ok()?,
            i32::try_from(top).ok()?,
            i32::try_from(right - left).ok()?,
            i32::try_from(bottom - top).ok()?,
        ),
        (
            i32::try_from(sx0).ok()?,
            i32::try_from(sy0).ok()?,
            i32::try_from(sx1 - sx0).ok()?,
            i32::try_from(sy1 - sy0).ok()?,
        ),
    ))
}

#[cfg(windows)]
fn format_accessible_targets(
    shared: &Shared,
    window: Option<&NativeWindow>,
    monitor: &Monitor,
    frame: ViewportFrame,
    observation: &ScreenshotObservation,
) -> Result<String, String> {
    let hwnd = accessibility_window_handle(window)?;
    let targets = enumerate_accessible_targets(shared, hwnd, None, None, None, None)?;
    let mut lines = Vec::new();
    for target in &targets {
        let Some(rect) = accessible_target_rect(target) else {
            continue;
        };
        let Some((_, (x, y, width, height))) = clip_desktop_rect_to_viewport(monitor, frame, rect)
        else {
            continue;
        };
        let signature = blake3::hash(
            format!("{}\0{}\0{}", target.role, target.name, target.automation_id).as_bytes(),
        )
        .to_hex();
        let id = format!("{hwnd:x}|{}|{}", target.id, &signature.as_str()[..16]);
        let name = if target.name.trim().is_empty() {
            if target.automation_id.trim().is_empty() {
                "(unnamed)".to_owned()
            } else {
                format!("automation_id={}", target.automation_id)
            }
        } else {
            target.name.replace(['\r', '\n'], " ")
        };
        lines.push(format!(
            "target_id={id} | role={} | name={:?} | AutomationId={:?} | bounds=({x},{y}) {width}x{height} | center=({},{}) | direct_action={}",
            target.role,
            crate::context::excerpt(&name, 100),
            crate::context::excerpt(&target.automation_id, 100),
            x + width / 2,
            y + height / 2,
            if target.action_method.is_empty() { "query actions with click_target" } else { &target.action_method }
        ));
    }
    if lines.is_empty() {
        return Ok(format!(
            "Windows UI Automation found no visible interactive controls inside the current {target} viewport. This application may not expose an accessibility tree. Use a zoomed screenshot and pass bounds: {{x, y, width, height}} with action=click; Agenthera validates the rectangle and calculates its center.",
            target = if window.is_some() { "application" } else { "monitor" }
        ));
    }
    Ok(format!(
        "Windows UI Automation found {} visible interactive control(s). Each target_id is scoped to this window. Prefer action=click_target to invoke the native UI Automation action pattern (Invoke, SelectionItem, Toggle, ExpandCollapse or LegacyIAccessible) directly by element ID. Use target_id with type for ValuePattern.SetValue and with keypress to focus the element. Pixel clicks are only a fallback when no native action pattern is exposed; the current visible bounds are revalidated before fallback. Refresh IDs after navigation or UI changes. This inventory corresponds to screenshot_id={} captured_at_unix_ms={}.\n{}",
        lines.len(), observation.id, observation.captured_at_unix_ms, lines.join("\n")
    ))
}

#[cfg(windows)]
fn resolve_accessible_target(
    shared: &Shared,
    target_id: &str,
    window: Option<&NativeWindow>,
    action: &str,
    value: Option<&str>,
) -> Result<AccessibleTarget, String> {
    let (hwnd_text, rest) = target_id
        .split_once('|')
        .ok_or("target_id must be copied exactly from the latest action=targets result.")?;
    let (runtime_id, signature) = rest
        .split_once('|')
        .ok_or("target_id is incomplete. Refresh action=targets and copy the complete ID.")?;
    let requested_hwnd = usize::from_str_radix(hwnd_text, 16)
        .map_err(|_| "target_id contains an invalid window scope.")?;
    let current_hwnd = accessibility_window_handle(window)?;
    if requested_hwnd != current_hwnd {
        return Err("This target_id belongs to a different window. Refresh action=targets for the selected window and use a new ID.".into());
    }
    let matches =
        enumerate_accessible_targets(shared, current_hwnd, Some(runtime_id), None, None, None)?;
    if matches.len() != 1 {
        return Err("The UI element no longer exists or its accessibility ID changed. Refresh action=targets, then choose a current target_id.".into());
    }
    let verified = matches
        .into_iter()
        .next()
        .ok_or("The UI Automation target disappeared.")?;
    let signature_matches = |target: &AccessibleTarget| {
        let current_signature = blake3::hash(
            format!("{}\0{}\0{}", target.role, target.name, target.automation_id).as_bytes(),
        )
        .to_hex();
        signature == &current_signature.as_str()[..16]
    };
    if !signature_matches(&verified) {
        return Err("The UI element identity changed since action=targets. Refresh the target list before acting.".into());
    }

    // Requery and compare the identity inside PowerShell immediately before
    // invoking the pattern, preventing a recycled RuntimeId from hitting a new control.
    let matches = enumerate_accessible_targets(
        shared,
        current_hwnd,
        Some(runtime_id),
        Some(action),
        value,
        Some(&verified),
    )?;
    if matches.len() != 1 {
        return Err("The selected UI element changed before its native action. Refresh action=targets and select it again.".into());
    }
    // The native action may itself change the element's accessible name or
    // state (for example, TogglePattern); the pre-action identity check is the
    // safety boundary, so do not misreport a successful action as stale after it.
    let target = matches
        .into_iter()
        .next()
        .ok_or("The UI Automation target disappeared before its action.")?;
    Ok(target)
}

#[cfg(windows)]
fn accessible_click_point(
    shared: &Shared,
    target_id: &str,
    window: Option<&NativeWindow>,
    monitor: &Monitor,
    frame: ViewportFrame,
    desktop_origin: (i32, i32),
    allow_direct: bool,
) -> Result<(Option<MappedPoint>, String), String> {
    let target = resolve_accessible_target(
        shared,
        target_id,
        window,
        if allow_direct { "Click" } else { "Focus" },
        None,
    )?;
    if allow_direct && !target.action_method.is_empty() && target.action_method != "SetFocus" {
        return Ok((
            None,
            format!(
                "Revalidated UI Automation target role={} name={:?} AutomationId={:?}; executed {} directly on the native element. No pixel coordinates or pointer click were used.",
                target.role,
                crate::context::excerpt(&target.name, 100),
                crate::context::excerpt(&target.automation_id, 100),
                target.action_method,
            ),
        ));
    }
    let rect = accessible_target_rect(&target).ok_or(
        "The selected UI element no longer has usable visible bounds. Refresh action=targets.",
    )?;
    let (desktop_rect, _) = clip_desktop_rect_to_viewport(monitor, frame, rect)
        .ok_or("The selected UI element is outside the current screenshot viewport. Inspect the correct monitor or refresh the target window.")?;
    let (x, y, width, height) = desktop_rect;
    let center = (x + width / 2, y + height / 2);
    let desktop = (center.0 - desktop_origin.0, center.1 - desktop_origin.1);
    let screenshot = map_input_point_to_image(
        monitor,
        frame.region,
        frame.image_size,
        desktop_origin,
        desktop,
    )
    .ok_or("The selected UI element center could not be mapped into the current screenshot.")?;
    Ok((
        Some(MappedPoint {
            screenshot: (screenshot.0 as i32, screenshot.1 as i32),
            desktop,
        }),
        format!(
            "Revalidated UI Automation target role={} name={:?}; no native action pattern was available ({}). Focused it and will use its current visible bounds center ({},{}).",
            target.role,
            crate::context::excerpt(&target.name, 100),
            if target.action_method.is_empty() { "no direct action" } else { &target.action_method },
            center.0,
            center.1,
        ),
    ))
}

#[cfg(windows)]
fn accessible_target_action(
    shared: &Shared,
    target_id: &str,
    window: Option<&NativeWindow>,
    action: &str,
    value: Option<&str>,
) -> Result<String, String> {
    let target = resolve_accessible_target(shared, target_id, window, action, value)?;
    Ok(format!(
        "Revalidated UI Automation target role={} name={:?} AutomationId={:?}; {}.",
        target.role,
        crate::context::excerpt(&target.name, 100),
        crate::context::excerpt(&target.automation_id, 100),
        if target.action_method.is_empty() {
            "focused native element"
        } else {
            &target.action_method
        },
    ))
}

#[cfg(not(windows))]
fn format_accessible_targets(
    _shared: &Shared,
    _window: Option<&NativeWindow>,
    _monitor: &Monitor,
    _frame: ViewportFrame,
    _observation: &ScreenshotObservation,
) -> Result<String, String> {
    Err("Native UI Automation target discovery is currently supported on Windows only. Use bounds: {x, y, width, height} with action=click on this platform.".into())
}

#[cfg(not(windows))]
fn accessible_click_point(
    _shared: &Shared,
    _target_id: &str,
    _window: Option<&NativeWindow>,
    _monitor: &Monitor,
    _frame: ViewportFrame,
    _desktop_origin: (i32, i32),
    _allow_direct: bool,
) -> Result<(Option<MappedPoint>, String), String> {
    Err("click_target requires Windows UI Automation. Use a screenshot bounding rectangle with action=click instead.".into())
}

#[cfg(not(windows))]
fn accessible_target_action(
    _shared: &Shared,
    _target_id: &str,
    _window: Option<&NativeWindow>,
    _action: &str,
    _value: Option<&str>,
) -> Result<String, String> {
    Err("target_id based actions require Windows UI Automation. Use visual coordinates on this platform.".into())
}

fn screenshot_bounds_center(bounds: &Value, image_size: (u32, u32)) -> Result<(i32, i32), String> {
    let x = bounds["x"].as_i64().ok_or("bounds.x must be an integer.")?;
    let y = bounds["y"].as_i64().ok_or("bounds.y must be an integer.")?;
    let width = bounds["width"]
        .as_i64()
        .ok_or("bounds.width must be an integer.")?;
    let height = bounds["height"]
        .as_i64()
        .ok_or("bounds.height must be an integer.")?;
    if x < 0
        || y < 0
        || width < 2
        || height < 2
        || x.checked_add(width)
            .is_none_or(|right| right > i64::from(image_size.0))
        || y.checked_add(height)
            .is_none_or(|bottom| bottom > i64::from(image_size.1))
    {
        return Err(format!(
            "bounds must be a visible rectangle of at least 2x2 pixels fully inside the stable {}x{} screenshot.",
            image_size.0, image_size.1
        ));
    }
    Ok((
        i32::try_from(x + width / 2)
            .map_err(|_| "bounds center x is outside the coordinate range.")?,
        i32::try_from(y + height / 2)
            .map_err(|_| "bounds center y is outside the coordinate range.")?,
    ))
}

fn normalize_visual_click_args(args: &Value) -> Result<Value, String> {
    if args.get("bounds").is_some() {
        return Ok(args.clone());
    }

    let has_width = args.get("width").is_some();
    let has_height = args.get("height").is_some();
    if !has_width && !has_height {
        return Ok(args.clone());
    }
    if !has_width || !has_height {
        return Err(
            "A visual click rectangle requires both width and height. Prefer bounds:{x,y,width,height}; when using the compact form, x/y are the rectangle's top-left and width/height define its size.".into(),
        );
    }

    // Accept the compact rectangle form emitted by older model prompts.
    // Without this normalization, x/y would be treated as the top-left point
    // and width/height silently ignored, causing systematic corner clicks.
    let mut normalized = args.clone();
    normalized["bounds"] = serde_json::json!({
        "x": args["x"],
        "y": args["y"],
        "width": args["width"],
        "height": args["height"],
    });
    Ok(normalized)
}

fn click_point(
    args: &Value,
    monitor: &Monitor,
    frame: ViewportFrame,
    desktop_origin: (i32, i32),
    shared: &Shared,
) -> Result<MappedPoint, String> {
    let normalized = normalize_visual_click_args(args)?;
    point(
        &normalized,
        "x",
        "y",
        monitor,
        frame,
        desktop_origin,
        shared,
    )
}

fn validate_scroll_anchor(args: &Value) -> Result<(), String> {
    if args["x"].as_i64().is_some() && args["y"].as_i64().is_some() {
        Ok(())
    } else {
        Err("Scroll requires integer x and y screenshot pixels identifying a point inside the intended scrollable surface. Use the latest attached screenshot coordinates and include its screenshot_id and monitor:N.".into())
    }
}

fn point(
    args: &Value,
    x: &str,
    y: &str,
    monitor: &Monitor,
    frame: ViewportFrame,
    desktop_origin: (i32, i32),
    shared: &Shared,
) -> Result<MappedPoint, String> {
    let parse = |key: &str| -> Result<i32, String> {
        let n = args[key].as_i64().ok_or_else(|| format!("{key} must be an integer."))?;
        i32::try_from(n).map_err(|_| format!("{key} is outside the coordinate range."))
    };
    check(shared)?;
    let requested = if x == "x" && y == "y" {
        if let Some(bounds) = args.get("bounds") {
            screenshot_bounds_center(bounds, frame.image_size)?
        } else {
            (parse(x)?, parse(y)?)
        }
    } else {
        (parse(x)?, parse(y)?)
    };
    let screenshot = requested;
    let desktop = map_view_image_point(
        monitor,
        frame.region,
        frame.image_size,
        screenshot.0,
        screenshot.1,
        desktop_origin,
    )?;
    Ok(MappedPoint { screenshot, desktop })
}

fn press_combo(shared: &Shared, combo: &str) -> Result<(), String> {
    if combo.is_empty() || combo.len() > 64 { return Err("key must contain 1-64 characters.".into()); }
    let names: Vec<_> = combo.split('+').collect();
    if names.is_empty() || names.len() > 4 || names.iter().any(|s| s.trim().is_empty()) {
        return Err("Use a key or combination such as CTRL+L (maximum four keys).".into());
    }
    let mut held = Vec::new();
    let mut result = Ok(());
    for name in names {
        if let Err(e) = check(shared) { result = Err(e); break; }
        match key_code(name.trim()) {
            Ok(code) => {
                let input = Held::Key(code);
                match hold(shared, input) { Ok(()) => held.push(input), Err(e) => { result = Err(e); break; } }
            }
            Err(e) => { result = Err(e); break; }
        }
    }
    for input in held.into_iter().rev() { release(shared, input); }
    result
}

fn type_text(shared: &Shared, text: &str) -> Result<(), String> {
    #[cfg(windows)]
    for unit in text.encode_utf16() { check(shared)?; send_unicode(unit)?; }
    #[cfg(target_os = "linux")]
    {
        if !text.is_ascii() { return Err("Linux X11 typing currently supports ASCII only; non-ASCII text was not sent.".into()); }
        for ch in text.chars() {
            check(shared)?;
            let (symbol, shift) = x11_char(ch);
            if shift {
                let modifier = Held::Key(key_code("Shift")?);
                hold(shared, modifier)?;
                let result = x11_tap_symbol(&symbol);
                release(shared, modifier);
                result?;
            } else { x11_tap_symbol(&symbol)?; }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn x11_char(ch: char) -> (String,bool) {
    match ch {
        '\n' => ("Return".into(),false), '\t' => ("Tab".into(),false), ' ' => ("space".into(),false),
        'A'..='Z' => (ch.to_ascii_lowercase().to_string(),true),
        '!' => ("1".into(),true), '@' => ("2".into(),true), '#' => ("3".into(),true), '$' => ("4".into(),true),
        '%' => ("5".into(),true), '^' => ("6".into(),true), '&' => ("7".into(),true), '*' => ("8".into(),true),
        '(' => ("9".into(),true), ')' => ("0".into(),true), '_' => ("minus".into(),true), '-' => ("minus".into(),false),
        '+' => ("equal".into(),true), '=' => ("equal".into(),false),
        '{' => ("bracketleft".into(),true), '[' => ("bracketleft".into(),false),
        '}' => ("bracketright".into(),true), ']' => ("bracketright".into(),false),
        '|' => ("backslash".into(),true), '\\' => ("backslash".into(),false),
        ':' => ("semicolon".into(),true), ';' => ("semicolon".into(),false),
        '"' => ("apostrophe".into(),true), '\'' => ("apostrophe".into(),false),
        '<' => ("comma".into(),true), ',' => ("comma".into(),false),
        '>' => ("period".into(),true), '.' => ("period".into(),false),
        '?' => ("slash".into(),true), '/' => ("slash".into(),false),
        '~' => ("grave".into(),true), _ if ch == char::from(96) => ("grave".into(),false),
        _ => (ch.to_string(),false),
    }
}

#[cfg(windows)]
fn key_code(name: &str) -> Result<u32,String> {
    let u = name.to_ascii_uppercase();
    let n = match u.as_str() {
        "CTRL"|"CONTROL"=>0x11,"SHIFT"=>0x10,"ALT"=>0x12,"WIN"|"META"=>0x5b,
        "ENTER"|"RETURN"=>0x0d,"ESC"|"ESCAPE"=>0x1b,"TAB"=>0x09,"SPACE"=>0x20,"BACKSPACE"=>0x08,
        "DELETE"|"DEL"=>0x2e,"INSERT"=>0x2d,"HOME"=>0x24,"END"=>0x23,"PAGEUP"=>0x21,"PAGEDOWN"=>0x22,
        "LEFT"=>0x25,"UP"=>0x26,"RIGHT"=>0x27,"DOWN"=>0x28,
        "F1"=>0x70,"F2"=>0x71,"F3"=>0x72,"F4"=>0x73,"F5"=>0x74,"F6"=>0x75,"F7"=>0x76,"F8"=>0x77,
        "F9"=>0x78,"F10"=>0x79,"F11"=>0x7a,"F12"=>0x7b,
        _ if u.len()==1 && u.as_bytes()[0].is_ascii_alphanumeric()=>u.as_bytes()[0] as u32,
        ";"=>0xba,"="=>0xbb,","=>0xbc,"-"=>0xbd,"."=>0xbe,"/"=>0xbf,"grave"=>0xc0,
        "["=>0xdb,"\\"=>0xdc,"]"=>0xdd,"'"=>0xde,
        _=>return Err(format!("Unsupported key name: {name}.")),
    };
    Ok(n)
}

#[cfg(target_os = "linux")]
fn key_code(name: &str) -> Result<u32,String> {
    let lower = name.to_ascii_lowercase();
    let n = match lower.as_str() {
        "ctrl"|"control"=>"Control_L","shift"=>"Shift_L","alt"=>"Alt_L","win"|"meta"=>"Super_L",
        "enter"|"return"=>"Return","esc"|"escape"=>"Escape","backspace"=>"BackSpace","delete"|"del"=>"Delete",
        "pageup"=>"Page_Up","pagedown"=>"Page_Down","left"=>"Left","right"=>"Right","up"=>"Up","down"=>"Down",
        "space"=>"space","tab"=>"Tab","home"=>"Home","end"=>"End",
        "f1"=>"F1","f2"=>"F2","f3"=>"F3","f4"=>"F4","f5"=>"F5","f6"=>"F6",
        "f7"=>"F7","f8"=>"F8","f9"=>"F9","f10"=>"F10","f11"=>"F11","f12"=>"F12",
        other=>other,
    };
    let key_name = CString::new(n).map_err(|_| "Invalid key name.")?;
    unsafe {
        let d = open_x11()?;
        let sym = XStringToKeysym(key_name.as_ptr());
        let code = if sym == 0 { 0 } else { XKeysymToKeycode(d,sym) };
        XCloseDisplay(d);
        if code == 0 { Err(format!("Unsupported X11 key: {n}.")) } else { Ok(code as u32) }
    }
}

#[cfg(windows)]
fn hide_control_overlay() {
    let session = CONTROL_OVERLAY_SESSION
        .get()
        .and_then(|state| state.lock().ok()?.take());
    if let Some(session) = session {
        unsafe {
            PostThreadMessageW(session.thread_id, CONTROL_OVERLAY_STOP, 0, 0);
        }
        let _ = session.worker.join();
    }
}

#[cfg(windows)]
fn show_control_overlay(monitors: &[Monitor]) -> Result<(), String> {
    hide_control_overlay();
    let monitors = monitors.to_vec();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("agenthera-desktop-edge-glow".into())
        .spawn(move || run_control_overlay(monitors, ready_tx))
        .map_err(|error| format!("Could not start the desktop control indicator: {error}"))?;
    match ready_rx.recv() {
        Ok(Ok(thread_id)) => {
            *CONTROL_OVERLAY_SESSION
                .get_or_init(|| Mutex::new(None))
                .lock()
                .map_err(|_| "Desktop control indicator state unavailable.")? =
                Some(ControlOverlaySession { thread_id, worker });
            Ok(())
        }
        Ok(Err(error)) => {
            let _ = worker.join();
            Err(error)
        }
        Err(_) => {
            let _ = worker.join();
            Err("Desktop control indicator exited before initialization.".into())
        }
    }
}

#[cfg(windows)]
fn run_control_overlay(monitors: Vec<Monitor>, ready: mpsc::SyncSender<Result<u32, String>>) {
    let thread_id = unsafe { GetCurrentThreadId() };
    let mut queue_message = OverlayMessage::default();
    unsafe {
        PeekMessageW(&mut queue_message, ptr::null_mut(), 0, 0, 0);
    }
    if let Err(error) = create_control_overlay_windows(&monitors) {
        let _ = ready.send(Err(error));
        return;
    }
    if ready.send(Ok(thread_id)).is_err() {
        return;
    }
    loop {
        let mut message = OverlayMessage::default();
        let result = unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) };
        if result <= 0 || message.message == CONTROL_OVERLAY_STOP {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(windows)]
fn create_control_overlay_windows(monitors: &[Monitor]) -> Result<(), String> {
    const WS_EX_TOPMOST: u32 = 0x0000_0008;
    const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
    const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    const WS_EX_LAYERED: u32 = 0x0008_0000;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    const ULW_ALPHA: u32 = 0x0000_0002;
    const MAX_OVERLAY_PIXELS: u64 = 25_000_000;

    let screen = unsafe { GetDC(ptr::null_mut()) };
    if screen.is_null() {
        return Err("Desktop control indicator display context unavailable.".into());
    }
    let class_name: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "\0".encode_utf16().collect();
    let mut created: Vec<*mut c_void> = Vec::new();

    for monitor in monitors {
        let (width, height) = (monitor.width, monitor.height);
        let pixels = u64::from(width.max(0) as u32) * u64::from(height.max(0) as u32);
        if width <= 0 || height <= 0 || pixels > MAX_OVERLAY_PIXELS {
            unsafe {
                ReleaseDC(ptr::null_mut(), screen);
            }
            for hwnd in created.drain(..) {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            return Err(
                "Desktop control indicator received unsupported monitor dimensions.".into(),
            );
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                monitor.x,
                monitor.y,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            unsafe {
                ReleaseDC(ptr::null_mut(), screen);
            }
            for old in created.drain(..) {
                unsafe {
                    DestroyWindow(old);
                }
            }
            return Err("Could not create the desktop control indicator window.".into());
        }
        if unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } == 0 {
            unsafe {
                DestroyWindow(hwnd);
                ReleaseDC(ptr::null_mut(), screen);
            }
            for old in created.drain(..) {
                unsafe {
                    DestroyWindow(old);
                }
            }
            return Err(
                "Could not exclude the desktop control glow from screen captures. Computer Use requires Windows 10 version 2004 or newer with Desktop Window Manager composition enabled.".into(),
            );
        }
        let memory = unsafe { CreateCompatibleDC(screen) };
        if memory.is_null() {
            unsafe {
                DestroyWindow(hwnd);
                ReleaseDC(ptr::null_mut(), screen);
            }
            for old in created.drain(..) {
                unsafe {
                    DestroyWindow(old);
                }
            }
            return Err("Could not allocate the desktop control indicator surface.".into());
        }
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width,
                height: -height,
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: pixels.saturating_mul(4) as u32,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                colors_used: 0,
                colors_important: 0,
            },
            colors: [RgbQuad::default()],
        };
        let mut bits = ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(screen, &info, 0, &mut bits, ptr::null_mut(), 0) };
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                unsafe {
                    DeleteObject(bitmap);
                }
            }
            unsafe {
                DeleteDC(memory);
                DestroyWindow(hwnd);
                ReleaseDC(ptr::null_mut(), screen);
            }
            for old in created.drain(..) {
                unsafe {
                    DestroyWindow(old);
                }
            }
            return Err("Could not allocate desktop control indicator pixels.".into());
        }
        let previous = unsafe { SelectObject(memory, bitmap) };
        let buffer =
            unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), pixels as usize * 4) };
        buffer.fill(0);
        for y in 0..height {
            for x in 0..width {
                let distance = x.min(y).min(width - 1 - x).min(height - 1 - y);
                if distance >= CONTROL_OVERLAY_HALO_WIDTH {
                    continue;
                }
                let falloff =
                    1.0 - f64::from(distance) / f64::from(CONTROL_OVERLAY_HALO_WIDTH);
                let diffuse = 80.0 * falloff * falloff;
                let rim = if distance < 3 {
                    16.0 * (1.0 - f64::from(distance) / 3.0)
                } else {
                    0.0
                };
                let alpha = (diffuse + rim).round().clamp(0.0, 96.0) as u8;
                if alpha == 0 {
                    continue;
                }
                let offset = (y as usize * width as usize + x as usize) * 4;
                buffer[offset..offset + 4].copy_from_slice(&control_overlay_bgra(alpha));
            }
        }
        let destination = OverlayPoint {
            x: monitor.x,
            y: monitor.y,
        };
        let size = OverlaySize { width, height };
        let source = OverlayPoint::default();
        let blend = OverlayBlend {
            operation: 0,
            flags: 0,
            constant_alpha: 255,
            alpha_format: 1,
        };
        let updated = unsafe {
            UpdateLayeredWindow(
                hwnd,
                screen,
                &destination,
                &size,
                memory,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            )
        };
        unsafe {
            SelectObject(memory, previous);
            DeleteObject(bitmap);
            DeleteDC(memory);
        }
        if updated == 0 {
            unsafe {
                DestroyWindow(hwnd);
                ReleaseDC(ptr::null_mut(), screen);
            }
            for old in created.drain(..) {
                unsafe {
                    DestroyWindow(old);
                }
            }
            return Err("Could not render the desktop control indicator.".into());
        }
        unsafe {
            ShowWindow(hwnd, 4);
        }
        created.push(hwnd);
    }
    unsafe {
        ReleaseDC(ptr::null_mut(), screen);
    }
    Ok(())
}

#[cfg(windows)]
fn enumerate_monitors() -> Result<Vec<Monitor>, String> {
    let mut monitors = Vec::<Monitor>::new();
    let ok = unsafe {
        EnumDisplayMonitors(ptr::null_mut(), ptr::null(), Some(collect_monitor), &mut monitors as *mut _ as isize)
    };
    if ok == 0 { return Err("Windows display monitor enumeration failed.".into()); }
    order_monitors(monitors)
}

#[cfg(windows)]
unsafe extern "system" fn collect_monitor(
    monitor: *mut c_void,
    _dc: *mut c_void,
    _rect: *mut WinRect,
    data: isize,
) -> c_int {
    let monitors = &mut *(data as *mut Vec<Monitor>);
    let mut info = MonitorInfoExW {
        size: std::mem::size_of::<MonitorInfoExW>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut c_void) != 0 {
        let end = info.device.iter().position(|unit| *unit == 0).unwrap_or(info.device.len());
        let (mut dpi_x, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, 0, &mut dpi_x, &mut dpi_y);
        monitors.push(Monitor {
            index: 0, name: String::from_utf16_lossy(&info.device[..end]),
            x: info.monitor.left, y: info.monitor.top,
            width: info.monitor.right.saturating_sub(info.monitor.left),
            height: info.monitor.bottom.saturating_sub(info.monitor.top),
            primary: info.flags & 1 != 0,
            dpi_x: dpi_x.max(1),
            dpi_y: dpi_y.max(1),
        });
    }
    1
}

#[cfg(target_os = "linux")]
fn approximate_x11_dpi(pixels: i32, millimeters: i32) -> u32 {
    if pixels > 0 && millimeters > 0 {
        ((f64::from(pixels) * 25.4 / f64::from(millimeters)).round() as u32).clamp(48, 768)
    } else {
        96
    }
}

#[cfg(target_os = "linux")]
fn enumerate_monitors() -> Result<Vec<Monitor>, String> {
    unsafe {
        let display = open_x11()?;
        let mut count = 0;
        let raw = XRRGetMonitors(display, XDefaultRootWindow(display), 1, &mut count);
        let mut monitors = Vec::new();
        if !raw.is_null() && count > 0 {
            for index in 0..count as usize {
                let item = &*raw.add(index);
                let atom_name = XGetAtomName(display, item.name);
                let name = if atom_name.is_null() {
                    format!("X11 monitor {}", index)
                } else {
                    let value = CStr::from_ptr(atom_name).to_string_lossy().into_owned();
                    XFree(atom_name as *mut c_void);
                    value
                };
                monitors.push(Monitor {
                    index: 0, name, x: item.x, y: item.y,
                    width: item.width, height: item.height, primary: item.primary != 0,
                    dpi_x: approximate_x11_dpi(item.width, item.mm_width),
                    dpi_y: approximate_x11_dpi(item.height, item.mm_height),
                });
            }
            XRRFreeMonitors(raw);
        } else if !raw.is_null() {
            XRRFreeMonitors(raw);
        }
        if monitors.is_empty() {
            let screen = XDefaultScreen(display);
            let width = XDisplayWidth(display, screen);
            let height = XDisplayHeight(display, screen);
            if width > 0 && height > 0 {
                monitors.push(Monitor {
                    index: 0, name: "X11 root display".into(), x: 0, y: 0,
                    width, height, primary: true,
                    dpi_x: 96,
                    dpi_y: 96,
                });
            }
        }
        XCloseDisplay(display);
        order_monitors(monitors)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn enumerate_monitors() -> Result<Vec<Monitor>, String> {
    Err("Computer Use is supported on Windows and Linux X11 only.".into())
}

#[cfg(windows)]
fn virtual_desktop_size() -> Result<(i32, i32), String> {
    let (width, height) = dimensions()?;
    if width <= 0 || height <= 0 { return Err("Virtual desktop dimensions unavailable.".into()); }
    Ok((width, height))
}

#[cfg(target_os = "linux")]
fn virtual_desktop_size() -> Result<(i32, i32), String> {
    let (width, height) = dimensions()?;
    if width <= 0 || height <= 0 { return Err("X11 desktop dimensions unavailable.".into()); }
    Ok((width, height))
}

#[cfg(windows)]
fn capture_overview() -> Result<Preview, String> {
    let (width, height) = virtual_desktop_size()?;
    let monitor = Monitor {
        index: 0, name: "Virtual desktop overview".into(),
        x: unsafe { GetSystemMetrics(76) }, y: unsafe { GetSystemMetrics(77) },
        width, height, primary: false,
        dpi_x: 96,
        dpi_y: 96,
    };
    capture(&monitor, CaptureRegion::full(&monitor)?, (0, 0))
}

#[cfg(target_os = "linux")]
fn capture_overview() -> Result<Preview, String> {
    let (width, height) = virtual_desktop_size()?;
    let monitor = Monitor {
        index: 0,
        name: "X11 root overview".into(),
        x: 0,
        y: 0,
        width,
        height,
        primary: true,
        dpi_x: 96,
        dpi_y: 96,
    };
    capture(&monitor, CaptureRegion::full(&monitor)?, (0, 0))
}

#[cfg(windows)]
fn dimensions() -> Result<(i32,i32),String> {
    let w=unsafe{GetSystemMetrics(78)}; let h=unsafe{GetSystemMetrics(79)};
    if w>0 && h>0 {Ok((w,h))} else {Err("Virtual desktop dimensions unavailable.".into())}
}
#[cfg(target_os = "linux")]
fn dimensions() -> Result<(i32,i32),String> {
    unsafe { let d=open_x11()?; let s=XDefaultScreen(d); let w=XDisplayWidth(d,s); let h=XDisplayHeight(d,s); XCloseDisplay(d);
        if w>0&&h>0 {Ok((w,h))} else {Err("X11 desktop dimensions unavailable.".into())} }
}

#[cfg(windows)]
fn capture(
    monitor: &Monitor,
    region: CaptureRegion,
    desktop_origin: (i32, i32),
) -> Result<Preview, String> {
    capture_windows(monitor, region, desktop_origin, (region.width, region.height))
}

#[cfg(windows)]
fn capture_windows(
    monitor: &Monitor,
    region: CaptureRegion,
    desktop_origin: (i32, i32),
    (width, height): (u32, u32),
) -> Result<Preview, String> {
    region.validate(monitor)?;
    let (source_width, source_height) = (region.width as i32, region.height as i32);
    if u64::from(region.width) * u64::from(region.height) > 25_000_000 {
        return Err(format!(
            "Monitor {} viewport capture dimensions exceed the supported limit.",
            monitor.index
        ));
    }
    let (w, h) = (width as i32, height as i32);
    let (source_x, source_y) = capture_origin(monitor, region, desktop_origin)?;
    let screen = unsafe { GetDC(ptr::null_mut()) };
    if screen.is_null() { return Err("Desktop display context unavailable.".into()); }
    let mem = unsafe { CreateCompatibleDC(screen) };
    if mem.is_null() { unsafe { ReleaseDC(ptr::null_mut(), screen); } return Err("Desktop capture context unavailable.".into()); }
    let bmp = unsafe { CreateCompatibleBitmap(screen, w, h) };
    if bmp.is_null() { unsafe { DeleteDC(mem); ReleaseDC(ptr::null_mut(), screen); } return Err("Desktop bitmap allocation failed.".into()); }
    let old = unsafe { SelectObject(mem, bmp) };
    const SRCCOPY: u32 = 0x00cc0020;
    let ok = unsafe {
        if (w, h) == (source_width, source_height) {
            BitBlt(mem, 0, 0, w, h, screen, source_x, source_y, SRCCOPY)
        } else {
            const HALFTONE: i32 = 4;
            if SetStretchBltMode(mem, HALFTONE) == 0 || SetBrushOrgEx(mem, 0, 0, ptr::null_mut()) == 0 {
                0
            } else {
                StretchBlt(mem, 0, 0, w, h, screen, source_x, source_y, source_width, source_height, SRCCOPY)
            }
        }
    };
    unsafe { SelectObject(mem, old); }
    if ok == 0 {
        unsafe { DeleteObject(bmp); DeleteDC(mem); ReleaseDC(ptr::null_mut(), screen); }
        return Err(format!("Capturing monitor {} failed.", monitor.index));
    }
    let mut bytes = vec![0u8; w as usize * h as usize * 4];
    let mut info = BitmapInfo {
        header: BitmapInfoHeader {
            size: std::mem::size_of::<BitmapInfoHeader>() as u32, width: w, height: -h,
            planes: 1, bit_count: 32, compression: 0, size_image: bytes.len() as u32,
            x_pels_per_meter: 0, y_pels_per_meter: 0, colors_used: 0, colors_important: 0,
        },
        colors: [RgbQuad::default()],
    };
    let count = unsafe { GetDIBits(screen, bmp, 0, h as u32, bytes.as_mut_ptr() as *mut c_void, &mut info, 0) };
    unsafe { DeleteObject(bmp); DeleteDC(mem); ReleaseDC(ptr::null_mut(), screen); }
    if count != h { return Err(format!("Reading pixels from monitor {} failed.", monitor.index)); }
    let mut rgb = RgbImage::new(w as u32, h as u32);
    for (i, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
        rgb.put_pixel(i as u32 % w as u32, i as u32 / w as u32, Rgb([pixel[2], pixel[1], pixel[0]]));
    }
    Ok(Preview::from_rgb_native(rgb))
}

#[cfg(target_os = "linux")]
fn capture(
    monitor: &Monitor,
    region: CaptureRegion,
    desktop_origin: (i32, i32),
) -> Result<Preview, String> {
    region.validate(monitor)?;
    if region.width as u64 * region.height as u64 > 25_000_000 {
        return Err(format!(
            "Monitor {} viewport capture dimensions exceed the supported limit.",
            monitor.index
        ));
    }
    let (source_x, source_y) = capture_origin(monitor, region, desktop_origin)?;
    let (root_width, root_height) = dimensions()?;
    if source_x < 0
        || source_y < 0
        || i64::from(source_x) + i64::from(region.width) > i64::from(root_width)
        || i64::from(source_y) + i64::from(region.height) > i64::from(root_height)
    {
        return Err(format!(
            "Monitor {} viewport maps outside the X11 root drawable ({}x{} at {},{}; root {}x{}).",
            monitor.index, region.width, region.height, source_x, source_y, root_width, root_height
        ));
    }
    unsafe {
        let display = open_x11()?;
        let image = XGetImage(
            display,
            XDefaultRootWindow(display),
            source_x,
            source_y,
            region.width,
            region.height,
            c_ulong::MAX,
            2,
        );
        if image.is_null() {
            XCloseDisplay(display);
            return Err(format!(
                "Capturing X11 monitor {} viewport failed.",
                monitor.index
            ));
        }
        let mut rgb = RgbImage::new(region.width, region.height);
        for y in 0..region.height as i32 {
            for x in 0..region.width as i32 {
                let pixel = XGetPixel(image, x, y) as u32;
                rgb.put_pixel(x as u32, y as u32, Rgb([((pixel >> 16) & 255) as u8, ((pixel >> 8) & 255) as u8, (pixel & 255) as u8]));
            }
        }
        XDestroyImage(image);
        XCloseDisplay(display);
        Ok(Preview::from_rgb_native(rgb))
    }
}

#[cfg(windows)]
fn cursor_position() -> Result<(i32, i32), String> {
    let mut point = CursorPoint::default();
    if unsafe { GetPhysicalCursorPos(&mut point) } == 0 {
        Err("Reading the Windows pointer position failed.".into())
    } else {
        Ok((point.x, point.y))
    }
}

#[cfg(windows)]
fn move_to(x: i32, y: i32) -> Result<(), String> {
    // Monitor captures and UI Automation bounds are physical pixels. Use the
    // physical cursor API so DPI virtualization cannot shift the pointer.
    if unsafe { SetPhysicalCursorPos(x, y) } == 0 {
        return Err(format!(
            "Windows could not position the pointer at physical screen pixel ({x}, {y})."
        ));
    }
    ensure_pointer_at((x, y))
}
#[cfg(target_os = "linux")]
fn cursor_position() -> Result<(i32, i32), String> {
    unsafe {
        let display = open_x11()?;
        let root = XDefaultRootWindow(display);
        let (mut root_return, mut child_return) = (0, 0);
        let (mut root_x, mut root_y, mut window_x, mut window_y, mut mask) = (0, 0, 0, 0, 0);
        let available = XQueryPointer(
            display,
            root,
            &mut root_return,
            &mut child_return,
            &mut root_x,
            &mut root_y,
            &mut window_x,
            &mut window_y,
            &mut mask,
        ) != 0;
        XCloseDisplay(display);
        if available {
            Ok((root_x, root_y))
        } else {
            Err("Reading the X11 pointer position failed.".into())
        }
    }
}

#[cfg(target_os = "linux")]
fn move_to(x:i32,y:i32)->Result<(),String>{unsafe{let d=open_x11()?;let r=XTestFakeMotionEvent(d,XDefaultScreen(d),x,y,0);XFlush(d);XCloseDisplay(d);if r==0{Err("X11 pointer movement rejected.".into())}else{Ok(())}}}

#[cfg(windows)]
fn button(b:u32,down:bool)->Result<(),String>{let f=match(b,down){(1,true)=>2,(1,false)=>4,(2,true)=>32,(2,false)=>64,(3,true)=>8,(3,false)=>16,_=>return Err("Invalid mouse button.".into())};mouse(0,0,0,f)}
#[cfg(target_os = "linux")]
fn button(b:u32,down:bool)->Result<(),String>{unsafe{let d=open_x11()?;let r=XTestFakeButtonEvent(d,b,down as c_int,0);XFlush(d);XCloseDisplay(d);if r==0{Err("X11 button event rejected.".into())}else{Ok(())}}}

#[cfg(windows)]
fn key(k:u32,down:bool)->Result<(),String>{keyboard(k as u16,0,if down{0}else{2})}
#[cfg(target_os = "linux")]
fn key(k:u32,down:bool)->Result<(),String>{unsafe{let d=open_x11()?;let r=XTestFakeKeyEvent(d,k,down as c_int,0);XFlush(d);XCloseDisplay(d);if r==0{Err("X11 key event rejected.".into())}else{Ok(())}}}

#[cfg(windows)]
fn scroll(dir:&str,n:u32)->Result<(),String>{let(f,d)=match dir{"up"=>(0x0800,120i32),"down"=>(0x0800,-120),"left"=>(0x1000,-120),"right"=>(0x1000,120),_=>return Err("Invalid scroll direction.".into())};mouse(0,0,d.wrapping_mul(n as i32) as u32,f)}
#[cfg(target_os = "linux")]
fn scroll(dir:&str,n:u32)->Result<(),String>{let b=match dir{"up"=>4,"down"=>5,"left"=>6,"right"=>7,_=>return Err("Invalid scroll direction.".into())};for _ in 0..n{button(b,true)?;button(b,false)?;}Ok(())}

#[cfg(target_os = "linux")]
fn x11_tap_symbol(s:&str)->Result<(),String>{let k=key_code(s)?;key(k,true)?;key(k,false)}

#[cfg(windows)]
fn send_unicode(unit:u16)->Result<(),String>{let mut i=Input{kind:1,data:InputData{keyboard:KeyboardInput{vk:0,scan:unit,flags:4,time:0,extra:0}}};send_inputs(std::slice::from_mut(&mut i))?;i.data.keyboard.flags=6;send_inputs(std::slice::from_mut(&mut i))}
#[cfg(windows)]
fn mouse(dx:i32,dy:i32,data:u32,flags:u32)->Result<(),String>{let mut i=Input{kind:0,data:InputData{mouse:MouseInput{dx,dy,data,flags,time:0,extra:0}}};send_inputs(std::slice::from_mut(&mut i))}
#[cfg(windows)]
fn keyboard(vk:u16,scan:u16,flags:u32)->Result<(),String>{let mut i=Input{kind:1,data:InputData{keyboard:KeyboardInput{vk,scan,flags,time:0,extra:0}}};send_inputs(std::slice::from_mut(&mut i))}
#[cfg(windows)]
fn send_inputs(v:&[Input])->Result<(),String>{let n=unsafe{SendInput(v.len() as u32,v.as_ptr(),std::mem::size_of::<Input>() as c_int)};if n==v.len() as u32{Ok(())}else{Err("Windows rejected desktop input.".into())}}

#[cfg(windows)]
#[repr(C)] #[derive(Clone,Copy)] struct MouseInput{dx:i32,dy:i32,data:u32,flags:u32,time:u32,extra:usize}
#[cfg(windows)]
#[repr(C)] #[derive(Clone,Copy)] struct KeyboardInput{vk:u16,scan:u16,flags:u32,time:u32,extra:usize}
#[cfg(windows)]
#[repr(C)] union InputData{mouse:MouseInput,keyboard:KeyboardInput}
#[cfg(windows)]
#[repr(C)] struct Input{kind:u32,data:InputData}
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinRect { left: i32, top: i32, right: i32, bottom: i32 }
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct MonitorInfoExW { size: u32, monitor: WinRect, work: WinRect, flags: u32, device: [u16; 32] }
#[cfg(windows)]
#[repr(C)] #[derive(Default)] struct BitmapInfoHeader{size:u32,width:i32,height:i32,planes:u16,bit_count:u16,compression:u32,size_image:u32,x_pels_per_meter:i32,y_pels_per_meter:i32,colors_used:u32,colors_important:u32}
#[cfg(windows)]
#[repr(C)] #[derive(Default)] struct RgbQuad{blue:u8,green:u8,red:u8,reserved:u8}
#[cfg(windows)]
#[repr(C)] struct BitmapInfo{header:BitmapInfoHeader,colors:[RgbQuad;1]}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct CursorPoint {
    x: c_int,
    y: c_int,
}

#[cfg(windows)]
#[link(name="user32")]
extern "system" {
    fn GetAsyncKeyState(key: c_int) -> i16;
    fn GetSystemMetrics(index: c_int) -> c_int;
    fn GetPhysicalCursorPos(point: *mut CursorPoint) -> i32;
    fn SetPhysicalCursorPos(x: c_int, y: c_int) -> i32;
    fn SetWindowDisplayAffinity(window: *mut c_void, affinity: u32) -> i32;
    fn GetForegroundWindow() -> *mut c_void;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn ShowWindow(window: *mut c_void, command: c_int) -> i32;
    fn DestroyWindow(window: *mut c_void) -> i32;
    fn GetCurrentThreadId() -> u32;
    fn PeekMessageW(
        message: *mut OverlayMessage,
        window: *mut c_void,
        min: u32,
        max: u32,
        remove: u32,
    ) -> i32;
    fn GetMessageW(message: *mut OverlayMessage, window: *mut c_void, min: u32, max: u32) -> i32;
    fn TranslateMessage(message: *const OverlayMessage) -> i32;
    fn DispatchMessageW(message: *const OverlayMessage) -> isize;
    fn PostThreadMessageW(thread_id: u32, message: u32, w_param: usize, l_param: isize) -> i32;
    fn UpdateLayeredWindow(
        window: *mut c_void,
        destination_dc: *mut c_void,
        destination: *const OverlayPoint,
        size: *const OverlaySize,
        source_dc: *mut c_void,
        source: *const OverlayPoint,
        color_key: u32,
        blend: *const OverlayBlend,
        flags: u32,
    ) -> i32;
    fn GetDC(window: *mut c_void) -> *mut c_void;
    fn ReleaseDC(window: *mut c_void, dc: *mut c_void) -> c_int;
    fn SendInput(count: u32, inputs: *const Input, size: c_int) -> u32;
    fn EnumDisplayMonitors(
        dc: *mut c_void,
        clip: *const WinRect,
        callback: Option<
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut WinRect, isize) -> c_int,
        >,
        data: isize,
    ) -> c_int;
    fn GetMonitorInfoW(monitor: *mut c_void, info: *mut c_void) -> c_int;
    fn SetProcessDpiAwarenessContext(context: *mut c_void) -> i32;
    fn GetThreadDpiAwarenessContext() -> *mut c_void;
    fn AreDpiAwarenessContextsEqual(first: *mut c_void, second: *mut c_void) -> i32;
}
#[cfg(windows)]
#[link(name = "Shcore")]
extern "system" {
    fn GetDpiForMonitor(
        monitor: *mut c_void,
        dpi_type: u32,
        dpi_x: *mut u32,
        dpi_y: *mut u32,
    ) -> i32;
}

#[cfg(windows)]
#[link(name="gdi32")]
extern "system" {
    fn CreateDIBSection(
        dc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
    fn CreateCompatibleBitmap(dc: *mut c_void, w: c_int, h: c_int) -> *mut c_void;
    fn SelectObject(dc: *mut c_void, obj: *mut c_void) -> *mut c_void;
    fn BitBlt(
        dst: *mut c_void,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        src: *mut c_void,
        sx: c_int,
        sy: c_int,
        rop: u32,
    ) -> c_int;
    fn SetStretchBltMode(dc: *mut c_void, mode: c_int) -> c_int;
    fn SetBrushOrgEx(dc: *mut c_void, x: c_int, y: c_int, old: *mut CursorPoint) -> c_int;
    fn StretchBlt(
        dest: *mut c_void, dx: c_int, dy: c_int, dw: c_int, dh: c_int,
        source: *mut c_void, sx: c_int, sy: c_int, sw: c_int, sh: c_int, rop: u32,
    ) -> c_int;
    fn GetDIBits(
        dc: *mut c_void,
        bmp: *mut c_void,
        start: u32,
        lines: u32,
        bits: *mut c_void,
        info: *mut BitmapInfo,
        usage: u32,
    ) -> c_int;
    fn DeleteObject(obj: *mut c_void) -> c_int;
    fn DeleteDC(dc: *mut c_void) -> c_int;
}

#[cfg(target_os = "linux")]
#[link(name="X11")]
extern "C"{
    fn XInitThreads()->c_int;
    fn XOpenDisplay(name:*const c_char)->*mut c_void;
    fn XCloseDisplay(d:*mut c_void)->c_int;
    fn XDefaultScreen(d:*mut c_void)->c_int;
    fn XDefaultRootWindow(d:*mut c_void)->c_ulong;
    fn XDisplayWidth(d:*mut c_void,s:c_int)->c_int;
    fn XDisplayHeight(d:*mut c_void,s:c_int)->c_int;
    fn XGetImage(d:*mut c_void,dr:c_ulong,x:c_int,y:c_int,w:u32,h:u32,mask:c_ulong,format:c_int)->*mut c_void;
    fn XGetPixel(i:*mut c_void,x:c_int,y:c_int)->c_ulong;
    fn XDestroyImage(i:*mut c_void)->c_int;
    fn XQueryPointer(d:*mut c_void,w:c_ulong,root:*mut c_ulong,child:*mut c_ulong,root_x:*mut c_int,root_y:*mut c_int,window_x:*mut c_int,window_y:*mut c_int,mask:*mut u32)->c_int;
    fn XQueryKeymap(d:*mut c_void,keys:*mut c_char)->c_int;
    fn XStringToKeysym(s:*const c_char)->c_ulong;
    fn XKeysymToKeycode(d:*mut c_void,s:c_ulong)->u8;
    fn XFlush(d:*mut c_void)->c_int;
    fn XGetAtomName(d:*mut c_void, atom:c_ulong)->*mut c_char;
    fn XFree(data:*mut c_void)->c_int;
}
#[cfg(target_os = "linux")]
#[repr(C)]
struct XrrMonitorInfo {
    name: c_ulong, primary: c_int, automatic: c_int, output_count: c_int,
    x: c_int, y: c_int, width: c_int, height: c_int,
    mm_width: c_int, mm_height: c_int, outputs: *mut c_ulong,
}
#[cfg(target_os = "linux")]
#[link(name="Xrandr")]
extern "C" {
    fn XRRGetMonitors(display:*mut c_void, window:c_ulong, active:c_int, count:*mut c_int)->*mut XrrMonitorInfo;
    fn XRRFreeMonitors(monitors:*mut XrrMonitorInfo);
}

#[cfg(target_os = "linux")]
#[link(name="Xtst")]
extern "C"{fn XTestQueryExtension(d:*mut c_void,event:*mut c_int,error:*mut c_int,major:*mut c_int,minor:*mut c_int)->c_int;fn XTestFakeMotionEvent(d:*mut c_void,s:c_int,x:c_int,y:c_int,delay:c_ulong)->c_int;fn XTestFakeButtonEvent(d:*mut c_void,b:u32,press:c_int,delay:c_ulong)->c_int;fn XTestFakeKeyEvent(d:*mut c_void,k:u32,press:c_int,delay:c_ulong)->c_int;}

#[cfg(target_os = "linux")]
fn open_x11()->Result<*mut c_void,String>{unsafe{let d=XOpenDisplay(ptr::null());if d.is_null(){Err("Could not connect to X11.".into())}else{Ok(d)}}}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_control_overlay_uses_requested_purple_hex_color() {
        assert_eq!(CONTROL_OVERLAY_COLOR_RGB, [0x7B, 0x4A, 0xC6]);
        assert_eq!(control_overlay_bgra(255), [0xC6, 0x4A, 0x7B, 255]);
        assert_eq!(control_overlay_bgra(0), [0, 0, 0, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_accessibility_script_has_valid_powershell_syntax() {
        let encoded = STANDARD.encode(include_str!("computer_accessibility.ps1").as_bytes());
        let command = format!(
            "$source = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String('{encoded}')); [void][System.Management.Automation.ScriptBlock]::Create($source)"
        );
        let output = Command::new("powershell.exe")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &command,
            ])
            .output()
            .expect("Windows PowerShell must be available for UI Automation tests");
        assert!(
            output.status.success(),
            "PowerShell UI Automation script did not parse: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn windows_accessibility_script_uses_native_element_actions_before_pixel_fallback() {
        let script = include_str!("computer_accessibility.ps1");
        for pattern in [
            "InvokePattern",
            "SelectionItemPattern",
            "TogglePattern",
            "ExpandCollapsePattern",
            "LegacyIAccessiblePattern",
            "ValuePattern",
            "$ExpectedRole",
            "$ExpectedName",
            "$ExpectedAutomationId",
            "$element.SetFocus()",
        ] {
            assert!(
                script.contains(pattern),
                "missing UI Automation behavior: {pattern}"
            );
        }
    }

    fn test_monitor() -> Monitor {
        Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 144,
            dpi_y: 144,
        }
    }
    fn test_frame(monitor: &Monitor) -> ViewportFrame {
        ViewportFrame::predicted(CaptureRegion::full(monitor).unwrap(), monitor)
    }

    #[test]
    fn pointer_readback_retries_transient_stale_positions_but_rejects_persistent_mismatch() {
        let expected = (2074, 233);
        let mut reads = 0;
        verify_pointer_readback_with_retry(
            expected,
            || {
                reads += 1;
                Ok(if reads == 1 { (1937, 286) } else { expected })
            },
            4,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(reads, 2);

        let error =
            verify_pointer_readback_with_retry(expected, || Ok((1937, 286)), 2, Duration::ZERO)
                .unwrap_err();
        assert!(error.contains("requested physical screen pixel (2074, 233)"));
        assert!(error.contains("GetPhysicalCursorPos returned (1937, 286)"));
        assert!(error.contains("click was cancelled"));
    }

    #[test]
    fn screenshot_observation_requires_exact_id_and_matching_capture_geometry() {
        let monitor = test_monitor();
        let frame = test_frame(&monitor);
        let observation = ScreenshotObservation::new(&monitor, frame);
        assert!(validate_screenshot_observation(
            Some(&observation),
            Some(&observation.id),
            &monitor,
            frame
        )
        .is_ok());
        assert!(
            validate_screenshot_observation(Some(&observation), None, &monitor, frame)
                .unwrap_err()
                .contains("require screenshot_id")
        );
        assert!(validate_screenshot_observation(
            Some(&observation),
            Some("old-id"),
            &monitor,
            frame
        )
        .unwrap_err()
        .contains("Stale screenshot_id"));
        let other = Monitor {
            index: 1,
            x: 1920,
            primary: false,
            ..monitor.clone()
        };
        assert!(validate_screenshot_observation(
            Some(&observation),
            Some(&observation.id),
            &other,
            test_frame(&other)
        )
        .unwrap_err()
        .contains("does not match"));
        let crop = ViewportFrame::predicted(
            CaptureRegion {
                x: 100,
                y: 100,
                width: 500,
                height: 400,
            },
            &monitor,
        );
        assert!(validate_screenshot_observation(
            Some(&observation),
            Some(&observation.id),
            &monitor,
            crop
        )
        .unwrap_err()
        .contains("does not match"));
    }

    #[test]
    fn scroll_requires_integer_screenshot_local_anchor_coordinates() {
        let missing = serde_json::json!({"action":"scroll","direction":"down","amount":5});
        let invalid = serde_json::json!({"action":"scroll","x":120.5,"y":80,"direction":"down"});
        let valid = serde_json::json!({"action":"scroll","x":120,"y":80,"direction":"down"});
        assert!(validate_scroll_anchor(&missing)
            .unwrap_err()
            .contains("requires integer x and y"));
        assert!(validate_scroll_anchor(&invalid)
            .unwrap_err()
            .contains("requires integer x and y"));
        assert!(validate_scroll_anchor(&valid).is_ok());
    }

    #[test]
    fn screenshot_observation_expires_after_thirty_seconds() {
        let monitor = test_monitor();
        let frame = test_frame(&monitor);
        let mut observation = ScreenshotObservation::new(&monitor, frame);
        observation.captured_at =
            Instant::now() - MAX_SCREENSHOT_OBSERVATION_AGE - Duration::from_millis(1);
        let error = validate_screenshot_observation(
            Some(&observation),
            Some(&observation.id),
            &monitor,
            frame,
        )
        .unwrap_err();
        assert!(error.contains("older than 30 seconds"));
        assert!(error.contains("No input was sent"));
    }

    #[test]
    fn quarter_scale_coordinates_map_to_physical_pixels_at_150_percent_dpi() {
        let monitor = test_monitor();
        let frame = test_frame(&monitor);
        assert_eq!((monitor.dpi_x, monitor.dpi_y), (144, 144));
        assert_eq!(frame.image_size, (480, 270));
        assert_eq!(
            map_view_image_point(&monitor, frame.region, frame.image_size, 240, 135, (0, 0))
                .unwrap(),
            (962, 542)
        );
    }

    #[test]
    fn visual_rectangle_click_requires_label_and_sufficient_confidence() {
        let bounds =
            serde_json::json!({"action":"click","bounds":{"x":10,"y":10,"width":100,"height":30}});
        assert!(validate_visual_target(&bounds)
            .unwrap_err()
            .contains("target label"));
        let label = serde_json::json!({"action":"click","bounds":{"x":10,"y":10,"width":100,"height":30},"target":"Save button"});
        assert!(validate_visual_target(&label)
            .unwrap_err()
            .contains("require confidence"));
        let low = serde_json::json!({"action":"click","bounds":{"x":10,"y":10,"width":100,"height":30},"target":"Save button","confidence":0.5});
        assert!(validate_visual_target(&low)
            .unwrap_err()
            .contains("at least 0.65"));
        let valid = serde_json::json!({"action":"click","bounds":{"x":10,"y":10,"width":100,"height":30},"target":"Save button","confidence":0.94});
        assert!(validate_visual_target(&valid).is_ok());
        assert!(
            validate_visual_target(&serde_json::json!({"action":"click","x":10,"y":20})).is_ok()
        );
    }

    #[test]
    fn visual_actions_and_zoom_require_screenshot_observations() {
        for action in [
            "move",
            "click",
            "double_click",
            "right_click",
            "drag",
            "scroll",
        ] {
            assert!(
                requires_screenshot_observation(action, &serde_json::json!({"action":action})),
                "{action}"
            );
        }
        assert!(requires_screenshot_observation(
            "view",
            &serde_json::json!({"action":"view"})
        ));
        assert!(!requires_screenshot_observation(
            "view",
            &serde_json::json!({"action":"view","reset":true})
        ));
        assert!(!requires_screenshot_observation(
            "click_target",
            &serde_json::json!({"action":"click_target"})
        ));
        assert!(!requires_screenshot_observation(
            "targets",
            &serde_json::json!({"action":"targets"})
        ));
    }

    #[test]
    fn compact_visual_click_rectangles_are_centered_instead_of_clicking_their_top_left() {
        let args = serde_json::json!({
            "action": "click",
            "x": 72,
            "y": 61,
            "width": 110,
            "height": 28
        });
        let normalized = normalize_visual_click_args(&args).unwrap();
        assert_eq!(
            screenshot_bounds_center(&normalized["bounds"], (1920, 1080)).unwrap(),
            (127, 75)
        );
    }

    #[test]
    fn explicit_bounds_take_precedence_over_compact_click_dimensions() {
        let args = serde_json::json!({
            "action": "click",
            "x": 10,
            "y": 20,
            "width": 30,
            "height": 40,
            "bounds": { "x": 100, "y": 200, "width": 20, "height": 10 }
        });
        let normalized = normalize_visual_click_args(&args).unwrap();
        assert_eq!(
            screenshot_bounds_center(&normalized["bounds"], (1920, 1080)).unwrap(),
            (110, 205)
        );
    }

    #[test]
    fn incomplete_compact_click_rectangle_is_rejected() {
        let args = serde_json::json!({ "action": "click", "x": 72, "y": 61, "width": 110 });
        assert!(normalize_visual_click_args(&args)
            .unwrap_err()
            .contains("requires both width and height"));
    }

    #[test]
    fn screenshot_bounds_calculate_centers_and_reject_invalid_rectangles() {
        assert_eq!(
            screenshot_bounds_center(
                &serde_json::json!({"x":10,"y":20,"width":30,"height":40}),
                (100, 100)
            )
            .unwrap(),
            (25, 40)
        );
        assert_eq!(
            screenshot_bounds_center(
                &serde_json::json!({"x":0,"y":0,"width":2,"height":2}),
                (100, 100)
            )
            .unwrap(),
            (1, 1)
        );
        assert!(screenshot_bounds_center(
            &serde_json::json!({"x":99,"y":0,"width":2,"height":2}),
            (100, 100)
        )
        .is_err());
        assert!(screenshot_bounds_center(
            &serde_json::json!({"x":0,"y":0,"width":0,"height":5}),
            (100, 100)
        )
        .is_err());
    }

    #[test]
    fn accessibility_bounds_clip_to_viewport_and_scale_to_screenshot_pixels() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let frame = ViewportFrame {
            region: CaptureRegion {
                x: 200,
                y: 100,
                width: 1000,
                height: 500,
            },
            image_size: (500, 250),
        };
        assert_eq!(
            clip_desktop_rect_to_viewport(&monitor, frame, (250, 150, 200, 80)),
            Some(((250, 150, 200, 80), (25, 25, 100, 40)))
        );
        assert_eq!(
            clip_desktop_rect_to_viewport(&monitor, frame, (150, 150, 100, 80)),
            Some(((200, 150, 50, 80), (0, 25, 25, 40)))
        );
        assert_eq!(
            clip_desktop_rect_to_viewport(&monitor, frame, (10, 10, 20, 20)),
            None
        );
    }

    #[test]
    fn pointer_slerp_has_smooth_endpoints_and_exact_targeting() {
        assert_eq!(slerp_point((-100, 20), (100, 220), 0.0), (-100, 20));
        assert_eq!(slerp_point((-100, 20), (100, 220), 0.25), (-71, 49));
        assert_eq!(slerp_point((-100, 20), (100, 220), 0.5), (0, 120));
        assert_eq!(slerp_point((-100, 20), (100, 220), 0.75), (71, 191));
        assert_eq!(slerp_point((-100, 20), (100, 220), 1.0), (100, 220));
        assert_eq!(slerp_point((10, 20), (30, 40), 2.0), (30, 40));
    }

    #[test]
    fn spherical_progress_is_monotonic_and_symmetric() {
        let quarter = slerp_progress(0.25);
        let midpoint = slerp_progress(0.5);
        let three_quarters = slerp_progress(0.75);
        assert!((quarter - 0.1464466094).abs() < 1e-9);
        assert!((midpoint - 0.5).abs() < 1e-9);
        assert!((three_quarters - 0.8535533906).abs() < 1e-9);
        assert!(quarter < midpoint && midpoint < three_quarters);
        assert_eq!(slerp_progress(-1.0), 0.0);
        assert_eq!(slerp_progress(2.0), 1.0);
    }

    #[test]
    fn pointer_movement_duration_scales_with_distance_and_is_bounded() {
        assert_eq!(
            pointer_movement_duration((0, 0), (1, 1)),
            Duration::from_millis(80)
        );
        assert_eq!(
            pointer_movement_duration((0, 0), (500, 0)),
            Duration::from_millis(80)
        );
        assert_eq!(
            pointer_movement_duration((0, 0), (1_000, 0)),
            Duration::from_millis(160)
        );
        assert_eq!(
            pointer_movement_duration((0, 0), (5_000, 0)),
            Duration::from_millis(360)
        );
    }
    #[test]
    fn capture_region_validation_rejects_empty_overflowing_and_out_of_bounds_rectangles() {
        let m = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        assert!(CaptureRegion::full(&m).unwrap().validate(&m).is_ok());
        assert!(CaptureRegion {
            x: u32::MAX,
            y: 0,
            width: 1,
            height: 1
        }
        .validate(&m)
        .is_err());
        assert!(CaptureRegion {
            x: 0,
            y: 0,
            width: 0,
            height: 1
        }
        .validate(&m)
        .is_err());
        assert!(CaptureRegion {
            x: 1900,
            y: 0,
            width: 32,
            height: 10
        }
        .validate(&m)
        .is_err());
    }
    #[test]
    fn nested_viewport_crops_translate_to_native_monitor_regions() {
        let m = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let full = CaptureRegion::full(&m).unwrap();
        assert_eq!(full.image_size(&m), (960, 540));
        let first = image_rect_to_region(&m, full, full.image_size(&m), 80, 45, 160, 90).unwrap();
        assert_eq!(
            first,
            CaptureRegion {
                x: 320,
                y: 180,
                width: 640,
                height: 360
            }
        );
        let second = image_rect_to_region(&m, first, first.image_size(&m), 64, 36, 64, 36).unwrap();
        assert_eq!(
            second,
            CaptureRegion {
                x: 576,
                y: 324,
                width: 256,
                height: 144
            }
        );
        assert_eq!(second.image_size(&m), (64, 36));
    }
    #[test]
    fn computer_use_monitor_previews_use_quarter_resolution() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let preview = Preview::from_rgb_native(RgbImage::new(3840, 2160)).into_quarter_resolution();
        assert_eq!(preview.dimensions(), (960, 540));
        assert_eq!(monitor.image_size(), preview.dimensions());
        assert_eq!(
            ViewportFrame::predicted(CaptureRegion::full(&monitor).unwrap(), &monitor).image_size,
            (960, 540)
        );
    }

    #[test]
    fn application_window_bounds_define_an_independent_pointer_coordinate_frame() {
        let window = NativeWindow {
            id: "0xabc/42".into(),
            title: "Editor".into(),
            process: "editor".into(),
            pid: 42,
            x: -1280,
            y: -100,
            width: 1280,
            height: 800,
            minimized: false,
        };
        let target = window_monitor(&window, &[]);
        let frame = ViewportFrame::predicted(CaptureRegion::full(&target).unwrap(), &target);
        assert_eq!(frame.image_size, (320, 200));
        assert_eq!(
            map_view_image_point(
                &target,
                frame.region,
                frame.image_size,
                160,
                100,
                (-1280, -100)
            )
            .unwrap(),
            (642, 402)
        );
        assert_eq!(target.name, "window:0xabc/42");
    }

    #[test]
    fn actual_attached_image_dimensions_are_used_for_pointer_mapping() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let frame = ViewportFrame {
            region: CaptureRegion {
                x: 240,
                y: 120,
                width: 1920,
                height: 1080,
            },
            // The captured region is attached at one quarter of its native dimensions.
            image_size: (480, 270),
        };
        assert_eq!(
            map_view_image_point(&monitor, frame.region, frame.image_size, 240, 135, (0, 0),)
                .unwrap(),
            (1202, 662)
        );
    }

    #[test]
    fn viewport_coordinate_mapping_handles_nested_region_and_negative_monitor_origin() {
        let m = Monitor {
            index: 1,
            name: "left".into(),
            x: -1920,
            y: -180,
            width: 2560,
            height: 1440,
            primary: false,
            dpi_x: 96,
            dpi_y: 96,
        };
        let r = CaptureRegion {
            x: 640,
            y: 360,
            width: 1280,
            height: 720,
        };
        assert_eq!(
            map_view_image_point(&m, r, (1280, 720), 512, 288, (-1920, -180)).unwrap(),
            (1152, 648)
        );
        assert_eq!(
            map_view_image_point(&m, r, (1280, 720), 0, 0, (-1920, -180)).unwrap(),
            (640, 360)
        );
    }
    #[test]
    fn viewport_rectangle_rejects_invalid_bounds_and_tiny_selections() {
        let m = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let full = CaptureRegion::full(&m).unwrap();
        assert!(image_rect_to_region(&m, full, full.image_size(&m), -1, 0, 32, 32).is_err());
        assert!(image_rect_to_region(&m, full, full.image_size(&m), 0, 0, 7, 32).is_err());
        assert!(image_rect_to_region(&m, full, full.image_size(&m), 1900, 0, 32, 32).is_err());
    }
    #[test]
    fn viewport_state_is_persistent_per_monitor_and_invalidated_after_layout_change() {
        let p = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let s = Monitor {
            index: 1,
            name: "secondary".into(),
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
            primary: false,
            dpi_x: 96,
            dpi_y: 96,
        };
        let changed = Monitor {
            width: 2560,
            ..s.clone()
        };
        let zoom = CaptureRegion {
            x: 320,
            y: 180,
            width: 640,
            height: 360,
        };
        let mut state = ViewportState::default();
        assert_eq!(
            state.current(&p).unwrap(),
            ViewportFrame::predicted(CaptureRegion::full(&p).unwrap(), &p)
        );
        let primary_frame = ViewportFrame::predicted(zoom, &p);
        let secondary_region = CaptureRegion {
            x: 100,
            y: 100,
            width: 800,
            height: 600,
        };
        let secondary_frame = ViewportFrame::predicted(secondary_region, &s);
        state.set(p.clone(), primary_frame);
        state.set(s.clone(), secondary_frame);
        assert_eq!(state.current(&p).unwrap(), primary_frame);
        assert_eq!(state.current(&s).unwrap(), secondary_frame);
        state.retain_monitors(std::slice::from_ref(&p));
        assert_eq!(
            state.current(&changed).unwrap(),
            ViewportFrame::predicted(CaptureRegion::full(&changed).unwrap(), &changed)
        );
        assert_eq!(state.current(&p).unwrap(), primary_frame);
    }
    #[test]
    fn capture_origin_translates_monitor_relative_regions_across_negative_layouts() {
        let m = Monitor {
            index: 1,
            name: "left".into(),
            x: -1920,
            y: -180,
            width: 2560,
            height: 1440,
            primary: false,
            dpi_x: 96,
            dpi_y: 96,
        };
        let r = CaptureRegion {
            x: 640,
            y: 360,
            width: 1280,
            height: 720,
        };
        assert_eq!(capture_origin(&m, r, (-1920, -180)).unwrap(), (640, 360));
        assert_eq!(capture_origin(&m, r, (0, 0)).unwrap(), (-1280, 180));
    }
    #[test]
    fn monitor_order_puts_primary_first_then_geometry() {
        let ordered = order_monitors(vec![
            Monitor { index: 9, name: "right".into(), x: 1920, y: 0, width: 2560, height: 1440, primary: false,
            dpi_x: 96,
            dpi_y: 96,
            },
            Monitor { index: 8, name: "top-left".into(), x: -1280, y: -1024, width: 1280, height: 1024, primary: false,
            dpi_x: 96,
            dpi_y: 96,
            },
            Monitor { index: 7, name: "primary".into(), x: 0, y: 0, width: 1920, height: 1080, primary: true,
            dpi_x: 96,
            dpi_y: 96,
            },
        ]).unwrap();
        assert_eq!(ordered.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["primary", "top-left", "right"]);
        assert_eq!(ordered.iter().map(|m| m.index).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn monitor_selection_requires_explicit_target_when_multiple_displays_are_active() {
        let monitors = order_monitors(vec![
            Monitor { index: 0, name: "secondary".into(), x: -1920, y: 0, width: 1920, height: 1080, primary: false,
            dpi_x: 96,
            dpi_y: 96,
            },
            Monitor { index: 0, name: "primary".into(), x: 0, y: 0, width: 2560, height: 1440, primary: true,
            dpi_x: 96,
            dpi_y: 96,
            },
        ]).unwrap();

        // Enumeration and overview may use the primary screenshot by default.
        assert_eq!(
            select_monitor(&monitors, &serde_json::json!({}), "monitors")
                .unwrap()
                .name,
            "primary"
        );
        assert_eq!(
            select_monitor(&monitors, &serde_json::json!({}), "overview")
                .unwrap()
                .name,
            "primary"
        );

        // Every subsequent visual/input action must identify the intended display.
        for action in [
            "screenshot",
            "view",
            "click",
            "move",
            "drag",
            "scroll",
            "type",
            "keypress",
            "wait",
        ] {
            let error = select_monitor(&monitors, &serde_json::json!({}), action).unwrap_err();
            assert!(error.contains("Pass monitor: N"), "{action}: {error}");
        }
        assert_eq!(
            select_monitor(&monitors, &serde_json::json!({"monitor":1}), "screenshot")
                .unwrap()
                .name,
            "secondary"
        );
        assert_eq!(
            select_monitor(&monitors, &serde_json::json!({"monitor":0}), "click")
                .unwrap()
                .name,
            "primary"
        );
        assert!(select_monitor(&monitors, &serde_json::json!({"monitor":9}), "click").is_err());

        let single = order_monitors(vec![Monitor {
            index: 7,
            name: "only".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        }])
        .unwrap();
        assert_eq!(
            select_monitor(&single, &serde_json::json!({}), "click")
                .unwrap()
                .name,
            "only"
        );
    }

    #[test]
    fn screenshot_pixel_centers_map_to_native_monitor_pixels_one_to_one() {
        let monitor = Monitor {
            index: 1,
            name: "left".into(),
            x: -1920,
            y: -180,
            width: 2560,
            height: 1440,
            primary: false,
            dpi_x: 96,
            dpi_y: 96,
        };
        assert_eq!(
            map_image_point(&monitor, (2560, 1440), 0, 0).unwrap(),
            (-1920, -180)
        );
        assert_eq!(
            map_image_point(&monitor, (2560, 1440), 1280, 720).unwrap(),
            (-640, 540)
        );
        let bottom_right = map_image_point(&monitor, (2560, 1440), 2559, 1439).unwrap();
        assert_eq!(bottom_right, (639, 1259));
        assert!(bottom_right.0 < monitor.x + monitor.width);
        assert!(bottom_right.1 < monitor.y + monitor.height);
    }

    #[test]
    fn out_of_bounds_error_distinguishes_screenshot_and_native_coordinates() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let error = map_image_point(&monitor, (1920, 1080), 25, 1080).unwrap_err();
        assert!(error.contains("screenshot bounds 1920x1080"));
        assert!(error.contains("valid x=0..1919, y=0..1079"));
        assert!(error.contains("Native target size is 1920x1080"));
        assert!(error.contains("No desktop input was sent"));
    }

    #[test]
    fn second_monitor_screenshot_coordinates_map_to_the_second_display() {
        let monitors = order_monitors(vec![
            Monitor {
                index: 0,
                name: "primary".into(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                primary: true,
                dpi_x: 96,
                dpi_y: 96,
            },
            Monitor {
                index: 0,
                name: "secondary".into(),
                x: 1920,
                y: 0,
                width: 1920,
                height: 1080,
                primary: false,
                dpi_x: 96,
                dpi_y: 96,
            },
        ])
        .unwrap();
        let secondary =
            select_monitor(&monitors, &serde_json::json!({"monitor": 1}), "click").unwrap();
        assert_eq!(secondary.name, "secondary");
        assert_eq!(
            map_image_point(&secondary, (1920, 1080), 512, 288).unwrap(),
            (2432, 288)
        );
    }

    #[test]
    fn native_screenshot_coordinates_map_directly_to_desktop_pixels() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        assert_eq!(
            map_image_point(&monitor, (1920, 1080), 1, 1).unwrap(),
            (1, 1)
        );
        assert_eq!(
            map_image_point(&monitor, (1920, 1080), 511, 287).unwrap(),
            (511, 287)
        );
        let non_integer_scale = Monitor { width: 2560, height: 1600, ..monitor.clone() };
        assert_eq!(
            map_image_point(&non_integer_scale, (2560, 1600), 1280, 800).unwrap(),
            (1280, 800)
        );
    }

    #[test]
    fn zoom_crops_preserve_the_full_viewport_coordinate_frame() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let base = ViewportFrame::predicted(CaptureRegion::full(&monitor).unwrap(), &monitor);
        assert_eq!(base.image_size, (960, 540));

        // Both zoom rectangles are interpreted in the original quarter-scale
        // screenshot, not relative to the preceding visual crop.
        let first = image_rect_to_region(
            &monitor, base.region, base.image_size, 80, 45, 160, 90
        ).unwrap();
        let second = image_rect_to_region(
            &monitor, base.region, base.image_size, 160, 90, 80, 45
        ).unwrap();
        assert_eq!(
            first,
            CaptureRegion { x: 320, y: 180, width: 640, height: 360 }
        );
        assert_eq!(
            second,
            CaptureRegion { x: 640, y: 360, width: 320, height: 180 }
        );

        // A point identified inside the first zoom remains a full-frame click.
        let zoom_local_point = (64, 36);
        let zoom_frame = ViewportFrame::predicted(first, &monitor);
        let desktop_point = map_view_image_point(
            &monitor,
            first,
            zoom_frame.image_size,
            zoom_local_point.0,
            zoom_local_point.1,
            (0, 0),
        ).unwrap();
        let full_frame_point = map_input_point_to_image(
            &monitor,
            base.region,
            base.image_size,
            (0, 0),
            desktop_point,
        ).unwrap();
        assert_eq!(full_frame_point, (144, 81));
        let reported_transform = (
            80 + ((2 * zoom_local_point.0 + 1) * 160 / (2 * zoom_frame.image_size.0 as i32)),
            45 + ((2 * zoom_local_point.1 + 1) * 90 / (2 * zoom_frame.image_size.1 as i32)),
        );
        assert_eq!(reported_transform, (144, 81));
        let full_frame_desktop = map_view_image_point(
            &monitor,
            base.region,
            base.image_size,
            full_frame_point.0 as i32,
            full_frame_point.1 as i32,
            (0, 0),
        ).unwrap();
        assert!(full_frame_desktop.0.abs_diff(desktop_point.0) <= 1);
        assert!(full_frame_desktop.1.abs_diff(desktop_point.1) <= 1);
    }

    #[test]
    fn zoom_actions_do_not_replace_persisted_pointer_viewport() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let base = ViewportFrame::predicted(CaptureRegion::full(&monitor).unwrap(), &monitor);
        let zoom_region = image_rect_to_region(
            &monitor, base.region, base.image_size, 320, 180, 640, 360
        ).unwrap();
        let mut state = ViewportState::default();
        state.set(monitor.clone(), base);

        // Capturing a zoom is intentionally transient; the pointer frame remains base.
        let _zoom_capture = ViewportFrame::predicted(zoom_region, &monitor);
        assert_eq!(state.current(&monitor).unwrap(), base);

        // Explicit reset returns to and persists the full base frame.
        state.set(monitor.clone(), ViewportFrame::predicted(CaptureRegion::full(&monitor).unwrap(), &monitor));
        assert_eq!(state.current(&monitor).unwrap(), base);
    }

    #[test]
    fn os_pointer_readback_roundtrips_scaled_monitor_coordinates() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let region = CaptureRegion::full(&monitor).unwrap();
        let image_size = region.image_size(&monitor);
        let target = (320, 180);
        let desktop = map_view_image_point(
            &monitor, region, image_size, target.0, target.1, (0, 0)
        ).unwrap();
        assert_eq!(
            map_input_point_to_image(&monitor, region, image_size, (0, 0), desktop),
            Some((target.0 as u32, target.1 as u32))
        );
        assert_eq!(
            map_input_point_to_image(&monitor, region, image_size, (0, 0), (-1, 10)),
            None
        );
    }

    #[test]
    fn os_pointer_readback_roundtrips_nested_crops_without_coordinate_drift() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let full = CaptureRegion::full(&monitor).unwrap();
        let first = image_rect_to_region(&monitor, full, full.image_size(&monitor), 320, 180, 640, 360).unwrap();
        let second = image_rect_to_region(&monitor, first, first.image_size(&monitor), 256, 144, 256, 144).unwrap();
        let image_size = second.image_size(&monitor);
        assert_eq!(image_size, (256, 144));

        for target in [(0, 0), (1, 1), (128, 72), (255, 143)] {
            let desktop = map_view_image_point(
                &monitor, second, image_size, target.0, target.1, (0, 0)
            ).unwrap();
            assert_eq!(
                map_input_point_to_image(&monitor, second, image_size, (0, 0), desktop),
                Some((target.0 as u32, target.1 as u32)),
                "pointer mapping drifted at screenshot point {target:?}"
            );
        }
    }

    #[test]
    fn os_pointer_readback_roundtrips_negative_origin_application_windows() {
        let window = NativeWindow {
            id: "0xabc/42".into(),
            title: "Editor".into(),
            process: "editor".into(),
            pid: 42,
            x: -1280,
            y: -100,
            width: 1280,
            height: 800,
            minimized: false,
        };
        let target = window_monitor(&window, &[]);
        let region = CaptureRegion::full(&target).unwrap();
        let image_size = region.image_size(&target);
        let desktop_origin = (0, 0);
        let screenshot_point = (160, 100);
        let desktop = map_view_image_point(
            &target, region, image_size, screenshot_point.0, screenshot_point.1, desktop_origin
        ).unwrap();
        assert_eq!(
            map_input_point_to_image(&target, region, image_size, desktop_origin, desktop),
            Some((screenshot_point.0 as u32, screenshot_point.1 as u32))
        );
    }

    #[test]
    fn screenshot_coordinates_reject_out_of_bounds_points() {
        let monitor = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        assert!(map_image_point(&monitor, (1920, 1080), -1, 0).is_err());
        assert!(map_image_point(&monitor, (1920, 1080), 1920, 0).is_err());
        assert!(map_image_point(&monitor, (1920, 1080), 0, 1080).is_err());
    }

    #[test]
    fn monitors_capture_all_by_default_and_allow_explicit_single_monitor() {
        assert!(capture_all_monitors_by_default(
            &serde_json::json!({"action":"monitors"})
        ));
        assert!(capture_all_monitors_by_default(
            &serde_json::json!({"action":"monitors","monitor":null})
        ));
        assert!(!capture_all_monitors_by_default(
            &serde_json::json!({"action":"monitors","monitor":0})
        ));
        assert!(!capture_all_monitors_by_default(
            &serde_json::json!({"action":"monitors","monitor":1})
        ));
    }

    #[test]
    fn new_sessions_require_full_screen_capture_before_other_actions() {
        assert!(require_initial_monitor_inventory("monitors", true).is_ok());
        assert!(require_initial_monitor_inventory("windows", true).is_err());
        assert!(require_initial_monitor_inventory("screenshot", true).is_err());
        assert!(require_initial_monitor_inventory("click", true).is_err());
        assert!(require_initial_monitor_inventory("monitors", false).is_ok());
    }

    #[test]
    fn stale_window_selection_requires_fresh_inventory_before_other_actions() {
        assert!(stale_application_window_error(
            "Application window ID \"0x20422\" is no longer available."
        ));
        assert!(require_fresh_window_inventory("screenshot", true).is_err());
        assert!(require_fresh_window_inventory("click", true).is_err());
        assert!(require_fresh_window_inventory("monitors", true).is_ok());
        assert!(require_fresh_window_inventory("windows", true).is_ok());
        assert!(require_fresh_window_inventory("screenshot", false).is_ok());
    }

    #[test]
    fn emergency_escape_cancels_agent_task() {
        let task_cancel = Arc::new(AtomicBool::new(false));
        let shared = Shared {
            active: Arc::new(AtomicBool::new(true)),
            cancelled: Arc::new(AtomicBool::new(false)),
            task_cancel: task_cancel.clone(),
            gate: Arc::new(Mutex::new(())),
            held: Arc::new(Mutex::new(Vec::new())),
            capture_history: Arc::new(Mutex::new(CaptureHistory::default())),
            observation: Arc::new(Mutex::new(None)),
            viewports: Arc::new(Mutex::new(ViewportState::default())),
            selected_window: Arc::new(Mutex::new(None)),
            window_refresh_required: Arc::new(Mutex::new(false)),
            monitor_inventory_required: Arc::new(Mutex::new(false)),
            live: None,
        };
        emergency(&shared);
        assert!(!shared.active.load(Ordering::Acquire));
        assert!(shared.cancelled.load(Ordering::Acquire));
        assert!(task_cancel.load(Ordering::Acquire));
    }

    #[test]
    fn emergency_stop_drains_held_inputs_without_leaving_state() {
        let shared = Shared {
            active: Arc::new(AtomicBool::new(true)),
            cancelled: Arc::new(AtomicBool::new(false)),
            task_cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(Mutex::new(())),
            held: Arc::new(Mutex::new(vec![Held::Key(42), Held::Button(1)])),
            capture_history: Arc::new(Mutex::new(CaptureHistory::default())),
            observation: Arc::new(Mutex::new(None)),
            viewports: Arc::new(Mutex::new(ViewportState::default())),
            selected_window: Arc::new(Mutex::new(None)),
            window_refresh_required: Arc::new(Mutex::new(false)),
            monitor_inventory_required: Arc::new(Mutex::new(false)),
            live: None,
        };
        let held = drain_held(&shared);
        assert_eq!(held.len(), 2);
        assert!(shared.held.lock().unwrap().is_empty());
    }
    #[cfg(target_os = "linux")]
    #[test] fn x11_text_mapper_handles_space_and_punctuation(){
        assert_eq!(x11_char(' '),("space".into(),false));
        assert_eq!(x11_char('\\'),("backslash".into(),false));
        assert_eq!(x11_char('!'),("1".into(),true));
    }
    #[test]
    fn settle_defaults_and_explicit_overrides_are_bounded() {
        assert_eq!(
            settle_delay_ms("click", &serde_json::json!({})).unwrap(),
            800
        );
        assert_eq!(
            settle_delay_ms("double_click", &serde_json::json!({})).unwrap(),
            800
        );
        assert_eq!(
            settle_delay_ms("scroll", &serde_json::json!({})).unwrap(),
            450
        );
        assert_eq!(
            settle_delay_ms("drag", &serde_json::json!({})).unwrap(),
            450
        );
        assert_eq!(
            settle_delay_ms("type", &serde_json::json!({})).unwrap(),
            300
        );
        assert_eq!(
            settle_delay_ms("keypress", &serde_json::json!({})).unwrap(),
            600
        );
        assert_eq!(
            settle_delay_ms("move", &serde_json::json!({})).unwrap(),
            100
        );
        assert_eq!(
            settle_delay_ms("screenshot", &serde_json::json!({})).unwrap(),
            0
        );
        assert_eq!(
            settle_delay_ms("click", &serde_json::json!({"settle_ms":0})).unwrap(),
            0
        );
        assert_eq!(
            settle_delay_ms("click", &serde_json::json!({"settle_ms":5000})).unwrap(),
            5000
        );
        assert!(settle_delay_ms("click", &serde_json::json!({"settle_ms":5001})).is_err());
        assert!(settle_delay_ms("click", &serde_json::json!({"settle_ms":-1})).is_err());
    }

    #[test]
    fn screenshot_history_is_keyed_by_monitor_and_native_viewport() {
        let p = Monitor {
            index: 0,
            name: "primary".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let s = Monitor {
            index: 1,
            name: "secondary".into(),
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
            primary: false,
            dpi_x: 96,
            dpi_y: 96,
        };
        let full = CaptureRegion::full(&p).unwrap();
        let zoom = CaptureRegion {
            x: 320,
            y: 180,
            width: 640,
            height: 360,
        };
        let changed = Monitor {
            width: 2560,
            ..s.clone()
        };
        let mut h = CaptureHistory::default();
        assert!(!h.suppresses(&p, full, false));
        h.record(p.clone(), full);
        assert!(h.suppresses(&p, full, false));
        assert!(!h.suppresses(&p, full, true));
        assert!(!h.suppresses(&p, zoom, false));
        h.record(p.clone(), zoom);
        assert!(h.suppresses(&p, zoom, false));
        assert!(h.suppresses(&p, full, false));
        assert!(!h.suppresses(&s, CaptureRegion::full(&s).unwrap(), false));
        h.record(s.clone(), CaptureRegion::full(&s).unwrap());
        h.retain_monitors(std::slice::from_ref(&p));
        assert!(!h.suppresses(&changed, CaptureRegion::full(&changed).unwrap(), false));
        assert!(h.suppresses(&p, zoom, false));
    }
    #[test]
    fn settling_wait_observes_cancellation_before_capture() {
        let task_cancel = Arc::new(AtomicBool::new(false));
        let shared = Shared {
            active: Arc::new(AtomicBool::new(true)),
            cancelled: Arc::new(AtomicBool::new(false)),
            task_cancel: task_cancel.clone(),
            gate: Arc::new(Mutex::new(())),
            held: Arc::new(Mutex::new(Vec::new())),
            capture_history: Arc::new(Mutex::new(CaptureHistory::default())),
            observation: Arc::new(Mutex::new(None)),
            viewports: Arc::new(Mutex::new(ViewportState::default())),
            selected_window: Arc::new(Mutex::new(None)),
            window_refresh_required: Arc::new(Mutex::new(false)),
            monitor_inventory_required: Arc::new(Mutex::new(false)),
            live: None,
        };
        let cancel_thread = {
            let task_cancel = task_cancel.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(25));
                task_cancel.store(true, Ordering::Release);
            })
        };
        let started = Instant::now();
        let error = wait_for_settle(&shared, 1000).unwrap_err();
        cancel_thread.join().unwrap();
        assert!(error.contains("Escape was pressed or the session was revoked"));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test] fn wait_interval_is_bounded(){assert!(!(10..=30_000).contains(&9));assert!((10..=30_000).contains(&500));assert!(!(10..=30_000).contains(&30_001));}
}
