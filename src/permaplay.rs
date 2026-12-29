//! Decides when Permaplay starts music or makes way.
//!
//! Pure state machine without Windows or network access, so that every rule can be tested.

use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// It must be quiet this long before music starts.
    pub quiet: Duration,
    /// Other audio must play continuously this long before the music makes way.
    pub yield_after: Duration,
    /// It stays quiet this long after a manual pause. `None` waits until someone presses play.
    pub manual_hold: Option<Duration>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(3),
            yield_after: Duration::from_secs(4),
            manual_hold: Some(Duration::from_secs(600)),
        }
    }
}

/// Shorter gaps (pauses in speech, quiet passages) don't end other audio.
const GAP: Duration = Duration::from_secs(2);
/// Interval between two start attempts in case Spotify doesn't respond.
const RETRY: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Yield,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Music {
    /// Playing here on the PC.
    Here,
    /// Playing on another device, don't interfere there.
    Elsewhere,
    Silent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    Playing,
    /// Other audio is playing right now.
    Listening,
    /// Paused manually, time remaining. `None` means: until someone presses play.
    Holding(Option<Duration>),
    Elsewhere,
    Waiting,
}

pub struct Permaplay {
    pub rules: Rules,
    enabled: bool,
    /// Since when it has been paused manually. The duration comes from the rules, so a change applies immediately.
    paused: Option<Instant>,
    /// The sleep timer has switched off. Then nothing wakes it until someone presses play.
    asleep: bool,
    noise_since: Option<Instant>,
    last_noise: Option<Instant>,
    quiet_from: Option<Instant>,
    last_try: Option<Instant>,
}

impl Permaplay {
    pub fn new(rules: Rules) -> Self {
        Self {
            rules,
            enabled: false,
            paused: None,
            asleep: false,
            noise_since: None,
            last_noise: None,
            quiet_from: None,
            last_try: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, on: bool) {
        *self = Self::new(self.rules);
        self.enabled = on;
    }

    /// The user paused themselves (here, on the phone or on the keyboard).
    pub fn paused_by_user(&mut self, now: Instant) {
        self.paused = Some(now);
    }

    pub fn sleep(&mut self) {
        self.asleep = true;
    }

    /// Music is playing again, the lock after a pause no longer applies.
    pub fn resumed(&mut self) {
        self.paused = None;
        self.asleep = false;
        self.last_try = None;
    }

    /// Is a manual pause in effect? With the time remaining, if there is one.
    fn holding(&self, now: Instant) -> Option<Option<Duration>> {
        if self.asleep {
            return Some(None);
        }
        let since = self.paused?;
        let Some(hold) = self.rules.manual_hold else { return Some(None) };
        let left = (since + hold).saturating_duration_since(now);
        (!left.is_zero()).then_some(Some(left))
    }

    pub fn step(&mut self, now: Instant, other_sound: bool, music: Music) -> Option<Action> {
        if !self.enabled {
            return None;
        }
        if other_sound {
            self.last_noise = Some(now);
            self.noise_since.get_or_insert(now);
        } else if self.last_noise.is_none_or(|t| now - t > GAP) {
            self.noise_since = None;
        }

        if music == Music::Here {
            self.quiet_from = None;
            let since = self.noise_since?;
            return (other_sound && now - since >= self.rules.yield_after).then_some(Action::Yield);
        }

        if other_sound || music == Music::Elsewhere {
            self.quiet_from = None;
            return None;
        }
        let quiet_from = *self.quiet_from.get_or_insert(now);
        if self.holding(now).is_some() {
            return None;
        }
        if now - quiet_from < self.rules.quiet || self.last_try.is_some_and(|t| now - t < RETRY) {
            return None;
        }
        self.last_try = Some(now);
        Some(Action::Start)
    }

    pub fn status(&self, now: Instant, music: Music) -> Status {
        match (music, self.holding(now)) {
            _ if !self.enabled => Status::Off,
            (Music::Here, _) => Status::Playing,
            (Music::Elsewhere, _) => Status::Elsewhere,
            _ if self.noise_since.is_some() => Status::Listening,
            (_, Some(left)) => Status::Holding(left),
            _ => Status::Waiting,
        }
    }
}

/// Detects programs that merely play back our own music (mixers, monitoring, voice chat).
/// Their audio goes silent together with the music every time, otherwise it would go on and off forever.
#[derive(Default)]
pub struct Echoes {
    /// Since when the music has been making way and when the triggers were last heard.
    yielded: Option<(Instant, Vec<(String, Instant)>)>,
    strikes: HashMap<String, u32>,
}

impl Echoes {
    /// If it goes silent this soon after the fade-out, it was probably our own music.
    const TAIL: Duration = Duration::from_secs(3);
    /// Once can be chance.
    const LIMIT: u32 = 2;

    pub fn heard(&mut self, app: &str, now: Instant) {
        if let Some(h) = self.yielded.iter_mut().flat_map(|y| &mut y.1).find(|h| h.0 == app) {
            h.1 = now;
        }
    }

    pub fn yielded(&mut self, now: Instant, apps: Vec<String>) {
        self.yielded = Some((now, apps.into_iter().map(|a| (a, now)).collect()));
    }

    /// It is quiet again and the music resumes. Returns newly detected echoes.
    pub fn resumed(&mut self) -> Vec<String> {
        let Some((since, apps)) = self.yielded.take() else { return Vec::new() };
        let mut found = Vec::new();
        for (app, last) in apps {
            if last - since > Self::TAIL {
                self.strikes.remove(&app);
                continue;
            }
            let strikes = self.strikes.entry(app.clone()).or_default();
            *strikes += 1;
            if *strikes == Self::LIMIT {
                found.push(app);
            }
        }
        found
    }

    /// The user decided for themselves, the guess no longer counts.
    pub fn forget(&mut self, app: &str) {
        self.strikes.remove(app);
    }

    pub fn is_echo(&self, app: &str) -> bool {
        self.strikes.get(app).is_some_and(|s| *s >= Self::LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::Music::{Elsewhere, Here, Silent};
    use super::*;

    #[test]
    fn nothing_wakes_a_sleeper() {
        let mut s = Sim::new();
        s.p.sleep();
        assert_eq!(s.run(8.0 * 3600.0, false, Silent), None);
        assert_eq!(s.p.status(s.now, Silent), Status::Holding(None));
        s.p.resumed();
        assert!(s.run(20.0, false, Silent).is_some());
    }

    struct Sim {
        p: Permaplay,
        now: Instant,
    }

    impl Sim {
        fn new() -> Self {
            let mut p = Permaplay::new(Rules::default());
            p.set_enabled(true);
            Self { p, now: Instant::now() }
        }

        /// Lets time pass in 500 ms steps, returns the first action and when it happened.
        fn run(&mut self, secs: f32, sound: bool, music: Music) -> Option<(Action, f32)> {
            let steps = (secs * 2.0) as u32;
            for i in 0..steps {
                let action = self.p.step(self.now, sound, music);
                self.now += Duration::from_millis(500);
                if let Some(a) = action {
                    return Some((a, i as f32 / 2.0));
                }
            }
            None
        }
    }

    #[test]
    fn starts_after_three_quiet_seconds() {
        assert_eq!(Sim::new().run(10.0, false, Silent), Some((Action::Start, 3.0)));
    }

    #[test]
    fn does_nothing_when_off() {
        let mut s = Sim::new();
        s.p.set_enabled(false);
        assert_eq!(s.run(60.0, false, Silent), None);
        assert_eq!(s.run(60.0, true, Here), None);
    }

    #[test]
    fn short_notification_does_not_stop_the_music() {
        let mut s = Sim::new();
        assert_eq!(s.run(2.0, true, Here), None);
        assert_eq!(s.run(10.0, false, Here), None);
        assert_eq!(s.run(2.0, true, Here), None);
    }

    #[test]
    fn longer_sound_makes_the_music_yield() {
        assert_eq!(Sim::new().run(10.0, true, Here), Some((Action::Yield, 4.0)));
    }

    #[test]
    fn speech_with_short_gaps_counts_as_one_sound() {
        let mut s = Sim::new();
        assert_eq!(s.run(2.0, true, Here), None);
        assert_eq!(s.run(1.0, false, Here), None);
        assert_eq!(s.run(3.0, true, Here).map(|a| a.0), Some(Action::Yield));
    }

    #[test]
    fn waits_while_a_video_runs_then_continues() {
        let mut s = Sim::new();
        assert_eq!(s.run(300.0, true, Silent), None);
        assert_eq!(s.run(10.0, false, Silent), Some((Action::Start, 3.0)));
    }

    #[test]
    fn manual_pause_is_respected_for_ten_minutes() {
        let mut s = Sim::new();
        s.p.paused_by_user(s.now);
        assert_eq!(s.run(599.0, false, Silent), None);
        assert_eq!(s.run(5.0, false, Silent).map(|a| a.0), Some(Action::Start));
    }

    #[test]
    fn manual_pause_can_last_until_play() {
        let mut s = Sim::new();
        s.p.rules.manual_hold = None;
        s.p.paused_by_user(s.now);
        assert_eq!(s.run(7200.0, false, Silent), None);
        assert_eq!(s.p.status(s.now, Silent), Status::Holding(None));
        s.p.resumed();
        assert_eq!(s.run(10.0, false, Silent).map(|a| a.0), Some(Action::Start));
    }

    #[test]
    fn a_new_hold_time_counts_for_the_running_pause() {
        let mut s = Sim::new();
        s.p.paused_by_user(s.now);
        assert_eq!(s.run(120.0, false, Silent), None);
        s.p.rules.manual_hold = Some(Duration::from_secs(300));
        assert_eq!(s.p.status(s.now, Silent), Status::Holding(Some(Duration::from_secs(180))));
        assert_eq!(s.run(179.0, false, Silent), None);
        assert_eq!(s.run(5.0, false, Silent).map(|a| a.0), Some(Action::Start));
    }

    #[test]
    fn playing_again_clears_the_manual_hold() {
        let mut s = Sim::new();
        s.p.paused_by_user(s.now);
        s.p.resumed();
        assert_eq!(s.run(10.0, false, Silent).map(|a| a.0), Some(Action::Start));
    }

    #[test]
    fn never_steals_playback_from_another_device() {
        let mut s = Sim::new();
        assert_eq!(s.run(7200.0, false, Elsewhere), None);
        assert_eq!(s.p.status(s.now, Elsewhere), Status::Elsewhere);
        // If it ends there without anyone having paused, it continues here.
        assert_eq!(s.run(10.0, false, Silent), Some((Action::Start, 3.0)));
    }

    #[test]
    fn retries_slowly_when_nothing_happens() {
        let mut s = Sim::new();
        assert!(s.run(10.0, false, Silent).is_some());
        assert_eq!(s.run(14.0, false, Silent), None);
        assert!(s.run(2.0, false, Silent).is_some());
    }

    #[test]
    fn switching_on_forgets_old_holds() {
        let mut s = Sim::new();
        s.p.paused_by_user(s.now);
        s.p.set_enabled(true);
        assert!(s.run(5.0, false, Silent).is_some());
    }

    #[test]
    fn status_tells_why_it_is_quiet() {
        let mut s = Sim::new();
        assert_eq!(s.p.status(s.now, Here), Status::Playing);
        s.run(1.0, true, Silent);
        assert_eq!(s.p.status(s.now, Silent), Status::Listening);
        s.run(5.0, false, Silent);
        s.p.paused_by_user(s.now);
        assert!(matches!(s.p.status(s.now, Silent), Status::Holding(_)));
    }

    /// Music makes way, the other program keeps sounding for `tail` seconds, then it resumes.
    fn round(e: &mut Echoes, tail: u64) -> Vec<String> {
        let now = Instant::now();
        e.yielded(now, vec!["mixer".into()]);
        e.heard("mixer", now + Duration::from_secs(tail));
        e.resumed()
    }

    #[test]
    fn sound_that_always_stops_with_the_music_is_an_echo() {
        let mut e = Echoes::default();
        assert!(round(&mut e, 1).is_empty());
        assert!(!e.is_echo("mixer"));
        assert_eq!(round(&mut e, 2), ["mixer"]);
        assert!(e.is_echo("mixer"));
    }

    #[test]
    fn real_sound_is_no_echo() {
        let mut e = Echoes::default();
        for _ in 0..3 {
            assert!(round(&mut e, 1).is_empty());
            assert!(round(&mut e, 60).is_empty());
        }
        assert!(!e.is_echo("mixer"));
    }
}
