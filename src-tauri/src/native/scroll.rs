//! CEF may stop delivering textures while the UI thread still receives
//! wheel events. Only request a repaint for a sustained, stalled gesture.
//! No timer runs for static, hidden, or closed views.
use std::time::{Duration, Instant};

const STALL: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct Scroll {
    last_wheel: Option<Instant>,
    waiting_since: Option<Instant>,
}

impl Scroll {
    pub fn painted(&mut self, now: Instant) {
        self.waiting_since = Some(now);
    }

    pub fn wheel(&mut self, now: Instant, hidden: bool) -> bool {
        if hidden {
            *self = Self::default();
            return false;
        }
        let previous = self.last_wheel.replace(now);
        if !previous.is_some_and(|last| now.duration_since(last) < STALL) {
            self.waiting_since = Some(now);
            return false;
        }
        let since = self.waiting_since.get_or_insert(now);
        if now.duration_since(*since) < STALL {
            return false;
        }
        *since = now;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_burst_requests_repaint_without_flooding_the_pump() {
        // Relative timestamps in the longest gap in CI run 50341183016.
        let mut scroll = Scroll::default();
        let start = Instant::now();
        scroll.painted(start);
        let requests: Vec<_> = [5, 24, 40, 56, 72, 99, 109, 125, 142]
            .into_iter()
            .filter(|&ms| scroll.wheel(start + Duration::from_millis(ms), false))
            .collect();
        assert_eq!(requests, [56, 109]);
    }

    #[test]
    fn hiding_cancels_the_burst_and_a_new_surface_starts_idle() {
        let start = Instant::now();
        let mut scroll = Scroll::default();
        for ms in (0..200).step_by(16) {
            assert!(!scroll.wheel(start + Duration::from_millis(ms), ms >= 48));
        }
        assert!(!scroll.wheel(start + Duration::from_millis(210), false));
        // Disposal drops the state with the surface. No queued timer survives.
        let mut replacement = Scroll::default();
        assert!(!replacement.wheel(start + Duration::from_millis(230), false));
    }

    #[test]
    fn wheel_input_faster_than_presentation_does_not_force_extra_frames() {
        let start = Instant::now();
        let mut scroll = Scroll::default();
        for tick in 0..360 {
            // 120 Hz clock, with 40 fps paints and 60 Hz wheel events.
            let now = start + Duration::from_secs_f64(tick as f64 / 120.0);
            if tick % 3 == 0 {
                scroll.painted(now);
            }
            if tick % 2 == 0 {
                assert!(!scroll.wheel(now, false));
            }
        }
        // Keep dispatching after the compositor stalls.
        assert!(scroll.wheel(start + Duration::from_millis(3030), false));
    }

    #[test]
    fn normal_frames_and_separate_gestures_need_no_intervention() {
        let mut scroll = Scroll::default();
        let start = Instant::now();
        for ms in (0..1000).step_by(16) {
            let at = start + Duration::from_millis(ms);
            assert!(!scroll.wheel(at, false));
            if ms % 32 == 0 {
                scroll.painted(at);
            }
        }
        assert!(!scroll.wheel(start + Duration::from_secs(3), false));
    }
}
