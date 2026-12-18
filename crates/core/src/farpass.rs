// the user's voice Focus keeps removing: Timbre hears the print's voice on the mic where the output sits 10 dB under it; past BOUND of such windows the mic passes for the session
use std::collections::VecDeque;
use std::sync::Arc;

use alkove_engine::Model;

use crate::math::log10;
use crate::timbre::{dot, threshold, Level, Timbre};
use crate::Error;

pub const WIN: usize = 24000;
pub const HOP: usize = 8000;
// mine::THR: the print's voice
pub const HEARD: f64 = 0.45;
pub const CUT_DB: f64 = -10.0;
pub const FLOOR_DB: f64 = -70.0;
pub const MIN: usize = 12;
// the highest share any near session reached, on real calls, meeting headsets and made-up scenes
pub const BOUND: f64 = 0.833;

#[derive(Default)]
pub struct Tally {
    n: usize,
    lost: usize,
    far: bool,
}

impl Tally {
    pub fn add(&mut self, removed: bool) {
        self.n += 1;
        self.lost += usize::from(removed);
        self.far |= self.n >= MIN && self.lost as f64 / self.n as f64 > BOUND;
    }

    pub fn far(&self) -> bool {
        self.far
    }
}

// the sample a Focus that reads one gets from the stream, grown as it comes: the wake word's audio when there is one, then each window where the print's voice is verified, handed over anew at each until KEPT windows are in
pub const KEPT: usize = 3;

#[derive(Default)]
pub struct Pool {
    on: bool,
    seed: Vec<f32>,
    wins: Vec<Vec<f32>>,
    fresh: bool,
}

impl Pool {
    pub fn start(&mut self, on: bool) {
        *self = Pool { on, ..Pool::default() };
    }

    // the wake word's audio, surely the user's: the sample starts over from it
    pub fn seed(&mut self, pcm: &[f32]) {
        if self.on {
            (self.seed, self.fresh) = (pcm.to_vec(), true);
            self.wins.clear();
        }
    }

    pub fn add(&mut self, window: Vec<f32>) {
        if self.on && self.wins.len() < KEPT {
            self.wins.push(window);
            self.fresh = true;
        }
    }

    // everything gathered, once something new came in; nothing after KEPT windows
    pub fn sample(&mut self) -> Option<Vec<f32>> {
        if !self.on || !self.fresh {
            return None;
        }
        self.fresh = false;
        let out = self.seed.iter().chain(self.wins.iter().flatten()).copied().collect();
        if self.wins.len() >= KEPT {
            self.on = false;
        }
        Some(out)
    }
}

// Timbre's score of a window against the print: on a thread of its own natively, so the step never runs it; in place in wasm. Either way the score is used HOP samples after its window, the same everywhere
#[cfg(not(target_arch = "wasm32"))]
struct Scorer {
    todo: std::sync::mpsc::Sender<(Vec<f32>, Vec<f32>)>,
    // only to make the chain Sync for its hosts: reached through get_mut, never locked
    back: std::sync::Mutex<std::sync::mpsc::Receiver<f64>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Scorer {
    fn new(timbre: &Arc<Model>) -> Result<Scorer, Error> {
        let mut timbre = Timbre::new(timbre)?;
        let (todo, windows) = std::sync::mpsc::channel::<(Vec<f32>, Vec<f32>)>();
        let (done, back) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("alkove-farpass".into())
            .spawn(move || {
                for (w, p) in windows {
                    if done.send(score(&mut timbre, &w, &p)).is_err() {
                        return;
                    }
                }
            })
            .expect("a Timbre thread");
        Ok(Scorer { todo, back: std::sync::Mutex::new(back) })
    }

    fn send(&mut self, w: Vec<f32>, print: Vec<f32>) {
        let _ = self.todo.send((w, print));
    }

    // the oldest window's score, waited for if Timbre is not done with it
    fn take(&mut self) -> f64 {
        self.back.get_mut().ok().and_then(|b| b.recv().ok()).unwrap_or(-1.0)
    }
}

#[cfg(target_arch = "wasm32")]
struct Scorer {
    timbre: Timbre,
    back: VecDeque<f64>,
}

#[cfg(target_arch = "wasm32")]
impl Scorer {
    fn new(timbre: &Arc<Model>) -> Result<Scorer, Error> {
        Ok(Scorer { timbre: Timbre::new(timbre)?, back: VecDeque::new() })
    }

    fn send(&mut self, w: Vec<f32>, print: Vec<f32>) {
        let s = score(&mut self.timbre, &w, &print);
        self.back.push_back(s);
    }

    fn take(&mut self) -> f64 {
        self.back.pop_front().unwrap_or(-1.0)
    }
}

// Timbre fails only on a window of the wrong length: never here
fn score(timbre: &mut Timbre, w: &[f32], print: &[f32]) -> f64 {
    timbre.window(w).map_or(-1.0, |c| dot(print, &c.id))
}

// a window sent to Timbre, its levels taken when it was cut
struct Pending {
    due: usize,
    seen: usize,
    w: Vec<f32>,
    lm: f64,
    lo: f64,
    restarts: u32,
}

pub struct FarPass {
    timbre: Timbre,
    scorer: Scorer,
    pending: VecDeque<Pending>,
    mic: Vec<f32>,
    out: Vec<f32>,
    at: usize,
    seen: usize,
    tally: Tally,
    restarts: u32,
    // the mic's windows where the print's voice was heard, none over another, until Focus has its sample
    pool: Pool,
    pooled: usize,
}

fn db(x: impl Iterator<Item = f32>) -> f64 {
    let (mut s, mut n) = (0.0, 0usize);
    for v in x {
        s += v as f64 * v as f64;
        n += 1;
    }
    10.0 * log10(s / n.max(1) as f64 + 1e-12)
}

impl FarPass {
    pub fn new(timbre: &Arc<Model>) -> Result<FarPass, Error> {
        Ok(FarPass {
            timbre: Timbre::new(timbre)?,
            scorer: Scorer::new(timbre)?,
            pending: VecDeque::new(),
            mic: vec![0.0; WIN],
            out: vec![0.0; WIN],
            at: 0,
            seen: 0,
            tally: Tally::default(),
            restarts: 0,
            pool: Pool::default(),
            pooled: 0,
        })
    }

    // keeps the mic's windows where the print's voice is heard (a Focus that reads a sample of it); false stops and forgets them
    pub fn pool(&mut self, on: bool) {
        self.pool.start(on);
        self.pooled = self.seen.saturating_sub(WIN);
    }

    pub fn pooling(&self) -> bool {
        self.pool.on
    }

    // the wake word's audio as the start of the sample
    pub fn seed(&mut self, pcm: &[f32]) {
        self.pool.seed(pcm);
    }

    // the user's voice as the stream gives it, when there is one to read (Pool::sample)
    pub fn sample(&mut self) -> Option<Vec<f32>> {
        self.pool.sample()
    }

    pub fn far(&self) -> bool {
        self.tally.far()
    }

    // the print of a voice heard alone, the wake word's
    pub fn embed(&mut self, pcm: &[f32]) -> Option<Vec<f32>> {
        self.timbre.embed(pcm, "wake").ok().map(|v| v.embedding().to_vec())
    }

    // a new command: the count starts over
    pub fn restart(&mut self) {
        self.tally = Tally::default();
        self.restarts += 1;
    }

    // the mic as it came in and the output, aligned; one window every HOP once WIN were seen, none while `scoring` is off (Focus does not run)
    pub fn push(&mut self, mic: &[f32], out: &[f32], print: Option<&[f32]>, scoring: bool) {
        for (&m, &o) in mic.iter().zip(out) {
            self.mic[self.at] = m;
            self.out[self.at] = o;
            self.at = (self.at + 1) % WIN;
            self.seen += 1;
            while self.pending.front().is_some_and(|p| p.due <= self.seen) {
                let p = self.pending.pop_front().expect("a window waits");
                let score = self.scorer.take();
                self.heard(p, score);
            }
            if !scoring || self.seen < WIN || !(self.seen - WIN).is_multiple_of(HOP) || (self.tally.far() && !self.pool.on) {
                continue;
            }
            let Some(p) = print else { continue };
            let w: Vec<f32> = (0..WIN).map(|i| self.mic[(self.at + i) % WIN]).collect();
            let lm = db(w.iter().copied());
            if lm < FLOOR_DB {
                continue;
            }
            let lo = db((0..WIN).map(|i| self.out[(self.at + i) % WIN]));
            self.scorer.send(w.clone(), p.to_vec());
            self.pending.push_back(Pending { due: self.seen + HOP, seen: self.seen, w, lm, lo, restarts: self.restarts });
        }
    }

    // a window's score, HOP samples after it was cut
    fn heard(&mut self, p: Pending, score: f64) {
        if score < HEARD {
            return;
        }
        let removed = p.lo - p.lm <= CUT_DB;
        // for the sample, a window Timbre verifies at its strict level against a long print and that Focus did not cut: another voice it took for the user's would end up kept
        if self.pool.on && !removed && p.seen.saturating_sub(self.pooled) >= WIN && score >= threshold(Level::Strict, WIN as f64 / 16000.0, 24.0) {
            self.pool.add(p.w);
            self.pooled = p.seen;
        }
        if self.tally.far() || p.restarts != self.restarts {
            return;
        }
        self.tally.add(removed);
    }
}

// a wake word is the user's for sure: Focus's output against the mic over the word decides far at once, without MIN windows
pub const RECENT: usize = 4 * 16000;
pub const WAKE_MIN: usize = 4800;

// the last RECENT samples of the mic and of Focus's output, aligned, by input sample
pub struct Kept {
    mic: Vec<f32>,
    out: Vec<f32>,
    end: u64,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept { mic: vec![0.0; RECENT], out: vec![0.0; RECENT], end: 0 }
    }
}

impl Kept {
    // `at`: the input sample of mic[0] and out[0], negative before the first
    pub fn push(&mut self, at: i64, mic: &[f32], out: &[f32]) {
        for (i, (&m, &o)) in mic.iter().zip(out).enumerate() {
            let k = at + i as i64;
            if k < 0 {
                continue;
            }
            self.mic[k as usize % RECENT] = m;
            self.out[k as usize % RECENT] = o;
            self.end = k as u64 + 1;
        }
    }

    // Focus's level against the mic's over input samples [a, b), dB: None when fewer than WAKE_MIN of them are kept or the mic is silent
    pub fn gap(&self, a: u64, b: u64) -> Option<f64> {
        let a = a.max(self.end.saturating_sub(RECENT as u64));
        let b = b.min(self.end);
        if b < a + WAKE_MIN as u64 {
            return None;
        }
        let idx = (a..b).map(|k| k as usize % RECENT);
        let lm = db(idx.clone().map(|k| self.mic[k]));
        (lm >= FLOOR_DB).then(|| db(idx.map(|k| self.out[k])) - lm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Timbre and the enrollment fixture of the SDK (packages/alkove): None where they are not fetched
    fn timbre_and_voice() -> Option<(Arc<Model>, Vec<f32>)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove");
        let model = Arc::new(Model::load(&std::fs::read(root.join(".cache/models/alkove-timbre-1.alk")).ok()?).unwrap());
        let b = std::fs::read(root.join("test/fixtures/enroll.wav")).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
        Some((model, b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect()))
    }

    #[test]
    fn a_windows_score_lands_one_hop_after_it_and_none_without_focus() {
        let Some((t, voice)) = timbre_and_voice() else { return };
        let print = Timbre::new(&t).unwrap().embed(&voice, "app").unwrap().embedding().to_vec();
        let mut fp = FarPass::new(&t).unwrap();
        fp.pool(true);
        let cut = WIN + HOP - 1;
        fp.push(&voice[..cut], &voice[..cut], Some(&print), true);
        assert!(fp.sample().is_none(), "the first window, cut at WIN, is not used before WIN + HOP");
        fp.push(&voice[cut..cut + 1], &voice[cut..cut + 1], Some(&print), true);
        assert_eq!(fp.sample().map(|s| s.len()), Some(WIN));
        let mut fp = FarPass::new(&t).unwrap();
        fp.pool(true);
        fp.push(&voice[..cut + 1], &voice[..cut + 1], Some(&print), false);
        assert!(fp.sample().is_none());
    }

    #[test]
    fn sample_grows_from_the_seed() {
        let mut p = Pool::default();
        p.add(vec![1.0; 2]);
        assert!(p.sample().is_none());
        p.start(true);
        assert!(p.sample().is_none());
        p.seed(&[9.0]);
        assert_eq!(p.sample().unwrap(), [9.0]);
        assert!(p.sample().is_none());
        for k in 0..3 {
            p.add(vec![k as f32; 2]);
            assert_eq!(p.sample().unwrap().len(), 1 + 2 * (k + 1));
        }
        assert_eq!(p.sample(), None);
        p.add(vec![4.0; 2]);
        assert!(p.sample().is_none());
    }

    #[test]
    fn wake_gap_over_the_word() {
        let mut k = Kept::default();
        let (mic, quiet) = (vec![0.1f32; 256], vec![0.001f32; 256]);
        for h in 0..100 {
            k.push(h * 256 - 256, &mic, if h < 50 { &mic } else { &quiet });
        }
        assert!(k.gap(0, 1000).is_none());
        assert!(k.gap(1000, 10000).unwrap().abs() < 1e-6);
        assert!((k.gap(14000, 24000).unwrap() + 40.0).abs() < 1e-3);
        assert!(k.gap(0, 1_000_000).is_some());
        assert!(k.gap(40000, 50000).is_none());
    }

    #[test]
    fn passes_once_past_the_bound() {
        let mut t = Tally::default();
        for _ in 0..MIN - 1 {
            t.add(true);
        }
        assert!(!t.far());
        t.add(true);
        assert!(t.far());
        let mut t = Tally::default();
        for k in 0..100 {
            t.add(k % 10 != 0);
        }
        assert!(t.far() == (0.9 > BOUND));
        let mut t = Tally::default();
        for k in 0..100 {
            t.add(k % 4 != 0);
        }
        assert!(!t.far());
    }
}
