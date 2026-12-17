use std::collections::VecDeque;

use super::phones::inventory;
use super::{Spot, SpotModels, CHUNK, CLASSES, FRAME, LAG_STEPS};
use crate::lex::{Lex, Spoken};
use crate::math::{exp, ln};
use crate::value::{obj, Value};
use crate::{js, Error, RATE, SPOT_ID};

const NEG: f32 = -1e9;
// the most a frame costs a path, on a sound or waiting: one wrong frame never loses the reader (lab/ALIGNEMENT.md)
const FLOOR: f64 = -6.0;
// a frame whose blank is this far under its best label has a sound in it
const SOUND: f32 = -0.7;
// to leave for any other word, and more the further it is
const JUMP: f32 = 12.0;
// Spot hears a sound this long after it starts, and its last one this long after it ends (the median on five readers)
const LATE_START: f64 = 0.20;
const LATE_END: f64 = 0.13;
// the proof the voice is on the text: what a sound heard there adds, what the path pays taken off. A true sound costs about 0.3, anything else said 2.6 a frame (lab/ALIGNEMENT.md)
const GAIN: f32 = 1.5;
// to take a word after a stop or a jump: four sounds in a row where the reader was, more the further it is
const NEAR: f32 = 6.0;
const MORE: f32 = 3.0;
// reading on: at most this many frames since the last word, and this much proof lost; its first sound is then enough, if it pays for itself
const GAP: i64 = 20;
const DROP: f32 = 1.0;
// this much proof lost, the voice has left the path; or the word was never said
const LOST: f32 = 3.0;
const SLACK: f32 = 6.0;
// the frames a live path is read back over: 7.7 s
const BACK: usize = 256;
// a path this far under the best one is dropped from a file's alignment
const BEAM: f32 = 800.0;
// a recording stops before the transcript's end when that end is this far under the best path
const END: f32 = -30.0;
const JUMPED: u8 = 5;

// a transcript as Spot reads it: one chain of sounds, each of one word
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub lang: String,
    // the pieces between spaces: a word's `index` counts them
    pub words: Vec<String>,
    // the pieces each said word covers, first and last
    units: Vec<(usize, usize)>,
    sounds: Vec<Sound>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sound {
    id: u8,
    unit: u32,
    first: bool,
    // nothing more of its word has to be heard after it
    ends: bool,
    // may be left out: a French ə, a liaison
    may: bool,
    // may follow the sound before, or the one before that, without a blank between
    differs: bool,
    differs2: bool,
}

// a word of the transcript and when it was said, in seconds
#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    pub index: usize,
    pub text: String,
    pub start: f64,
    pub end: f64,
}

impl Said {
    pub fn to_value(&self) -> Value {
        obj([("index", (self.index as f64).into()), ("text", self.text.as_str().into()), ("start", self.start.into()), ("end", self.end.into())])
    }
}

impl Transcript {
    pub fn compile(text: &str, lang: &str, lex: &mut Lex) -> Result<Transcript, Error> {
        let (words, said) = lex.transcript(text, lang)?;
        let lang = lang.split_once('-').map_or(lang, |(l, _)| l);
        Transcript::of(lang, words, said)
    }

    fn of(lang: &str, words: Vec<String>, said: Vec<Spoken>) -> Result<Transcript, Error> {
        let inv = inventory();
        let same = |a: u8, b: u8| inv.same[a as usize - 1].contains(&(b as u32));
        let mut t = Transcript { lang: lang.to_string(), words, units: Vec::new(), sounds: Vec::new() };
        for Spoken { first, last, sounds } in said {
            if sounds.is_empty() || first > last || last >= t.words.len() || sounds.iter().any(|x| x.0 == 0 || x.0 as usize >= CLASSES) {
                return Err(Error::Type("not an Alkove transcript".into()));
            }
            let unit = t.units.len() as u32;
            t.units.push((first, last));
            for (k, (id, may)) in sounds.into_iter().enumerate() {
                let n = t.sounds.len();
                let id = id as u8;
                // one sound held across two words is each one's
                let apart = |back: usize| n >= back && (t.sounds[n - back].unit != unit || !same(id, t.sounds[n - back].id));
                let s = Sound { id, unit, first: k == 0, ends: false, may, differs: apart(1), differs2: n >= 2 && t.sounds[n - 1].may && apart(2) };
                t.sounds.push(s);
            }
        }
        for i in (0..t.sounds.len()).rev() {
            let next = t.sounds.get(i + 1).copied();
            t.sounds[i].ends = next.is_none_or(|n| n.first || n.may && n.ends);
        }
        if t.sounds.is_empty() {
            return Err(Error::Type("align.text: no word to align in this text".into()));
        }
        Ok(t)
    }

    // what crosses from Lex's side to Spot's: { alkove: 'transcript', spot, lang, words, said: [[first, last, ±id…]] }, a sound that may be left out negative
    pub fn to_value(&self) -> Value {
        let mut said: Vec<Vec<f64>> = self.units.iter().map(|&(a, b)| vec![a as f64, b as f64]).collect();
        for s in &self.sounds {
            said[s.unit as usize].push(if s.may { -(s.id as f64) } else { s.id as f64 });
        }
        obj([
            ("alkove", "transcript".into()),
            ("spot", SPOT_ID.into()),
            ("lang", self.lang.as_str().into()),
            ("words", Value::Arr(self.words.iter().map(|w| w.as_str().into()).collect())),
            ("said", Value::Arr(said.into_iter().map(Value::from).collect())),
        ])
    }

    pub fn from_value(v: &Value) -> Result<Transcript, Error> {
        let bad = || Error::Type("not an Alkove transcript".into());
        let s = |k: &str| v.get(k).and_then(Value::str).ok_or_else(bad);
        if s("alkove")? != "transcript" || s("spot")? != SPOT_ID {
            return Err(bad());
        }
        let words = v.get("words").and_then(Value::arr).ok_or_else(bad)?.iter().map(|w| w.str().map(str::to_string).ok_or_else(bad)).collect::<Result<Vec<_>, _>>()?;
        let mut said = Vec::new();
        for u in v.get("said").and_then(Value::arr).ok_or_else(bad)? {
            let n: Vec<f64> = u.arr().ok_or_else(bad)?.iter().map(|x| x.num().ok_or_else(bad)).collect::<Result<_, _>>()?;
            let (Some(&a), Some(&b), Some(ids)) = (n.first(), n.get(1), n.get(2..)) else { return Err(bad()) };
            said.push(Spoken { first: a as usize, last: b as usize, sounds: ids.iter().map(|&x| (x.abs() as u32, x < 0.0)).collect() });
        }
        Transcript::of(s("lang")?, words, said)
    }

    // a said word's pieces, all with its times
    fn said(&self, unit: usize, first: i64, last: i64, each: &mut impl FnMut(Said)) {
        let start = js::max(0.0, first as f64 * FRAME - LATE_START);
        let end = js::max(start, (last + 1) as f64 * FRAME - LATE_END);
        let (a, b) = self.units[unit];
        for index in a..=b {
            each(Said { index, text: self.words[index].clone(), start, end });
        }
    }
}

// each label's log-probability over the best one, the interchangeable ones summed as the wake words read them, at least FLOOR
fn emissions(logp: &[f32], out: &mut [f32; CLASSES]) {
    let best = logp.iter().fold(f64::NEG_INFINITY, |a, &x| js::max(a, x as f64));
    out[0] = js::max(FLOOR, logp[0] as f64 - best) as f32;
    let mut p = [0.0; CLASSES];
    for (p, &x) in p.iter_mut().zip(logp) {
        *p = exp(x as f64);
    }
    for (id, same) in inventory().same.iter().enumerate() {
        let sum: f64 = same.iter().map(|&k| p[k as usize]).sum();
        out[id + 1] = js::max(FLOOR, ln(js::max(sum, 1e-10)) - best) as f32;
    }
}

// the states: 2i + 1 on sound i, 2i in the silence before it, 2n in the one after the last; the best state each may come from, as how far back it is
#[inline(always)]
fn arrive(sounds: &[Sound], v: &[f32], s: usize) -> (f32, u8) {
    let mut best = (v[s], 0);
    let mut from = |back: usize| {
        if v[s - back] > best.0 {
            best = (v[s - back], back as u8);
        }
    };
    let i = s / 2;
    if s % 2 == 1 {
        let x = &sounds[i];
        from(1);
        if i >= 1 {
            if x.differs {
                from(2);
            }
            if sounds[i - 1].may {
                from(3);
                if x.differs2 {
                    from(4);
                }
            }
        }
    } else if i >= 1 {
        from(1);
        if sounds[i - 1].may {
            from(2);
            if i >= 2 {
                from(3);
            }
        }
    }
    best
}

// a word on a path: its first and last frame, and where they are in `path`
#[derive(Debug, Clone, Copy)]
struct Run {
    unit: usize,
    first: i64,
    last: i64,
    at: (usize, usize),
    passage: usize,
    // the path is past its last sound
    done: bool,
}

// a voice followed on its transcript as it comes: one step per frame of Spot, a word told once the path has left it
pub struct Aligner {
    text: Transcript,
    // Spot's step of the first frame
    from: i64,
    v: Vec<f32>,
    back: Vec<u8>,
    // the best state of each frame, where a jump leaves from
    best: Vec<u32>,
    em: Vec<[f32; CLASSES]>,
    far: Vec<f32>,
    t: i64,
    at: usize,
    told: VecDeque<(usize, i64, i64)>,
    path: Vec<(i64, usize, bool)>,
    runs: Vec<Run>,
    // where the path jumps, its ends included
    passages: Vec<usize>,
    // the proof up to each frame of the path
    proof: Vec<f32>,
    // the word after the last one told: where the reader goes on from
    next: usize,
    // the path's end is the reader's, not a chance likeness
    sure: bool,
    // the word being said, and its first frame
    reading: Option<(usize, i64)>,
}

impl Aligner {
    // `from`: the step of Spot's frames it starts at
    pub fn new(text: Transcript, from: usize) -> Aligner {
        let s = 2 * text.sounds.len() + 1;
        let far = (0..text.units.len()).map(|d| JUMP + ln(1.0 + d as f64) as f32).collect();
        let mut v = vec![NEG; s];
        // the beginning is likely, not certain
        for (i, x) in text.sounds.iter().enumerate().filter(|(_, x)| x.first) {
            v[2 * i] = if x.unit == 0 { 0.0 } else { -JUMP };
        }
        Aligner {
            from: from as i64,
            v,
            back: vec![0; s * BACK],
            best: vec![0; BACK],
            em: vec![[0.0; CLASSES]; BACK],
            far,
            t: 0,
            at: 0,
            told: VecDeque::new(),
            path: Vec::with_capacity(BACK),
            runs: Vec::new(),
            passages: Vec::new(),
            proof: Vec::with_capacity(BACK + 1),
            next: 0,
            sure: false,
            reading: None,
            text,
        }
    }

    // the word being said: the last one whose first sounds were heard
    pub fn reading(&self) -> Option<(usize, &str)> {
        let (unit, _) = self.reading?;
        let index = self.text.units[unit].0;
        Some((index, self.text.words[index].as_str()))
    }

    pub fn lang(&self) -> &str {
        &self.text.lang
    }

    pub fn step(&mut self, logp: &[f32], mut each: impl FnMut(Said)) {
        let row = (self.t % BACK as i64) as usize;
        emissions(logp, &mut self.em[row]);
        let (em, sounds, v, n) = (&self.em[row], &self.text.sounds, &mut self.v, 2 * self.text.sounds.len() + 1);
        let back = &mut self.back[row * n..(row + 1) * n];
        let (mut top, mut head) = (NEG, 0);
        // downwards: each state reads the ones before it as the last frame left them
        for s in (0..n).rev() {
            let (mut x, mut from) = arrive(sounds, v, s);
            if s % 2 == 1 {
                let sound = &sounds[s / 2];
                // the last frame's best path sits at 0
                if sound.first && -self.far[self.at.abs_diff(sound.unit as usize)] > x {
                    (x, from) = (-self.far[self.at.abs_diff(sound.unit as usize)], JUMPED);
                }
                x += em[sound.id as usize];
            } else {
                x += em[0];
            }
            back[s] = from;
            v[s] = x;
            if x > top {
                (top, head) = (x, s);
            }
        }
        for x in v.iter_mut() {
            *x -= top;
        }
        self.best[row] = head as u32;
        let unit = sounds[if head % 2 == 1 { head / 2 } else { (head / 2).saturating_sub(1) }].unit as usize;
        self.read_back(head);
        self.tell(&mut each);
        self.at = if self.sure { unit } else { self.next.min(self.text.units.len() - 1) };
        self.t += 1;
    }

    // the best path's words over the last BACK frames
    fn read_back(&mut self, head: usize) {
        let n = self.v.len();
        let oldest = (self.t + 1 - BACK as i64).max(0);
        self.path.clear();
        let (mut s, mut f) = (head, self.t);
        while f >= oldest {
            let row = (f % BACK as i64) as usize;
            let from = self.back[row * n + s];
            self.path.push((f, s, from == JUMPED));
            if from != JUMPED {
                s -= from as usize;
            } else if f > oldest {
                s = self.best[((f - 1) % BACK as i64) as usize] as usize;
            }
            f -= 1;
        }
        self.path.reverse();
        self.runs.clear();
        self.passages.clear();
        self.passages.push(0);
        self.proof.clear();
        self.proof.push(0.0);
        let mut was = usize::MAX;
        for k in 0..self.path.len() {
            let (f, s, jumped) = self.path[k];
            if jumped && k > 0 {
                self.passages.push(k);
            }
            let passage = self.passages.len() - 1;
            let i = s / 2;
            let em = &self.em[(f % BACK as i64) as usize];
            let mut proof = self.proof[k];
            if em[0] < SOUND {
                proof += if s % 2 == 1 { em[self.text.sounds[i].id as usize] } else { em[0] };
            }
            if s % 2 == 1 && (i != was || jumped) {
                proof += GAIN;
                was = i;
            }
            self.proof.push(proof);
            let last = self.runs.last_mut().filter(|r| r.passage == passage);
            if s % 2 == 0 {
                if let (Some(r), true) = (last, i > 0 && self.text.sounds[i - 1].ends) {
                    r.done = true;
                }
                continue;
            }
            let unit = self.text.sounds[i].unit as usize;
            match last {
                Some(r) if r.unit == unit => (r.last, r.at.1) = (f, k),
                last => {
                    if let Some(r) = last {
                        r.done = true;
                    }
                    self.runs.push(Run { unit, first: f, last: f, at: (k, k), passage, done: false });
                }
            }
        }
        self.passages.push(self.path.len());
    }

    // whether the proof gathered from this word on gets to `need` before the voice leaves the path
    fn proven(&self, (first, last): (usize, usize), need: f32) -> bool {
        let start = self.proof[first];
        let to = self.passages.iter().copied().find(|&p| p > last).unwrap_or(self.path.len());
        for k in last + 1..=to {
            if self.proof[k] - start >= need {
                return true;
            }
            if self.proof[k] - start < -SLACK {
                return false;
            }
        }
        false
    }

    fn tell(&mut self, each: &mut impl FnMut(Said)) {
        let oldest = self.t - BACK as i64;
        while self.told.front().is_some_and(|x| x.2 < oldest) {
            self.told.pop_front();
        }
        // the last word of this passage the voice did say: its last frame, and the proof there
        let mut flow: Option<(i64, f32)> = None;
        let here = self.passages[self.passages.len() - 2];
        let mut heard = None;
        for k in 0..self.runs.len() {
            let r = self.runs[k];
            if k > 0 && self.runs[k - 1].passage != r.passage {
                flow = None;
            }
            let start = self.proof[r.at.0];
            // told already, on this path or on another one that went through the same word then
            let known = self.told.iter().any(|&(u, a, b)| u == r.unit && a <= r.last + 1 && r.first <= b + 1);
            if !known {
                let follows = flow.is_some_and(|(f, p)| r.first - f <= GAP && p - start <= DROP);
                // the text's last sounds may be fewer than it takes
                let left = self.text.sounds.iter().rev().take_while(|x| x.unit as usize >= r.unit).take(9).count() as f32 * GAIN - 1.0;
                let need = (NEAR + MORE * ln(1.0 + r.unit.abs_diff(self.next) as f64) as f32).min(left.max(GAIN));
                if !self.proven(r.at, if follows { 0.0 } else { need }) {
                    continue;
                }
                if r.done {
                    self.told.push_back((r.unit, r.first, r.last));
                    self.next = r.unit + 1;
                    self.text.said(r.unit, self.from + r.first - LAG_STEPS, self.from + r.last - LAG_STEPS, each);
                }
            }
            flow = Some((r.last, self.proof[r.at.1 + 1]));
            heard = Some((r.at.0, r.unit, r.first));
        }
        let heard = heard.filter(|x| x.0 >= here);
        self.sure = heard.is_some() && flow.is_some_and(|(_, p)| p - self.proof[self.path.len()] <= LOST);
        // a path that changes its mind on the past moves nothing
        if let Some((_, unit, first)) = heard.filter(|x| self.sure && self.reading.is_none_or(|(_, f)| x.2 > f)) {
            self.reading = Some((unit, first));
        }
    }
}

// a whole recording of the transcript said in its order: each frame's backpointers, kept for the states near the best one
pub struct Whole {
    text: Transcript,
    v: Vec<f32>,
    // the states still alive, and each frame's: the first one, where its backpointers start
    from: usize,
    to: usize,
    rows: Vec<(u32, u32)>,
    back: Vec<u8>,
}

impl Whole {
    pub fn new(text: Transcript) -> Whole {
        let mut v = vec![NEG; 2 * text.sounds.len() + 1];
        v[0] = 0.0;
        Whole { text, v, from: 0, to: 1, rows: Vec::new(), back: Vec::new() }
    }

    pub fn step(&mut self, logp: &[f32]) {
        let mut em = [0.0; CLASSES];
        emissions(logp, &mut em);
        let (sounds, v) = (&self.text.sounds, &mut self.v);
        // a frame moves a path by 4 states at most
        self.to = (self.to + 4).min(v.len());
        let at = self.back.len();
        self.rows.push((self.from as u32, at as u32));
        self.back.resize(at + self.to - self.from, 0);
        let mut top = NEG;
        for s in (self.from..self.to).rev() {
            let (x, from) = arrive(sounds, v, s);
            v[s] = x + if s % 2 == 1 { em[sounds[s / 2].id as usize] } else { em[0] };
            self.back[at + s - self.from] = from;
            top = top.max(v[s]);
        }
        for x in &mut v[self.from..self.to] {
            *x -= top;
        }
        while v[self.from] < -BEAM {
            v[self.from] = NEG;
            self.from += 1;
        }
        while v[self.to - 1] < -BEAM {
            v[self.to - 1] = NEG;
            self.to -= 1;
        }
    }

    // every word said, in the transcript's order; the words after the recording's end are left out
    pub fn end(self) -> Vec<Said> {
        let n = self.v.len();
        // the end of the text unless the recording clearly stops before it
        let best = (self.from..self.to).fold(self.from, |a, s| if self.v[s] > self.v[a] { s } else { a });
        let mut s = [n - 1, n - 2].into_iter().filter(|&s| self.v[s] > END).fold(None, |a: Option<usize>, s| if a.is_none_or(|a| self.v[s] > self.v[a]) { Some(s) } else { a }).unwrap_or(best);
        let mut spans: Vec<Option<(i64, i64)>> = vec![None; self.text.units.len()];
        for (f, &(from, at)) in self.rows.iter().enumerate().rev() {
            if s % 2 == 1 {
                let w = &mut spans[self.text.sounds[s / 2].unit as usize];
                *w = Some((f as i64, w.map_or(f as i64, |x| x.1)));
            }
            s -= self.back[at as usize + s - from as usize] as usize;
        }
        let mut out = Vec::new();
        for (u, w) in spans.iter().enumerate() {
            if let Some((a, b)) = *w {
                self.text.said(u, a - LAG_STEPS, b - LAG_STEPS, &mut |x| out.push(x));
            }
        }
        out
    }
}

// a recording at 16 kHz, pushed in blocks of any size, aligned as a whole
pub struct FileAligner {
    spot: Spot,
    whole: Whole,
    samples: usize,
}

impl FileAligner {
    pub fn new(models: &SpotModels, text: Transcript) -> Result<FileAligner, Error> {
        let mut spot = Spot::new(&models.only(std::slice::from_ref(&text.lang))?.without_lang())?;
        spot.warm();
        Ok(FileAligner { spot, whole: Whole::new(text), samples: 0 })
    }

    pub fn push(&mut self, pcm: &[f32]) {
        self.samples += pcm.len();
        let whole = &mut self.whole;
        self.spot.push(pcm, |_, frames, _| whole.step(frames[0].1));
    }

    pub fn end(mut self) -> Vec<Said> {
        let secs = self.samples as f64 / RATE;
        // the last block, and the frames Spot still holds
        self.push(&[0.0; CHUNK * (LAG_STEPS as usize + 1)]);
        let mut said = self.whole.end();
        for w in &mut said {
            w.start = js::min(w.start, secs);
            w.end = js::min(w.end, secs);
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // each sound one frame, a blank after it
    fn voice(ids: &[u8]) -> Vec<Vec<f32>> {
        let one = |id: usize| (0..CLASSES).map(|k| if k == id { 0.0 } else { -12.0 }).collect::<Vec<f32>>();
        ids.iter().flat_map(|&i| [one(i as usize), one(0)]).collect()
    }

    // ten words of four sounds, none alike
    fn text() -> (Transcript, Vec<Vec<u8>>) {
        let mut x = 7u32;
        let mut id = || {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (x >> 16) as u8 % 65 + 1
        };
        let said: Vec<Vec<u8>> = (0..10).map(|_| (0..4).map(|_| id()).collect()).collect();
        let words = (0..10).map(|i| format!("w{i}")).collect();
        let spoken = said.iter().enumerate().map(|(i, w)| Spoken { first: i, last: i, sounds: w.iter().map(|&x| (x as u32, false)).collect() }).collect();
        (Transcript::of("en", words, spoken).unwrap(), said)
    }

    fn live(t: Transcript, frames: &[Vec<f32>]) -> Vec<usize> {
        let mut a = Aligner::new(t, 0);
        let mut out = Vec::new();
        for f in frames {
            a.step(f, |w| out.push(w.index));
        }
        out
    }

    #[test]
    fn follows_the_order_a_skip_and_a_repeat() {
        let (t, said) = text();
        let say = |order: &[usize]| voice(&order.iter().flat_map(|&i| said[i].clone()).collect::<Vec<_>>());
        for order in [&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9][..], &[0, 1, 2, 6, 7, 8, 9], &[0, 1, 2, 3, 1, 2, 3, 4]] {
            assert_eq!(live(t.clone(), &say(order)), order);
        }
    }

    #[test]
    fn the_word_being_said_moves_on_its_own_sounds_only() {
        let (t, said) = text();
        let mut a = Aligner::new(t, 0);
        let mut hear = |ids: &[u8]| {
            let mut seen = Vec::new();
            for f in voice(ids) {
                a.step(&f, |_| ());
                let now = a.reading().map(|r| r.0);
                if seen.last() != Some(&now) {
                    seen.push(now);
                }
            }
            seen
        };
        assert_eq!(hear(&[]), []);
        assert_eq!(hear(&said[..3].concat()), [None, Some(0), Some(1), Some(2)]);
        // a silence, then half of the next word among other sounds
        let other: Vec<u8> = (1..66).filter(|x| !said.concat().contains(x)).collect();
        assert_eq!(hear(&[0; 40]), [Some(2)]);
        assert_eq!(hear(&[&other[..6], &said[3][..2], &other[6..12]].concat()), [Some(2)]);
        assert_eq!(hear(&said[3..7].concat()).last(), Some(&Some(6)));
        // something else said right after a word, then back to the beginning
        assert_eq!(hear(&other[..8]), [Some(6)]);
        assert_eq!(hear(&said[..3].concat()).last(), Some(&Some(2)));
    }

    #[test]
    fn a_whole_recording_gives_every_word_in_order() {
        let (t, said) = text();
        let mut w = Whole::new(t);
        for f in voice(&said.concat()) {
            w.step(&f);
        }
        let got = w.end();
        assert_eq!(got.iter().map(|x| x.index).collect::<Vec<_>>(), (0..10).collect::<Vec<_>>());
        assert!(got.windows(2).all(|w| w[0].start <= w[1].start && w[0].end <= w[1].end));
    }

    #[test]
    fn a_transcript_crosses_as_a_value() {
        let (t, _) = text();
        assert_eq!(Transcript::from_value(&t.to_value()).unwrap(), t);
        assert!(Transcript::from_value(&Value::Null).is_err());
    }
}
