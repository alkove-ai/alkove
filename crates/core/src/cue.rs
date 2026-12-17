use std::sync::Arc;

use alkove_engine::{Model, Session};

use crate::band::Band;
use crate::level::Chunker;
use crate::{js, plan, stream_io, Error, CUE, RATE};

// 1 s, in steps
const WARM: usize = 33;

// the faint hiss of a quiet mic, -65 dBFS, the same samples on every machine
pub(crate) struct Hiss(u32);

impl Hiss {
    pub(crate) fn new() -> Hiss {
        Hiss(1)
    }

    pub(crate) fn add(&mut self, pcm: &mut [f32]) {
        for x in pcm {
            self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
            *x += ((self.0 >> 8) as f32 / 8388608.0 - 1.0) * 1e-3;
        }
    }
}

// a second of a quiet mic: from nothing, the speech head takes seconds to hear a voice already talking; from zeros, it takes the mic's hiss for one
pub(crate) fn warm_mic(net: &mut Session, hiss: &mut Hiss, mut each: impl FnMut(&Session)) {
    for _ in 0..WARM {
        let input = net.input_mut("audio").expect("checked");
        input.fill(0.0);
        hiss.add(input);
        net.run();
        each(net);
    }
}

// speech probability every 30 ms; frame k covers samples [480k, 480k + 480) of what Cue was given
pub struct Cue {
    net: Session,
    chunker: Chunker,
    steps: usize,
    band: Band,
    // the end of turn head, on the speech plan's frame of each step; None for a Cue without it
    turn: Option<Session>,
    // Cue's own speech head on that frame, when the file has one: Spot keeps the speech plan's
    vad: Option<Session>,
    // 1 while the far end speaks, for a turn head that reads it
    far_end: f32,
}

impl Cue {
    pub const DELAY: usize = CUE.chunk * CUE.lag_steps;

    pub fn new(model: &Arc<Model>) -> Result<Cue, Error> {
        let net = plan(model, "speech", "cue: a speech plan")?;
        stream_io(&net, "audio", CUE.chunk, "speech", 1)?;
        let on_frame = |name: &str, outputs: &[&str]| -> Result<Option<Session>, Error> {
            let Some(i) = model.plans().iter().position(|p| p.name == name) else { return Ok(None) };
            let s = Session::of(model.clone(), i)?;
            stream_io(&net, "audio", CUE.chunk, "frame", CUE.frame)?;
            for o in outputs {
                stream_io(&s, "frame", CUE.frame, o, 1)?;
            }
            if s.plan().inputs().iter().any(|io| io.name == "far_end" && io.shape.iter().product::<usize>() != 1) {
                return Err(Error::Model("inputs or outputs of other sizes"));
            }
            Ok(Some(s))
        };
        let (turn, vad) = (on_frame("turn", &["turn", "hesitation"])?, on_frame("vad", &["speech"])?);
        let mut cue = Cue { net, chunker: Chunker::new(CUE.chunk), steps: 0, band: Band::new(), turn, vad, far_end: 0.0 };
        cue.warm();
        Ok(cue)
    }

    // behind Focus a quiet mic is silence: a hiss here makes music a voice three times as often as zeros do
    fn warm(&mut self) {
        self.net.input_mut("audio").expect("checked").fill(0.0);
        for _ in 0..WARM {
            self.net.run();
            if let Some(v) = &mut self.vad {
                v.input_mut("frame").expect("checked").copy_from_slice(self.net.output("frame").expect("checked"));
                v.run();
            }
        }
    }

    // None for the first `lag_steps` steps
    pub fn step(&mut self, chunk: &[f32]) -> Option<f32> {
        let input = self.net.input_mut("audio").expect("checked");
        input.copy_from_slice(chunk);
        self.band.apply(input);
        self.net.run();
        for t in [&mut self.turn, &mut self.vad].into_iter().flatten() {
            t.input_mut("frame").expect("checked").copy_from_slice(self.net.output("frame").expect("checked"));
            if let Some(x) = t.input_mut("far_end") {
                x[0] = self.far_end;
            }
            t.run();
        }
        let s = self.steps;
        self.steps += 1;
        (s >= CUE.lag_steps).then(|| self.vad.as_ref().unwrap_or(&self.net).output("speech").expect("checked")[0])
    }

    // P(end of turn) and P(it ends on a hesitation) of the last step's frame; None without the head
    pub fn turn(&self) -> Option<(f32, f32)> {
        let t = self.turn.as_ref()?;
        Some((t.output("turn").expect("checked")[0], t.output("hesitation").expect("checked")[0]))
    }

    // whether the far end (the agent's voice) speaks as the next steps' audio ends
    pub fn far_end(&mut self, on: bool) {
        self.far_end = if on { 1.0 } else { 0.0 };
    }

    // the end of turn head from zero, as at the start of a stream; `speech` untouched
    pub fn reset_turn(&mut self) {
        if let Some(t) = &mut self.turn {
            t.clear_state();
        }
    }

    // each probability with its frame
    pub fn push(&mut self, pcm: &[f32], mut on_frame: impl FnMut(f32, i64)) {
        let mut at = 0;
        let mut chunk = [0.0; CUE.chunk];
        while let Some(c) = self.chunker.next(pcm, &mut at) {
            chunk.copy_from_slice(c);
            if let Some(p) = self.step(&chunk) {
                on_frame(p, self.steps as i64 - 1 - CUE.lag_steps as i64);
            }
        }
    }

    pub fn reset(&mut self) {
        self.net.clear_state();
        self.reset_turn();
        if let Some(v) = &mut self.vad {
            v.clear_state();
        }
        self.chunker.reset();
        self.steps = 0;
        self.band.reset();
        self.warm();
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeechParams {
    pub confidence: f64,
    pub exit_confidence: f64,
    pub start_secs: f64,
    pub stop_secs: f64,
}

// tuned behind Focus on the VAD bench's streams
pub const SPEECH_DEFAULTS: SpeechParams = SpeechParams { confidence: 0.7, exit_confidence: 0.4, start_secs: 0.2, stop_secs: 0.6 };

impl Default for SpeechParams {
    fn default() -> Self {
        SPEECH_DEFAULTS
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpeechEvent {
    Start { start: f64 },
    End { start: f64, end: f64 },
}

// a VAD state machine on frames of `frame_secs`: open on one frame over `confidence`, confirmed after `start_secs` of such frames, closed after `stop_secs` under `exit_confidence`
pub struct SpeechTracker {
    pub params: SpeechParams,
    pub frame_secs: f64,
    pub active: bool,
    pub confirmed: bool,
    onset: f64,
    last_speech: f64,
    // the end of the last phrase
    ended: f64,
    speech_frames: usize,
    quiet_frames: usize,
    start_frames: usize,
    stop_frames: usize,
}

impl SpeechTracker {
    pub fn new(params: SpeechParams, frame_secs: f64) -> SpeechTracker {
        let start_frames = js::max(1.0, (params.start_secs / frame_secs - 1e-9).ceil()) as usize;
        let stop_frames = js::max(1.0, js::round(params.stop_secs / frame_secs)) as usize;
        SpeechTracker { params, frame_secs, active: false, confirmed: false, onset: 0.0, last_speech: 0.0, ended: 0.0, speech_frames: 0, quiet_frames: 0, start_frames, stop_frames }
    }

    // frame k's start and length on the frame clock, in seconds
    pub fn frame_time(&self, k: i64) -> (f64, f64) {
        (k as f64 * self.frame_secs, self.frame_secs)
    }

    pub fn cue(params: SpeechParams) -> SpeechTracker {
        SpeechTracker::new(params, CUE.chunk as f64 / RATE)
    }

    // frame k's probability; times in seconds from the frame clock
    pub fn push(&mut self, p: f64, k: i64) -> Option<SpeechEvent> {
        let t0 = k as f64 * self.frame_secs;
        if p >= self.params.confidence {
            self.quiet_frames = 0;
            self.last_speech = t0 + self.frame_secs;
            if !self.active {
                self.active = true;
                self.confirmed = false;
                self.onset = t0;
                self.speech_frames = 0;
            }
            self.speech_frames += 1;
            if self.speech_frames >= self.start_frames && !self.confirmed {
                self.confirmed = true;
                return Some(SpeechEvent::Start { start: self.onset });
            }
            return None;
        }
        if self.active && p < self.params.exit_confidence {
            self.quiet_frames += 1;
            if self.quiet_frames >= self.stop_frames {
                let was = self.confirmed;
                self.active = false;
                self.confirmed = false;
                self.quiet_frames = 0;
                if was {
                    self.ended = self.last_speech;
                    return Some(SpeechEvent::End { start: self.onset, end: self.last_speech });
                }
            }
        }
        None
    }

    // where the phrase under way starts
    pub fn onset(&self) -> Option<f64> {
        self.confirmed.then_some(self.onset)
    }

    // a phrase known by other means than its probabilities, from frame `from` to frame k; None when one is under way
    pub fn open(&mut self, from: i64, k: i64) -> Option<SpeechEvent> {
        self.quiet_frames = 0;
        self.last_speech = (k + 1) as f64 * self.frame_secs;
        if self.active && self.confirmed {
            return None;
        }
        (self.active, self.confirmed) = (true, true);
        self.onset = js::max(self.ended, from as f64 * self.frame_secs);
        Some(SpeechEvent::Start { start: self.onset })
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.confirmed = false;
        self.speech_frames = 0;
        self.quiet_frames = 0;
    }
}
