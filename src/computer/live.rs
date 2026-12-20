// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use super::*;
use std::collections::VecDeque;

#[cfg(windows)]
mod speech;
#[cfg(windows)]
pub(crate) use speech::{microphone_state, toggle_microphone, MicrophoneState};

const FRAME_INTERVAL: Duration = Duration::from_millis(250);
const MAX_FRAME_AGE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct LiveDesktop {
    latest: Mutex<Option<Arc<Frame>>>,
    directions: Mutex<VecDeque<String>>,
    #[cfg(windows)]
    microphone: speech::Microphone,
}

pub(crate) struct Frame {
    source_id: String,
    observation: ScreenshotObservation,
    pub image: Preview,
}

impl Frame {
    pub fn sequence(&self) -> Instant {
        self.observation.captured_at
    }

    pub fn title(&self) -> String {
        format!("Live desktop · Monitor {}", self.observation.monitor.index)
    }

    fn is_current(&self, source: &ScreenshotObservation) -> bool {
        self.sequence().elapsed() <= MAX_FRAME_AGE
            && (self.source_id == source.id || self.observation.id == source.id)
    }
}

impl LiveDesktop {
    pub(super) fn stop_microphone(&self) {
        #[cfg(windows)]
        self.microphone.stop();
    }

    fn enqueue(&self, direction: &str) -> Result<(), &'static str> {
        let direction = direction.trim();
        if direction.is_empty() || direction.len() > 8192 {
            return Err("Enter a direction of at most 8192 bytes.");
        }
        let mut queue = self
            .directions
            .lock()
            .map_err(|_| "Live directions unavailable.")?;
        if queue.len() == 8 {
            return Err("Live direction queue is full. Wait for the model to catch up.");
        }
        queue.push_back(direction.to_owned());
        Ok(())
    }
}

fn active_live() -> Option<(Shared, Arc<LiveDesktop>)> {
    let shared = current().ok()?;
    check(&shared).ok()?;
    let live = shared.live.clone()?;
    Some((shared, live))
}

pub(crate) fn live_active() -> bool {
    active_live().is_some()
}

pub(crate) fn send_direction(text: &str) -> Result<(), &'static str> {
    let (_, live) = active_live().ok_or("Live desktop is no longer active.")?;
    live.enqueue(text)
}

pub(crate) fn direction_pending() -> bool {
    active_live()
        .is_some_and(|(_, live)| live.directions.lock().is_ok_and(|queue| !queue.is_empty()))
}

pub(crate) fn take_directions() -> Vec<String> {
    active_live()
        .and_then(|(_, live)| {
            live.directions
                .lock()
                .ok()
                .map(|mut queue| queue.drain(..).collect())
        })
        .unwrap_or_default()
}

fn display_observation(shared: &Shared) -> Option<ScreenshotObservation> {
    if shared.selected_window.lock().ok()?.is_some() {
        return None;
    }
    shared.observation.lock().ok()?.clone()
}

pub(super) fn start_capture(shared: Shared) -> Result<thread::JoinHandle<()>, String> {
    let live = shared.live.clone().ok_or("Live desktop is unavailable.")?;
    thread::Builder::new()
        .name("agenthera-live-desktop".into())
        .spawn(move || {
            while check(&shared).is_ok() {
                let started = Instant::now();
                let frame = display_observation(&shared).and_then(|source| sample(&shared, source));
                if let Ok(mut latest) = live.latest.lock() {
                    *latest = frame.map(Arc::new);
                }
                thread::park_timeout(
                    FRAME_INTERVAL
                        .saturating_sub(started.elapsed())
                        .max(Duration::from_millis(25)),
                );
            }
            if let Ok(mut latest) = live.latest.lock() {
                *latest = None;
            }
        })
        .map_err(|error| format!("Starting live desktop capture: {error}"))
}

fn sample(shared: &Shared, source: ScreenshotObservation) -> Option<Frame> {
    let monitors = enumerate_monitors().ok()?;
    let monitor = monitors.get(source.monitor.index)?;
    if monitor != &source.monitor {
        return None;
    }
    #[cfg(target_os = "linux")]
    let origin = (
        monitors.iter().map(|m| m.x).min()?,
        monitors.iter().map(|m| m.y).min()?,
    );
    #[cfg(not(target_os = "linux"))]
    let origin = (0, 0);
    #[cfg(windows)]
    let mut image = capture_windows(
        monitor,
        source.frame.region,
        origin,
        source.frame.image_size,
    )
    .ok()?;
    #[cfg(not(windows))]
    let mut image = capture(monitor, source.frame.region, origin)
        .ok()?
        .into_quarter_resolution();
    if image.dimensions() != source.frame.image_size {
        return None;
    }
    if let Some((x, y)) = cursor_position().ok().and_then(|cursor| {
        map_input_point_to_image(
            monitor,
            source.frame.region,
            image.dimensions(),
            origin,
            cursor,
        )
    }) {
        image.mark_pointer(x, y);
    }
    check(shared).ok()?;
    Some(Frame {
        source_id: source.id,
        observation: ScreenshotObservation::new(monitor, source.frame),
        image,
    })
}

fn matching_frame(shared: &Shared, live: &LiveDesktop) -> Option<Arc<Frame>> {
    let source = display_observation(shared)?;
    let frame = live.latest.lock().ok()?.clone()?;
    frame.is_current(&source).then_some(frame)
}

pub(crate) fn live_frame() -> Option<Arc<Frame>> {
    let (shared, live) = active_live()?;
    matching_frame(&shared, &live)
}

pub(crate) fn live_observation() -> Option<(String, Arc<Frame>)> {
    let (shared, live) = active_live()?;
    let _gate = shared.gate.lock().ok()?;
    check(&shared).ok()?;
    let frame = matching_frame(&shared, &live)?;
    let mut observation = shared.observation.lock().ok()?;
    let label = format!(
        "{}\n{} Use this frame and its ID for the next visual action.",
        frame.title(),
        frame.observation.report()
    );
    *observation = Some(frame.observation.clone());
    Some((label, frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn live_windows_capture_uses_the_observation_pixel_dimensions() {
        assert!(initialize());
        let monitor = enumerate_monitors().unwrap().remove(0);
        let region = CaptureRegion::full(&monitor).unwrap();
        let frame = ViewportFrame::predicted(region, &monitor);
        let capture = capture_windows(&monitor, region, (0, 0), frame.image_size).unwrap();
        assert_eq!(capture.dimensions(), frame.image_size);
    }

    #[test]
    fn only_fresh_frames_from_the_current_observation_can_replace_it() {
        let monitor = Monitor {
            index: 0,
            name: "Test display".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
            dpi_x: 96,
            dpi_y: 96,
        };
        let geometry = ViewportFrame::predicted(CaptureRegion::full(&monitor).unwrap(), &monitor);
        let source = ScreenshotObservation::new(&monitor, geometry);
        let mut frame = Frame {
            source_id: source.id.clone(),
            observation: ScreenshotObservation::new(&monitor, geometry),
            image: Preview::test_image(),
        };
        assert!(frame.is_current(&source));
        assert!(frame.is_current(&frame.observation));
        let later = ScreenshotObservation::new(&monitor, geometry);
        assert!(!frame.is_current(&later));
        frame.observation.captured_at -= MAX_FRAME_AGE * 2;
        assert!(!frame.is_current(&source));
    }

    #[test]
    fn live_directions_preserve_order_and_bound_the_queue() {
        let live = LiveDesktop::default();
        assert!(live.enqueue("  ").is_err());
        assert!(live.enqueue(&"x".repeat(8193)).is_err());
        assert!(live.enqueue("  First direction  ").is_ok());
        for _ in 0..7 {
            assert!(live.enqueue("Follow up").is_ok());
        }
        assert!(live.enqueue("Queue full").is_err());
        let queue = live.directions.lock().unwrap();
        assert_eq!(queue.front().map(String::as_str), Some("First direction"));
        assert_eq!(queue.len(), 8);
    }
}
