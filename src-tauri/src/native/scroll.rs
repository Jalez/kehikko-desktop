//! CEF may stop delivering textures while the UI thread still receives
//! wheel events. Only request a repaint for a sustained, stalled gesture.
//! No timer runs for static, hidden, or closed views.
use std::time::{Duration, Instant};

pub(super) const BASE_FPS: i32 = 40;
const RECOVERY_FPS: i32 = 60;
const RECOVERY: Duration = Duration::from_millis(100);
const STALL: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct Scroll {
    boosted_until: Option<Instant>,
    resume_after: Option<Instant>,
    last_wheel: Option<Instant>,
    pending: bool,
    waiting_since: Option<Instant>,
}

impl Scroll {
    // A forced repaint may just return the old texture. Give the
    // compositor a short display-rate interval to deliver new content.
    // Always spend at least as long back at base before another boost.
    pub fn rate(&mut self, now: Instant, stalled: bool) -> Option<i32> {
        if let Some(end) = self.boosted_until {
            if now >= end {
                self.boosted_until = None;
                self.resume_after = Some(now + RECOVERY);
                return Some(BASE_FPS);
            }
        } else if stalled && self.resume_after.map_or(true, |at| now >= at) {
            self.boosted_until = Some(now + RECOVERY);
            return Some(RECOVERY_FPS);
        }
        None
    }

    // Invalidation can immediately deliver the previous texture. Keep
    // servicing CEF between wheel events throughout the bounded boost,
    // even when that callback has already cleared pending.
    pub fn recovery_pump_ms(&self, now: Instant) -> Option<i64> {
        if self.boosted_until.is_some_and(|end| now < end)
            && self
                .last_wheel
                .is_some_and(|last| now.duration_since(last) < STALL)
        {
            // Two opportunities per recovery frame if CEF asks for none sooner.
            Some(1000 / (2 * i64::from(RECOVERY_FPS)))
        } else {
            None
        }
    }

    pub fn hide(&mut self) -> bool {
        std::mem::take(self).boosted_until.is_some()
    }

    pub fn painted(&mut self, now: Instant) {
        self.pending = false;
        self.waiting_since = Some(now);
    }

    pub fn wheel(&mut self, now: Instant, hidden: bool) -> bool {
        if hidden {
            self.pending = false;
            self.last_wheel = None;
            return false;
        }
        let previous = self.last_wheel.replace(now);
        if !previous.is_some_and(|last| now.duration_since(last) < STALL) {
            self.pending = false;
            self.waiting_since = Some(now);
            return false;
        }
        self.pending = true;
        self.take_stall(now)
    }

    // The next wheel may itself be delayed. Let the existing CEF pump
    // service the same deadline once, until a paint or another wheel.
    pub fn take_stall(&mut self, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        // A delayed pump must not start recovery after input expired.
        if self
            .last_wheel
            .map_or(true, |last| now.duration_since(last) >= STALL)
        {
            self.pending = false;
            return false;
        }
        let since = self.waiting_since.get_or_insert(now);
        if now.duration_since(*since) < STALL {
            return false;
        }
        self.pending = false;
        *since = now;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pump_keeps_servicing_a_stale_texture_only_during_active_recovery() {
        // Job 155395124930, microseconds from the last changed texture.
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let mut scroll = Scroll::default();
        scroll.wheel(start - Duration::from_micros(7372), false);
        scroll.painted(start);
        for us in [8563, 25023, 40938] {
            assert!(!scroll.wheel(at(us), false));
            assert_eq!(scroll.recovery_pump_ms(at(us)), None);
        }
        assert!(scroll.wheel(at(54816), false));
        assert_eq!(scroll.rate(at(54816), true), Some(60));
        scroll.painted(at(55406));
        assert_eq!(scroll.recovery_pump_ms(at(55406)), Some(8));

        for us in [72930, 92683, 109956, 124784, 140765] {
            scroll.wheel(at(us), false);
            assert_eq!(scroll.recovery_pump_ms(at(us)), Some(8));
        }
        assert_eq!(scroll.recovery_pump_ms(at(154816)), None);
        assert_eq!(scroll.rate(at(154816), false), Some(40));
        assert_eq!(scroll.rate(at(158162), true), None);
        assert_eq!(scroll.recovery_pump_ms(at(158162)), None);
        assert_eq!(scroll.rate(at(260000), true), Some(60));
        scroll.wheel(at(260000), false);
        assert_eq!(scroll.recovery_pump_ms(at(310000)), None);
        scroll.wheel(at(311000), false);
        assert!(scroll.hide());
        assert_eq!(scroll.recovery_pump_ms(at(311000)), None);
    }

    #[test]
    fn stale_repaint_does_not_cancel_or_extend_recovery() {
        // Attempt 2, 153 ms with an unchanged texture after 65 ms.
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut scroll = Scroll::default();
        scroll.wheel(start, false);
        scroll.painted(start);
        let mut changes = vec![];
        for ms in [15, 29, 49, 65, 79, 96, 113, 129, 149] {
            let stalled = scroll.wheel(at(ms), false);
            if let Some(rate) = scroll.rate(at(ms), stalled) {
                changes.push((ms, rate));
            }
            if ms == 65 {
                scroll.painted(at(66));
            }
        }
        assert_eq!(changes, [(65, 60)]);
        assert_eq!(scroll.rate(at(165), false), Some(40));
        assert_eq!(scroll.rate(at(264), true), None);
        assert_eq!(scroll.rate(at(265), true), Some(60));
        assert!(scroll.hide());
        assert!(!scroll.hide());
        assert_eq!(scroll.rate(at(400), false), None);
    }

    #[test]
    fn sustained_stale_paints_respect_cooldown_and_disposal() {
        let start = Instant::now();
        let mut scroll = Scroll::default();
        let mut changes = vec![];
        for ms in (0..=500).step_by(10) {
            let at = start + Duration::from_millis(ms);
            let stalled = scroll.wheel(at, false);
            if let Some(rate) = scroll.rate(at, stalled) {
                changes.push((ms, rate));
            }
            if stalled {
                scroll.painted(at);
            }
        }
        assert_eq!(
            changes,
            [(50, 60), (150, 40), (250, 60), (350, 40), (450, 60)]
        );
        // Disposal drops the surface's state, with no scheduled browser callback.
        let mut replacement = Scroll::default();
        assert_eq!(
            replacement.rate(start + Duration::from_secs(1), false),
            None
        );
        assert!(!replacement.hide());
    }

    #[test]
    fn expired_input_cannot_start_a_boost() {
        let start = Instant::now();
        let mut scroll = Scroll::default();
        scroll.wheel(start, false);
        scroll.wheel(start + STALL / 2, false);
        assert!(!scroll.take_stall(start + Duration::from_secs(1)));
    }

    #[test]
    fn pump_can_recover_before_delayed_wheel_dispatch_resumes() {
        // Run 50362100089, relative to the last texture before the gap.
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let mut scroll = Scroll::default();
        assert!(!scroll.wheel(start - Duration::from_micros(3548), false));
        scroll.painted(start);
        assert!(!scroll.wheel(at(12013), false));
        assert!(!scroll.wheel(at(28355), false));
        assert!(!scroll.take_stall(at(49999)));
        assert!(scroll.take_stall(at(50000)));
        assert!(!scroll.take_stall(at(110000)));
        assert!(!scroll.wheel(at(187751), false));
    }

    #[test]
    fn pump_ignores_isolated_painted_or_hidden_input() {
        let start = Instant::now();
        let mut scroll = Scroll::default();
        assert!(!scroll.wheel(start, false));
        assert!(!scroll.take_stall(start + STALL));
        for hide in [false, true] {
            let at = start + Duration::from_secs(if hide { 2 } else { 1 });
            assert!(!scroll.wheel(at, false));
            assert!(!scroll.wheel(at + STALL / 2, false));
            if hide {
                assert!(!scroll.wheel(at + STALL, true));
            } else {
                scroll.painted(at + STALL);
            }
            assert!(!scroll.take_stall(at + STALL * 3));
        }
    }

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
