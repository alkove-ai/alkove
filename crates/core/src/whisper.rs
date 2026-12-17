use std::collections::VecDeque;
use std::sync::Arc;

use alkove_engine::{Model, Session};

use crate::band::Band;
use crate::cue::{warm_mic, Hiss, SpeechEvent, SpeechParams, SpeechTracker};
use crate::level::{Chunker, InputGain, MicLevel};
use crate::math::exp;
use crate::{js, plan, stream_io, Error, CUE, FOCUS};

const IN: usize = CUE.frame;
const P: usize = 24;
const H: usize = 32;
const FLOATS: usize = 2 * P + 11 * H + 1;
// lab/tse/whisper_gru.py export: the scale of each row of the three matrices, the biases, the output, then the matrices in int8
static HEAD: &[u8; FLOATS * 4 + P * IN + 3 * H * P + 3 * H * H] = include_bytes!("whisper.bin");

const EMA: f64 = 0.4;
const CAP: f64 = 15.0;
const OVER: f64 = 2.0;
// told after 0.1 s of whispered frames over the others, once it has lasted 0.5 s
const HOLD: f64 = 0.1 / 0.03;
const LAST: f64 = 0.5 / 0.03;
const LEAK: f64 = 0.3;
// over: 10 s with nothing whispered, or 0.5 s of a voice
const SILENT: f64 = 10.0 / 0.03;
const VOICE: f64 = 0.5 / 0.03;
// its start is looked for in the last 3 s, over silences of 0.36 s at most
const BACK: usize = 100;
const GAP: usize = 12;

// the log-odds that the voice whispers, from the frames of Cue's speech plan so far: a frame alone says little. 24 units into a GRU of 32
struct Head {
    project: Vec<f32>,
    input: Vec<f32>,
    state: Vec<f32>,
    project_bias: [f32; P],
    // the two gates', the candidate's on its input and on its state
    bias: [f32; 4 * H],
    out: [f32; H],
    c: f32,
    h: [f32; H],
}

fn sigmoid(x: f32) -> f32 {
    (1.0 / (1.0 + exp(-x as f64))) as f32
}

fn tanh(x: f32) -> f32 {
    (2.0 / (1.0 + exp(-2.0 * x as f64)) - 1.0) as f32
}

// w·x + y, row by row
fn add<const R: usize>(w: &[f32], x: &[f32], mut y: [f32; R]) -> [f32; R] {
    for (y, w) in y.iter_mut().zip(w.chunks_exact(x.len())) {
        for (a, b) in w.iter().zip(x) {
            *y += a * b;
        }
    }
    y
}

impl Head {
    fn new() -> Head {
        let f: Vec<f32> = HEAD[..FLOATS * 4].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut q = HEAD[FLOATS * 4..].iter().map(|&b| b as i8 as f32);
        let mut matrix = |scales: &[f32], n: usize| scales.iter().flat_map(|s| q.by_ref().take(n).map(|x| x * s).collect::<Vec<_>>()).collect::<Vec<_>>();
        let (project, input, state) = (matrix(&f[..P], IN), matrix(&f[P..P + 3 * H], P), matrix(&f[P + 3 * H..P + 6 * H], H));
        let f = &f[P + 6 * H..];
        let (project_bias, f) = (std::array::from_fn(|i| f[i]), &f[P..]);
        Head { project, input, state, project_bias, bias: std::array::from_fn(|i| f[i]), out: std::array::from_fn(|i| f[4 * H + i]), c: f[5 * H], h: [0.0; H] }
    }

    fn score(&mut self, frame: &[f32]) -> f64 {
        let at = |i: usize| -> [f32; H] { std::array::from_fn(|k| self.bias[i * H + k]) };
        let x = add(&self.project, frame, self.project_bias).map(tanh);
        let gate = |i: usize| add(&self.state[i * H * H..(i + 1) * H * H], &self.h, add(&self.input[i * H * P..(i + 1) * H * P], &x, at(i))).map(sigmoid);
        let (reset, keep) = (gate(0), gate(1));
        let (new, old) = (add(&self.input[2 * H * P..], &x, at(2)), add(&self.state[2 * H * H..], &self.h, at(3)));
        self.h = std::array::from_fn(|i| (1.0 - keep[i]) * tanh(new[i] + reset[i] * old[i]) + keep[i] * self.h[i]);
        add(&self.out, &self.h, [self.c])[0] as f64
    }
}

// whether the voice on the mic whispers, 30 ms at a time: Cue's speech plan on the mic itself, where Focus has removed nothing
pub struct Whisper {
    net: Session,
    // browsers and phones leave nothing between the sounds, and a whisper on nothing is missed
    hiss: Hiss,
    band: Band,
    head: Head,
    mean: f64,
    held: f64,
    score: f64,
    on: bool,
    // steps since the run of whispered frames began, then since the whisper's start
    since: usize,
    // the mic's power, and whether a voice is in it
    past: VecDeque<(f64, bool)>,
    silent: f64,
    voice: f64,
}

impl Whisper {
    pub fn new(cue: &Arc<Model>) -> Result<Whisper, Error> {
        let mut net = plan(cue, "speech", "cue: a speech plan")?;
        stream_io(&net, "audio", CUE.chunk, "frame", IN)?;
        stream_io(&net, "audio", CUE.chunk, "speech", 1)?;
        let (mut head, mut hiss) = (Head::new(), Hiss::new());
        warm_mic(&mut net, &mut hiss, |net| {
            head.score(net.output("frame").expect("checked"));
        });
        Ok(Whisper { net, hiss, band: Band::new(), head, mean: 0.0, held: 0.0, score: 0.0, on: false, since: 0, past: VecDeque::with_capacity(BACK + 1), silent: 0.0, voice: 0.0 })
    }

    // the log-odds of the last step's frame
    pub fn score(&self) -> f64 {
        self.score
    }

    pub fn on(&self) -> bool {
        self.on
    }

    // steps from the start of the whisper to its telling
    pub fn since(&self) -> usize {
        self.since
    }

    // the probability that the voice whispers now
    pub fn speech(&self) -> f64 {
        1.0 / (1.0 + exp(-self.mean))
    }

    // Some when a whisper has lasted 0.5 s, or is over
    pub fn step(&mut self, chunk: &[f32]) -> Option<bool> {
        let input = self.net.input_mut("audio").expect("checked");
        input.copy_from_slice(chunk);
        self.band.apply(input);
        self.hiss.add(input);
        self.net.run();
        self.score = self.head.score(self.net.output("frame").expect("checked"));
        let speech = self.net.output("speech").expect("checked")[0];
        // the outputs are one step late on the mic
        if let Some(last) = self.past.back_mut() {
            last.1 = speech > 0.7 && self.score < -5.0;
        }
        self.past.push_back((chunk.iter().map(|&x| x as f64 * x as f64).sum::<f64>(), false));
        if self.past.len() > BACK {
            self.past.pop_front();
        }
        self.mean += EMA * (js::max(-CAP, js::min(CAP, self.score)) - self.mean);
        let over = self.mean > OVER;
        if self.on {
            self.silent = if over { 0.0 } else { self.silent + 1.0 };
            let voiced = self.mean < 0.0 && speech > 0.7;
            self.voice = if voiced { self.voice + 1.0 } else { js::max(0.0, self.voice - LEAK) };
            if self.silent < SILENT && self.voice < VOICE {
                return None;
            }
            (self.on, self.held) = (false, 0.0);
            return Some(false);
        }
        self.held = if over { self.held + 1.0 } else { js::max(0.0, self.held - LEAK) };
        self.since = if self.held > 0.0 { self.since + 1 } else { 0 };
        if self.held < HOLD {
            return None;
        }
        let since = self.onset();
        if (since as f64) < LAST {
            return None;
        }
        (self.on, self.silent, self.voice, self.since) = (true, 0.0, 0.0, since);
        Some(true)
    }

    // steps since the whisper's first sound, which the head is sure of only later: from the frames it is sure of, back along the sound, 6 dB over the mic's floor, to a voice at most
    fn onset(&self) -> usize {
        let last = self.past.len() - 1;
        let mut floor: Vec<f64> = self.past.iter().map(|p| p.0).collect();
        floor.sort_by(f64::total_cmp);
        let over = 4.0 * floor[floor.len() / 10];
        let sure = last - self.since.min(last);
        let (mut first, mut gap) = (sure, 0);
        for (i, &(power, voice)) in self.past.iter().enumerate().take(sure).rev() {
            if voice || gap > GAP {
                break;
            }
            (first, gap) = if power > over { (i, 0) } else { (first, gap + 1) };
        }
        if first == sure {
            first += self.past.iter().skip(sure).take_while(|p| p.0 <= over).count();
        }
        (last - first.min(last)).saturating_sub(CUE.lag_steps)
    }
}

// each whisper on the mic, from its first sound to its last, without Focus: cut at the pauses and where a voice takes over
pub struct Whispers {
    whisper: Whisper,
    tracker: SpeechTracker,
    // the gain of a quiet mic, as before Focus
    mic: MicLevel,
    input: InputGain,
    hops: Chunker,
    gained: Vec<f32>,
    chunker: Chunker,
    steps: i64,
}

impl Whispers {
    pub fn new(cue: &Arc<Model>) -> Result<Whispers, Error> {
        Ok(Whispers {
            whisper: Whisper::new(cue)?,
            tracker: SpeechTracker::cue(SpeechParams::default()),
            mic: MicLevel::default(),
            input: InputGain::default(),
            hops: Chunker::new(FOCUS.chunk),
            gained: vec![0.0; FOCUS.chunk],
            chunker: Chunker::new(CUE.chunk),
            steps: 0,
        })
    }

    // 16 kHz samples; times in seconds from the first one
    pub fn push(&mut self, pcm: &[f32], mut on_event: impl FnMut(SpeechEvent)) {
        let mut at = 0;
        while let Some(hop) = self.hops.next(pcm, &mut at) {
            self.mic.hop(hop);
            self.input.hop(hop, self.mic.floor);
            self.input.apply(hop, &mut self.gained);
            let mut at = 0;
            while let Some(chunk) = self.chunker.next(&self.gained, &mut at) {
                let turned = self.whisper.step(chunk);
                let k = self.steps - CUE.lag_steps as i64;
                self.steps += 1;
                let e = if turned == Some(true) {
                    self.tracker.open((k - self.whisper.since() as i64).max(0), k)
                } else {
                    self.tracker.push(if self.whisper.on() { self.whisper.speech() } else { 0.0 }, k)
                };
                e.into_iter().for_each(&mut on_event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_head_follows_the_lab() {
        let mut head = Head::new();
        let scores: Vec<f64> = (0..40).map(|t| head.score(&std::array::from_fn::<f32, IN, _>(|i| ((i * 7 + t * 13) % 11) as f32 / 5.0 - 1.0))).collect();
        for (t, y) in [(0, 1.290), (1, -0.144), (9, -1.660), (39, -5.160)] {
            assert!((scores[t] - y).abs() < 0.1, "{t}: {} {y}", scores[t]);
        }
    }
}
