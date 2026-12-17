use std::sync::Arc;

use alkove_engine::{Model, Session};

use crate::band::Band;
use crate::math::exp;
use crate::{js, plan, stream_io, Error, CUE};

const IN: usize = CUE.frame;
const HIDDEN: usize = 32;
// lab/tse/whisper_sdk.py head: each hidden unit's scale and bias, its output weight, the output bias, then its 192 weights in int8
static HEAD: &[u8; HIDDEN * 12 + 4 + HIDDEN * IN] = include_bytes!("whisper.bin");

const EMA: f64 = 0.2;
const CAP: f64 = 15.0;
const OVER: f64 = 2.75;
// whispered frames over the others, 1 s of them: a cough, a breath or a knock is shorter
const HOLD: f64 = 1.0 / 0.03;
const LEAK: f64 = 0.3;
// over: 10 s with nothing whispered, or 0.5 s of a voice
const SILENT: f64 = 10.0 / 0.03;
const VOICE: f64 = 0.5 / 0.03;

// the log-odds that a frame of Cue's speech plan is whispered
struct Head {
    w: Vec<f32>,
    b: [f32; HIDDEN],
    v: [f32; HIDDEN],
    c: f32,
}

impl Head {
    fn new() -> Head {
        let f = |i: usize| f32::from_le_bytes(HEAD[4 * i..4 * i + 4].try_into().expect("4 bytes"));
        let q = &HEAD[HIDDEN * 12 + 4..];
        Head { w: (0..HIDDEN * IN).map(|i| q[i] as i8 as f32 * f(i / IN)).collect(), b: std::array::from_fn(|i| f(HIDDEN + i)), v: std::array::from_fn(|i| f(2 * HIDDEN + i)), c: f(3 * HIDDEN) }
    }

    fn score(&self, frame: &[f32]) -> f64 {
        let mut y = self.c as f64;
        for (i, w) in self.w.as_chunks::<IN>().0.iter().enumerate() {
            let mut x = self.b[i];
            for (a, b) in w.iter().zip(frame) {
                x += a * b;
            }
            y += self.v[i] as f64 * gelu(x as f64);
        }
        y
    }
}

// Abramowitz and Stegun 7.1.26, 1.5e-7
fn gelu(x: f64) -> f64 {
    let z = x.abs() * std::f64::consts::FRAC_1_SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let tail = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429)))) * exp(-z * z) / 2.0;
    x * if x < 0.0 { tail } else { 1.0 - tail }
}

// whether the voice on the mic whispers, 30 ms at a time: Cue's speech plan on the mic itself, where Focus has removed nothing
pub struct Whisper {
    net: Session,
    band: Band,
    head: Head,
    mean: f64,
    held: f64,
    score: f64,
    on: bool,
    // steps since the run of whispered frames began
    since: usize,
    silent: f64,
    voice: f64,
}

impl Whisper {
    pub fn new(cue: &Arc<Model>) -> Result<Whisper, Error> {
        let net = plan(cue, "speech", "cue: a speech plan")?;
        stream_io(&net, "audio", CUE.chunk, "frame", IN)?;
        stream_io(&net, "audio", CUE.chunk, "speech", 1)?;
        Ok(Whisper { net, band: Band::new(), head: Head::new(), mean: 0.0, held: 0.0, score: 0.0, on: false, since: 0, silent: 0.0, voice: 0.0 })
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

    // Some when a whisper has lasted 1 s, or is over
    pub fn step(&mut self, chunk: &[f32]) -> Option<bool> {
        let input = self.net.input_mut("audio").expect("checked");
        input.copy_from_slice(chunk);
        self.band.apply(input);
        self.net.run();
        self.score = self.head.score(self.net.output("frame").expect("checked"));
        self.mean += EMA * (js::max(-CAP, js::min(CAP, self.score)) - self.mean);
        let over = self.mean > OVER;
        if self.on {
            self.silent = if over { 0.0 } else { self.silent + 1.0 };
            let voiced = self.mean < 0.0 && self.net.output("speech").expect("checked")[0] > 0.7;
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
        (self.on, self.silent, self.voice) = (true, 0.0, 0.0);
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gelu_follows_erf() {
        for (x, y) in [(-3.0, -0.0040496940), (-0.5, -0.1542687694), (0.0, 0.0), (0.7, 0.5306), (2.0, 1.9544997361)] {
            assert!((gelu(x) - y).abs() < 1e-4, "{x}: {}", gelu(x));
        }
    }
}
