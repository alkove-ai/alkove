use crate::{FOCUS, RATE};

const HOP_MS: f64 = 1e3 * FOCUS.chunk as f64 / RATE;
const BUSY: f64 = 0.6;
const EASY: f64 = 0.25;
const RAW: f64 = 0.8;
// the separator's cost over the front's alone
const RATIO: f64 = 3.5;
// a thread more stays only if the hop gets this much faster
const THREAD_GAIN: f64 = 0.85;
const WINDOW: usize = 62;
// a quarter of a second after any change: the wasm warms up, the fade runs both plans
const SKIP: usize = 16;
// windows in a row over BUSY before a cut that is heard
const STRIKES: usize = 3;
const EASY_WINDOWS: usize = 5;
const RETRY: u64 = 1875;
const RETRY_MAX: u64 = 18_750;
// a thread more that did not help: tried again soon, the output being the same bits on any count, then twice as late each time
const THREAD_RETRY: u64 = 312;
// a raw mic in the first 30 s, often a busy start (the print learnt meanwhile): Focus tried again after 10 s
const START: u64 = 1875;
const FIRST_RETRY: u64 = 625;
// the raw step this much faster than when Focus was cut: the device sped up (app in front, screen on), Focus tried again at once
const FASTER: f64 = 0.5;
// Focus alone over the whole step this many cuts in a row: no more timed tries, only when the device speeds up
const HOPELESS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub focus: bool,
    pub separator: bool,
    pub threads: usize,
}

#[derive(Clone, Copy)]
struct Trial {
    threads: usize,
    median: f64,
    up: bool,
}

// how much of Focus the device can run in real time, from the duration of each hop; deterministic given those durations
pub struct Load {
    // may cut the separator by itself, and Focus whole
    auto: bool,
    cut_focus: bool,
    max_threads: usize,
    mode: Mode,
    window: Vec<f64>,
    // Focus's own share of each hop, timed natively only
    focus_ms: Vec<f64>,
    split: usize,
    skip: usize,
    // by thread count, the last hop and Focus medians without the separator; Focus's is what the separator multiplies
    fronts: Vec<Option<(f64, Option<f64>)>>,
    strikes: usize,
    easy: usize,
    trial: Option<Trial>,
    hop: u64,
    up_after: u64,
    up_backoff: u64,
    // the separator is off on the prediction alone, nothing heard: back as soon as the prediction says it fits
    spared: bool,
    down_after: u64,
    retry_at: u64,
    backoff: u64,
    // the raw step's median when Focus was cut, and the cuts in a row where Focus alone took more than the step
    raw_base: Option<f64>,
    hopeless: usize,
}

impl Load {
    // low_power: Some(true) forces no separator, Some(false) never cuts by itself, None decides; threads adapt and a device too slow for Focus alone passes the raw mic in every case but Some(false)
    pub fn new(low_power: Option<bool>, max_threads: usize) -> Load {
        let forced = low_power == Some(true);
        Load {
            auto: low_power.is_none(),
            cut_focus: low_power != Some(false),
            max_threads: max_threads.max(1),
            mode: Mode { focus: true, separator: !forced, threads: 1 },
            window: Vec::with_capacity(WINDOW),
            focus_ms: Vec::with_capacity(WINDOW),
            split: 0,
            skip: SKIP,
            fronts: vec![None; max_threads.max(1) + 1],
            strikes: 0,
            easy: 0,
            trial: None,
            hop: 0,
            up_after: 0,
            up_backoff: THREAD_RETRY,
            spared: false,
            down_after: 0,
            retry_at: 0,
            backoff: RETRY,
            raw_base: None,
            hopeless: 0,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    fn change(&mut self, mode: Mode) -> Option<Mode> {
        self.mode = mode;
        self.window.clear();
        self.focus_ms.clear();
        self.split = 0;
        self.skip = SKIP;
        self.strikes = 0;
        self.easy = 0;
        Some(mode)
    }

    // a cut made before anything is heard: the next wait does not grow
    fn spare(&mut self, mode: Mode) -> Option<Mode> {
        self.spared = !mode.separator;
        self.retry_at = self.hop + self.backoff;
        self.change(mode)
    }

    // a thread more, on trial, while there is one to try
    fn up(&mut self, m: Mode, median: f64) -> Option<Mode> {
        if m.threads >= self.max_threads || self.hop < self.up_after {
            return None;
        }
        self.trial = Some(Trial { threads: m.threads, median, up: true });
        self.change(Mode { threads: (m.threads * 2).min(self.max_threads), ..m })
    }

    // whether the separator fits on `threads`, from the step without it measured there
    fn fits(&self, threads: usize) -> Option<bool> {
        let (h, f) = self.fronts[threads]?;
        f.map(|f| h + (RATIO - 1.0) * f <= BUSY * HOP_MS)
    }

    fn cut(&mut self, mode: Mode) -> Option<Mode> {
        self.spared = false;
        self.retry_at = self.hop + self.backoff;
        self.backoff = (self.backoff * 2).min(RETRY_MAX);
        self.change(mode)
    }

    // Focus whole cut: the raw mic, tried again after the wait or as soon as the device speeds up
    fn raw(&mut self, m: Mode, median: f64) -> Option<Mode> {
        self.hopeless = if median > HOP_MS { self.hopeless + 1 } else { 0 };
        self.raw_base = None;
        let first = self.backoff == RETRY && self.hop < START;
        let c = if first { self.spare(Mode { focus: false, separator: false, ..m }) } else { self.cut(Mode { focus: false, separator: false, ..m }) };
        if first {
            self.retry_at = self.hop + FIRST_RETRY;
        }
        if self.hopeless >= HOPELESS {
            self.retry_at = u64::MAX;
        }
        c
    }

    // `ms`: the step's milliseconds, None asleep or where nothing times it; `told`: this Focus has a separator; `focus`: Focus's own ms in the hop, None where nothing times it (wasm), and then no prediction
    pub fn hop(&mut self, ms: Option<f64>, split: bool, focus: Option<f64>, told: bool) -> Option<Mode> {
        self.hop += 1;
        let m = self.mode;
        if !m.focus {
            if self.hop >= self.retry_at {
                return self.change(Mode { focus: true, ..m });
            }
            let ms = ms?;
            if self.skip > 0 {
                self.skip -= 1;
                return None;
            }
            self.window.push(ms);
            if self.window.len() < WINDOW {
                return None;
            }
            let median = middle(&mut self.window);
            match self.raw_base {
                Some(b) if median < FASTER * b => {
                    self.retry_at = self.hop;
                    return self.change(Mode { focus: true, ..m });
                }
                Some(_) => {}
                None => self.raw_base = Some(median),
            }
            return None;
        }
        let ms = ms?;
        if self.skip > 0 {
            self.skip -= 1;
            return None;
        }
        self.window.push(ms);
        if let Some(f) = focus {
            self.focus_ms.push(f);
        }
        self.split += split as usize;
        if self.window.len() < WINDOW {
            return None;
        }
        let median = middle(&mut self.window);
        let focus = (self.focus_ms.len() == WINDOW).then(|| middle(&mut self.focus_ms));
        self.focus_ms.clear();
        let (all_split, no_split) = (self.split == WINDOW, self.split == 0);
        self.split = 0;
        if no_split {
            self.fronts[m.threads] = Some((median, focus));
        }
        let busy = median > BUSY * HOP_MS;
        if let Some(t) = self.trial.take() {
            let kept = if t.up { median <= t.median * THREAD_GAIN } else { !busy };
            if !kept {
                if t.up {
                    self.up_after = self.hop + self.up_backoff;
                    self.up_backoff = (self.up_backoff * 2).min(RETRY_MAX);
                } else {
                    self.down_after = self.hop + RETRY;
                }
                return self.change(Mode { threads: t.threads, ..m });
            }
            if t.up {
                self.up_backoff = THREAD_RETRY;
            }
        }
        if busy {
            self.easy = 0;
            if let Some(c) = self.up(m, median) {
                return Some(c);
            }
            // the front alone is over its share, so the separator cannot fit; cut before it runs, it is not heard
            if no_split && told && m.separator && self.auto {
                return self.spare(Mode { separator: false, ..m });
            }
            self.strikes += 1;
            if self.strikes < STRIKES && median <= HOP_MS {
                return None;
            }
            self.strikes = 0;
            if all_split && m.separator && self.auto {
                return self.cut(Mode { separator: false, ..m });
            }
            if no_split && median > RAW * HOP_MS && self.cut_focus {
                return self.raw(m, median);
            }
            return None;
        }
        self.strikes = 0;
        self.hopeless = 0;
        let separator = self.auto && told;
        if separator && no_split {
            let fits = self.fits(m.threads);
            // never run where it is predicted not to fit: off first, then threads tried, then back as soon as they make it fit
            if m.separator && fits == Some(false) {
                return self.spare(Mode { separator: false, ..m });
            }
            let next = (m.threads * 2).min(self.max_threads);
            if !m.separator && fits == Some(false) && next > m.threads && self.fits(next) != Some(false) {
                if let Some(c) = self.up(m, median) {
                    return Some(c);
                }
            }
            if !m.separator && (self.spared && fits == Some(true) || self.hop >= self.retry_at && fits != Some(false)) {
                return self.change(Mode { separator: true, ..m });
            }
            if !m.separator && self.hop >= self.retry_at {
                self.retry_at = self.hop + self.backoff;
            }
        }
        // a thread less, unless the separator it allows would no longer fit
        let keeps = !(separator && m.separator) || self.fits(m.threads / 2) != Some(false);
        if median < EASY * HOP_MS && m.threads > 1 && self.hop >= self.down_after && keeps {
            self.easy += 1;
            if self.easy >= EASY_WINDOWS {
                self.trial = Some(Trial { threads: m.threads, median, up: false });
                return self.change(Mode { threads: m.threads / 2, ..m });
            }
        } else {
            self.easy = 0;
        }
        None
    }
}

fn middle(w: &mut Vec<f64>) -> f64 {
    w.sort_by(f64::total_cmp);
    let m = w[w.len() / 2];
    w.clear();
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    // hops of `ms` each, the separator running while the mode allows it and a sample is in
    fn run(l: &mut Load, hops: usize, sample: bool, mut ms: impl FnMut(Mode, bool) -> f64) -> Vec<Mode> {
        let mut changes = Vec::new();
        for _ in 0..hops {
            let m = l.mode();
            let split = sample && m.separator && m.focus;
            let t = m.focus.then(|| ms(m, split));
            if let Some(c) = l.hop(t, split, t, true) {
                changes.push(c);
            }
        }
        changes
    }

    // a device whose front costs `front` ms on one thread, threads dividing it by `speedup(threads)`
    fn device(front: f64, speedup: fn(usize) -> f64) -> impl Fn(Mode, bool) -> f64 {
        move |m: Mode, split: bool| front * if split { 3.3 } else { 1.0 } / speedup(m.threads)
    }

    #[test]
    fn a_fast_device_keeps_everything_on_one_thread() {
        let mut l = Load::new(None, 4);
        assert!(run(&mut l, 3000, true, device(0.9, |_| 1.0)).is_empty());
        assert_eq!(l.mode(), Mode { focus: true, separator: true, threads: 1 });
    }

    #[test]
    fn a_slow_hop_alone_cuts_nothing() {
        let mut l = Load::new(None, 1);
        let mut n = 0;
        let changes = run(&mut l, 3000, true, |_, _| {
            n += 1;
            if n == 500 {
                600.0
            } else {
                1.0
            }
        });
        assert!(changes.is_empty());
    }

    #[test]
    fn threads_come_before_the_separator() {
        // separator 12 ms on one thread, 6 on two: two threads and the separator kept
        let mut l = Load::new(None, 4);
        run(&mut l, 2000, true, device(3.6, |t| t as f64));
        assert_eq!(l.mode(), Mode { focus: true, separator: true, threads: 2 });
    }

    #[test]
    fn a_thread_that_does_not_help_goes() {
        let mut l = Load::new(None, 4);
        let changes = run(&mut l, 400, true, device(3.6, |_| 1.0));
        assert_eq!(changes[0].threads, 2);
        assert_eq!(changes[1].threads, 1);
    }

    #[test]
    fn a_device_too_slow_for_the_separator_drops_it_before_it_runs() {
        // front 15 ms on one thread, 7.5 on four: the separator would take 25 ms
        let mut l = Load::new(None, 4);
        run(&mut l, 3000, false, device(15.0, |t| (t as f64).min(2.0)));
        assert_eq!(l.mode(), Mode { focus: true, separator: false, threads: 2 });
    }

    #[test]
    fn a_device_too_slow_for_the_front_passes_the_raw_mic_then_tries_again() {
        let mut l = Load::new(None, 2);
        let changes = run(&mut l, 1000, false, device(18.0, |_| 1.0));
        assert!(changes.iter().any(|m| !m.focus));
        let back = run(&mut l, RETRY as usize, false, device(18.0, |_| 1.0));
        assert!(back.iter().any(|m| m.focus));
    }

    #[test]
    fn a_front_alone_over_its_share_drops_the_separator_before_it_runs() {
        // front 11 ms, no thread helps (Galaxy A06 under its learning): the separator is cut before the sample arrives
        let mut l = Load::new(None, 2);
        run(&mut l, 400, false, device(11.0, |_| 1.0));
        assert_eq!(l.mode(), Mode { focus: true, separator: false, threads: 1 });
    }

    #[test]
    fn a_window_over_the_whole_hop_acts_at_once() {
        // separator 20 ms on one thread: cut at the first full window, not after three
        let mut l = Load::new(None, 1);
        let mut hops = 0;
        let mut first = None;
        let ms = device(6.0, |_| 1.0);
        for _ in 0..400 {
            hops += 1;
            let m = l.mode();
            let split = m.separator;
            if l.hop(Some(ms(m, split)), split, Some(ms(m, split)), true).is_some() && first.is_none() {
                first = Some(hops);
            }
        }
        assert_eq!(first, Some(SKIP + WINDOW));
    }

    #[test]
    fn the_raw_mic_takes_the_separator_with_it_and_focus_comes_back_alone() {
        // Focus alone 14 ms a step: over its share, not over the whole step, so it is tried again
        let mut l = Load::new(None, 1);
        run(&mut l, 400, false, device(14.0, |_| 1.0));
        assert_eq!(l.mode(), Mode { focus: false, separator: false, threads: 1 });
        let back = run(&mut l, RETRY as usize + 10, true, device(14.0, |_| 1.0));
        assert_eq!(back[0], Mode { focus: true, separator: false, threads: 1 });
    }

    #[test]
    fn a_separator_that_fits_on_more_threads_gets_them_and_keeps_them() {
        // front 3 ms on one thread, 2.1 on two (Galaxy A16 5G): the separator fits on two, never cut, and no thread comes and goes while it waits for its sample
        let mut l = Load::new(None, 4);
        let changes = run(&mut l, 3000, false, device(3.0, |t| if t > 1 { 1.4 } else { 1.0 }));
        assert_eq!(l.mode(), Mode { focus: true, separator: true, threads: 2 });
        assert!(changes.len() <= 4, "{changes:?}");
    }

    #[test]
    fn the_separator_never_runs_where_it_is_predicted_not_to_fit() {
        // front 3 ms, no thread helps, the sample in after the first window (Galaxy A16 5G's start): the separator, 10 ms, never runs
        let mut l = Load::new(None, 4);
        let mut split_hops = 0;
        for h in 0..3000 {
            let m = l.mode();
            let split = h > 100 && m.separator && m.focus;
            split_hops += split as usize;
            let ms = 3.0 * if split { 3.3 } else { 1.0 };
            l.hop(Some(ms), split, Some(ms), true);
        }
        assert_eq!(split_hops, 0);
    }

    #[test]
    fn thread_trials_that_never_help_space_out() {
        // front 11 ms on any count (Galaxy A06): a trial at 5 s, then twice as late each time
        let mut l = Load::new(None, 2);
        let trials = run(&mut l, 3000, false, device(11.0, |_| 1.0)).iter().filter(|m| m.threads == 2).count();
        assert!(trials <= 4, "{trials} trials");
    }

    #[test]
    fn a_thread_trial_spoiled_by_the_start_is_tried_again_within_seconds() {
        // the first second as slow on any thread count, then threads halve the step: two threads well before RETRY
        let mut l = Load::new(None, 2);
        let mut hops = 0;
        run(&mut l, 800, true, |m, split| {
            hops += 1;
            if hops < 160 {
                12.0
            } else {
                3.6 * if split { 3.3 } else { 1.0 } / m.threads as f64
            }
        });
        assert_eq!(l.mode().threads, 2);
    }

    // hops with Focus at `focus` ms a step, or the raw step at `raw` ms while Focus is cut; the modes it went through
    fn timed(l: &mut Load, hops: usize, focus: f64, raw: f64) -> Vec<Mode> {
        (0..hops)
            .filter_map(|_| {
                let m = l.mode();
                let ms = if m.focus { focus } else { raw };
                l.hop(Some(ms), false, m.focus.then_some(ms), true)
            })
            .collect()
    }

    #[test]
    fn a_busy_start_gets_focus_back_after_10_s() {
        let mut l = Load::new(None, 1);
        let cut = timed(&mut l, 400, 18.0, 8.0);
        assert!(!l.mode().focus, "{cut:?}");
        let back = timed(&mut l, 700, 5.0, 8.0);
        assert!(back.iter().any(|m| m.focus), "Focus back within 10 s and a bit: {back:?}");
    }

    #[test]
    fn a_start_busy_past_15_s_gets_focus_back_after_10_s() {
        // Galaxy A05s: Focus alone at 8 ms, then 14 ms while the print is learnt, raw at 22 s
        let mut l = Load::new(None, 1);
        timed(&mut l, 1250, 8.0, 3.0);
        assert!(l.mode().focus);
        timed(&mut l, 250, 14.0, 3.0);
        assert!(!l.mode().focus);
        let back = timed(&mut l, 700, 6.0, 3.0);
        assert!(back.iter().any(|m| m.focus), "Focus back within 10 s and a bit: {back:?}");
    }

    #[test]
    fn a_device_that_speeds_up_on_the_raw_mic_gets_focus_back_at_once() {
        // cut at the second window, the raw step measured at 8 ms, then 3: back well before any timed try
        let mut l = Load::new(None, 1);
        timed(&mut l, 300, 18.0, 8.0);
        assert!(!l.mode().focus);
        let back = timed(&mut l, 200, 5.0, 3.0);
        assert!(back.iter().any(|m| m.focus), "{back:?}");
    }

    #[test]
    fn a_hopeless_device_stops_trying_on_a_timer() {
        // Focus alone 20 ms a step: two cuts, then no timed try in ten minutes
        let mut l = Load::new(None, 1);
        timed(&mut l, 4000, 20.0, 8.0);
        let later = timed(&mut l, 37_500, 20.0, 8.0);
        assert!(later.is_empty(), "{later:?}");
        // the device speeds up: Focus tried again at once
        assert!(timed(&mut l, 200, 20.0, 3.0).iter().any(|m| m.focus));
    }

    #[test]
    fn the_separator_comes_back_when_the_device_frees_up() {
        let mut l = Load::new(None, 1);
        run(&mut l, 1000, false, device(4.0, |_| 1.0));
        assert!(!l.mode().separator);
        run(&mut l, RETRY as usize + 200, false, device(1.0, |_| 1.0));
        assert!(l.mode().separator);
    }

    #[test]
    fn the_rest_of_the_hop_is_not_multiplied() {
        // 1 ms of Focus in a 3 ms hop: with the separator about 5.5 ms, it fits
        let mut l = Load::new(None, 1);
        for _ in 0..2000 {
            assert!(l.hop(Some(3.0), false, Some(1.0), true).is_none());
        }
    }

    #[test]
    fn no_prediction_without_a_clock_for_focus_or_without_a_separator() {
        let mut l = Load::new(None, 1);
        for _ in 0..2000 {
            assert!(l.hop(Some(4.0), false, None, true).is_none());
        }
        let mut l = Load::new(None, 1);
        for _ in 0..2000 {
            assert!(l.hop(Some(4.0), false, Some(4.0), false).is_none());
        }
    }

    #[test]
    fn forced_never_runs_the_separator_and_false_never_cuts() {
        let mut l = Load::new(Some(true), 1);
        run(&mut l, 1000, true, device(1.0, |_| 1.0));
        assert!(!l.mode().separator);
        assert!(run(&mut l, 1000, false, device(18.0, |_| 1.0)).iter().any(|m| !m.focus));
        let mut l = Load::new(Some(false), 1);
        run(&mut l, 3000, true, device(18.0, |_| 1.0));
        assert_eq!(l.mode(), Mode { focus: true, separator: true, threads: 1 });
    }
}
