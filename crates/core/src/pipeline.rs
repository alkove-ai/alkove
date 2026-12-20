use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Mutex};

use alkove_engine::Model;

use crate::chain::{Chain, ChainEvent, ChainOptions};
use crate::cue::SpeechEvent;
use crate::learner::{rms, Learner, LEVEL, RESEND};
use crate::math::log10;
use crate::mine::{Mine, Told};
use crate::resample::Resampler;
use crate::spot::align::Transcript;
use crate::spot::commands::{self, Commands};
use crate::spot::{langs_of, Context, EnrollOptions, Enroller, Listener, Spot, SpotModels, Word, ENROLL};
use crate::timbre::{dot, verify, Level, Timbre, Voiceprint, WINDOW};
use crate::turn::{InterruptParams, TurnParams, Turns};
use crate::value::{obj, Value};
use crate::whisper::Whispers;
use crate::{js, Error, FOCUS, NEAR_GAP_DB, RATE};

const HOP: usize = FOCUS.chunk;
const TRACE_EVERY: usize = 6;
// learning windows: 1.5 s of Focus's output while the user talks, one every 0.5 s; cleared after 1 s without speech
const WINDOW_HOP: usize = 8000;
const WINDOW_RESET: usize = 16000;
const PREROLL: f64 = 0.3;
// the last seconds of the mic, to cut the takes and the wakes out of
const TAPE: usize = 8 * 16000;
// on the raw mic, a wake carries its audio; with onlyMyVoice it waits 0.5 s more for Timbre in the background
const VERIFY_AFTER: usize = 8000;
// the wake word's print is made again from the word and this much after its start: the request is the same voice
const REFINE_AFTER: f64 = 4.0;
const HISTORY: usize = 4 * 16000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    F32,
    S16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Output {
    pub format: Format,
    pub rate: f64,
    pub chunk_ms: f64,
    pub audio: bool,
    pub utterance: bool,
}

pub struct PipelineOptions {
    // None: the wake and enroll pipelines, Spot on the raw mic
    pub chain: Option<ChainOptions>,
    pub verify: bool,
    // with a chain and a print: a phrase is the app's only once Timbre has heard the print's voice in it
    pub only_my_voice: bool,
    // with onlyMyVoice and the chain's whispers: a whisper passes though nothing tells whose it is
    pub any_whisper: bool,
    pub learn: bool,
    pub keep_recent: f64,
    pub trace: bool,
    pub stats: bool,
    pub output: Option<Output>,
    pub words: Vec<Word>,
    pub context: Context,
    // with a chain: the words are wake words, heard on the raw mic, and each decides far for what follows (Chain::wake)
    pub wake: bool,
    pub enroll: Option<(Word, usize)>,
    // the transcript the voice is aligned on
    pub transcript: Option<Transcript>,
    // without a chain: each whisper on the raw mic, Cue alone
    pub whispers: bool,
    pub turn: Option<TurnParams>,
    pub interrupt: Option<InterruptParams>,
}

impl PipelineOptions {
    // { chain: options | null, verify, onlyMyVoice, anyWhisper, learn, keepRecent, trace, stats, output: { format, rate, chunkMs, audio, utterance } | null, words, context, wake, enroll: { word, takes } | null, whispers, turn: true | { threshold, minPause, maxPause }, interrupt: true | { minDuration } (an agent's input; off by default) }
    pub fn from_value(v: &Value) -> Result<PipelineOptions, Error> {
        let flag = |k: &str| v.get(k).and_then(Value::bool).unwrap_or(false);
        let output = match v.get("output") {
            Some(o @ Value::Obj(_)) => Some(Output {
                format: if o.get("format").and_then(Value::str) == Some("s16") { Format::S16 } else { Format::F32 },
                rate: o.get("rate").and_then(Value::num).unwrap_or(RATE),
                chunk_ms: o.get("chunkMs").and_then(Value::num).unwrap_or(20.0),
                audio: o.get("audio").and_then(Value::bool).unwrap_or(false),
                utterance: o.get("utterance").and_then(Value::bool).unwrap_or(false),
            }),
            _ => None,
        };
        let words = v.get("words").and_then(Value::arr).unwrap_or(&[]).iter().map(Word::of).collect::<Result<Vec<_>, _>>()?;
        let enroll = match v.get("enroll") {
            Some(e @ Value::Obj(_)) => Some((Word::of(e.get("word").unwrap_or(&Value::Null))?, e.get("takes").and_then(Value::num).unwrap_or(ENROLL.takes as f64) as usize)),
            _ => None,
        };
        Ok(PipelineOptions {
            chain: match v.get("chain") {
                Some(c @ Value::Obj(_)) => Some(ChainOptions::from_value(c)),
                _ => None,
            },
            verify: flag("verify"),
            only_my_voice: flag("onlyMyVoice"),
            any_whisper: flag("anyWhisper"),
            learn: flag("learn"),
            keep_recent: v.get("keepRecent").and_then(Value::num).unwrap_or(0.0),
            trace: flag("trace"),
            stats: flag("stats"),
            output,
            words,
            context: crate::spot::context_of(v.get("context").and_then(Value::str).unwrap_or("anywhere")),
            wake: flag("wake"),
            enroll,
            transcript: v.get("transcript").filter(|t| matches!(t, Value::Obj(_))).map(Transcript::from_value).transpose()?,
            whispers: flag("whispers"),
            turn: TurnParams::from_value(v.get("turn"))?,
            interrupt: InterruptParams::from_value(v.get("interrupt"))?,
        })
    }
}

impl Out {
    // [kind, …]: ['event', value] | ['window', pcm, farQuietMs, t] | ['verify', key, pcm] | ['audio', bytes] | ['utterance', bytes, start, end, level?] | ['record', wav]
    pub fn to_value(self) -> Value {
        match self {
            Out::Event(v) => Value::Arr(vec!["event".into(), v]),
            Out::Window { pcm, far_quiet_ms, t } => Value::Arr(vec!["window".into(), Value::Floats(pcm), far_quiet_ms.into(), t.into()]),
            Out::Verify { key, pcm } => Value::Arr(vec!["verify".into(), (key as f64).into(), Value::Floats(pcm)]),
            Out::Audio(b) => Value::Arr(vec!["audio".into(), Value::Bytes(b)]),
            Out::Utterance { pcm, start, end, level } => {
                let mut a = vec!["utterance".into(), Value::Bytes(pcm), start.into(), end.into()];
                a.extend(level);
                Value::Arr(a)
            }
            Out::Record(w) => Value::Arr(vec!["record".into(), Value::Bytes(w)]),
        }
    }
}

// what a hop gave, in the order it came; event times on the chain's clock (the platform adds its own clock's shift)
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Event(Value),
    // a window of the user's speech for the background learner, at sample `t`: Focus's output then the mic's, the same length each
    Window { pcm: Vec<f32>, far_quiet_ms: f64, t: f64 },
    // a wake's audio and the 0.5 s after it, or the last seconds of a phrase, for Timbre in the background
    Verify { key: u32, pcm: Vec<f32> },
    Audio(Vec<u8>),
    Utterance { pcm: Vec<u8>, start: f64, end: f64, level: Option<Value> },
    Record(Vec<u8>),
}

// float samples to bytes: float32, or int16 as the web writes WAV (clipped, ×32768 below zero, ×32767 above, truncated)
pub fn encode(pcm: &[f32], format: Format) -> Vec<u8> {
    match format {
        Format::F32 => pcm.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Format::S16 => pcm.iter().flat_map(|&x| int16(x).to_le_bytes()).collect(),
    }
}

fn int16(x: f32) -> i16 {
    let x = js::max(-1.0, js::min(1.0, x as f64));
    (if x < 0.0 { x * 32768.0 } else { x * 32767.0 }) as i16
}

// 16-bit PCM WAV, one channel per slice
pub fn wav(channels: &[&[f32]], rate: u32) -> Vec<u8> {
    let n = channels.first().map_or(0, |c| c.len());
    let ch = channels.len();
    let data = n * ch * 2;
    let mut out = Vec::with_capacity(44 + data);
    let u32le = |out: &mut Vec<u8>, x: u32| out.extend_from_slice(&x.to_le_bytes());
    let u16le = |out: &mut Vec<u8>, x: u16| out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(b"RIFF");
    u32le(&mut out, 36 + data as u32);
    out.extend_from_slice(b"WAVEfmt ");
    u32le(&mut out, 16);
    u16le(&mut out, 1);
    u16le(&mut out, ch as u16);
    u32le(&mut out, rate);
    u32le(&mut out, rate * ch as u32 * 2);
    u16le(&mut out, ch as u16 * 2);
    u16le(&mut out, 16);
    out.extend_from_slice(b"data");
    u32le(&mut out, data as u32);
    for i in 0..n {
        for c in channels {
            out.extend_from_slice(&int16(c[i]).to_le_bytes());
        }
    }
    out
}

// 16 kHz in, chunks of `chunk_ms` at the output's rate and format out
struct Packer {
    resampler: Resampler,
    buf: Vec<f32>,
    fill: usize,
    format: Format,
    scratch: Vec<f32>,
}

impl Packer {
    fn new(o: &Output) -> Result<Packer, Error> {
        let n = js::round(o.rate * o.chunk_ms / 1000.0) as usize;
        Ok(Packer { resampler: Resampler::new(RATE, o.rate, false)?, buf: vec![0.0; n.max(1)], fill: 0, format: o.format, scratch: Vec::new() })
    }

    fn push(&mut self, pcm: &[f32], outs: &mut Vec<Out>) {
        self.scratch.clear();
        self.resampler.push(pcm, &mut self.scratch);
        for &x in &self.scratch {
            self.buf[self.fill] = x;
            self.fill += 1;
            if self.fill == self.buf.len() {
                outs.push(Out::Audio(encode(&self.buf, self.format)));
                self.fill = 0;
            }
        }
    }
}

struct LearnTap {
    buf: Vec<f32>,
    mic: Vec<f32>,
    // the mic's hop of this step, set before Focus runs
    hop_mic: Vec<f32>,
    fill: usize,
    fresh: usize,
    silent: usize,
}

impl LearnTap {
    fn new() -> LearnTap {
        LearnTap { buf: vec![0.0; WINDOW], mic: vec![0.0; WINDOW], hop_mic: vec![0.0; HOP], fill: 0, fresh: 0, silent: 0 }
    }

    // a hop of Focus's output and of the mic: a window of the user's speech once one is due, Focus's then the mic's
    fn hop(&mut self, hop: &[f32], mic: &[f32], speaking: bool) -> Option<Vec<f32>> {
        if !speaking {
            self.silent += HOP;
            if self.silent >= WINDOW_RESET {
                self.fill = 0;
                self.fresh = 0;
            }
            return None;
        }
        self.silent = 0;
        if self.fill + HOP > self.buf.len() {
            self.buf.copy_within(HOP.., 0);
            self.mic.copy_within(HOP.., 0);
            self.fill -= HOP;
        }
        self.buf[self.fill..self.fill + HOP].copy_from_slice(hop);
        self.mic[self.fill..self.fill + HOP].copy_from_slice(mic);
        self.fill += HOP;
        self.fresh += HOP;
        if self.fresh < WINDOW_HOP || (self.fill as f64) < 0.9 * self.buf.len() as f64 {
            return None;
        }
        self.fresh = 0;
        Some([&self.buf[..self.fill], &self.mic[..self.fill]].concat())
    }
}

// the print learned from a recording as it goes (Processor): its windows, Timbre run at once
pub(crate) struct AutoPrint {
    tap: LearnTap,
    coach: Coach,
    timbre: Timbre,
}

impl AutoPrint {
    pub(crate) fn new(timbre: &Arc<Model>) -> Result<AutoPrint, Error> {
        let mut coach = Coach::new(None);
        coach.learner(None);
        Ok(AutoPrint { tap: LearnTap::new(), coach, timbre: Timbre::new(timbre)? })
    }

    // after the hop whose Focus output is `chain.listened()` and whose mic was `mic`, `t` its sample
    pub(crate) fn hop(&mut self, chain: &mut Chain, mic: &[f32], far_quiet_ms: f64, t: f64) -> Result<(), Error> {
        let Some(pcm) = self.tap.hop(chain.listened(), mic, chain.voicing()) else { return Ok(()) };
        for c in self.coach.window(&mut self.timbre, &pcm, far_quiet_ms, t)? {
            if let Coached::Print(p) = c {
                chain.set_print(Some(&p))?;
            }
        }
        Ok(())
    }

    // the print so far, ready or from its first windows, and how many windows it holds
    pub(crate) fn print(&self) -> (Option<Vec<f32>>, usize) {
        let Some(l) = &self.coach.learner else { return (None, 0) };
        (l.voiceprint().map(|p| p.embedding().to_vec()).or_else(|| l.early()), l.windows())
    }
}

// a window's print and events come back this many hops after it, the same in every run; the hop waits for Timbre only past that
const BACK_HOPS: u64 = 62;

// the print learned from the stream with Timbre on a thread of its own, for a host stepping on an audio thread (Live)
pub(crate) struct PrintThread {
    tap: LearnTap,
    windows: mpsc::Sender<(Vec<f32>, f64, f64)>,
    // only to make Live Sync for its hosts: reached through get_mut, never locked
    back: Mutex<mpsc::Receiver<Vec<Coached>>>,
    due: VecDeque<u64>,
    hops: u64,
    events: Vec<Value>,
}

impl PrintThread {
    pub(crate) fn new(timbre: &Arc<Model>) -> Result<PrintThread, Error> {
        let mut timbre = Timbre::new(timbre)?;
        let (windows, todo) = mpsc::channel::<(Vec<f32>, f64, f64)>();
        let (done, back) = mpsc::channel();
        std::thread::Builder::new()
            .name("alkove-timbre".into())
            .spawn(move || {
                let mut coach = Coach::new(None);
                coach.learner(None);
                for (pcm, far_quiet_ms, t) in todo {
                    let Ok(got) = coach.window(&mut timbre, &pcm, far_quiet_ms, t) else { return };
                    if done.send(got).is_err() {
                        return;
                    }
                }
            })
            .expect("a Timbre thread");
        Ok(PrintThread { tap: LearnTap::new(), windows, back: Mutex::new(back), due: VecDeque::new(), hops: 0, events: Vec::new() })
    }

    // after the hop whose Focus output is `chain.listened()` and whose mic was `mic`, `t` its sample; false once Timbre's thread has stopped
    pub(crate) fn hop(&mut self, chain: &mut Chain, mic: &[f32], far_quiet_ms: f64, t: f64) -> bool {
        self.hops += 1;
        if let Some(pcm) = self.tap.hop(chain.listened(), mic, chain.voicing()) {
            if self.windows.send((pcm, far_quiet_ms, t)).is_err() {
                return false;
            }
            self.due.push_back(self.hops + BACK_HOPS);
        }
        let Ok(back) = self.back.get_mut() else { return false };
        while self.due.front().is_some_and(|&d| d <= self.hops) {
            self.due.pop_front();
            let Ok(got) = back.recv() else { return false };
            for c in got {
                match c {
                    Coached::Print(p) => {
                        if chain.set_print(Some(&p)).is_err() {
                            return false;
                        }
                    }
                    Coached::Event(e) => self.events.push(e),
                }
            }
        }
        true
    }

    // `learn`, `voiceprint` and the `print.*` diags since the last call
    pub(crate) fn take(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.events)
    }
}

// Focus's last 6 s, for Timbre's checks of a phrase
struct Span {
    buf: Vec<f32>,
    pos: usize,
    total: u64,
}

struct Held {
    wake: Vec<(String, Value)>,
    ready: u64,
    key: u32,
    cut: bool,
}

struct History {
    buf: Vec<f32>,
    pos: usize,
    total: u64,
}

struct Utterance {
    parts: Vec<Vec<f32>>,
    start: f64,
    // far voices in a held phrase, silenced in it
    far: Vec<(f64, f64)>,
}

// samples faded in and out around a silenced far voice
const FAR_FADE: usize = 160;

fn silence(pcm: &mut [f32], from: usize, to: usize) {
    let to = to.min(pcm.len());
    for i in from.saturating_sub(FAR_FADE)..to.min(pcm.len()) {
        let into = (from.saturating_sub(i)) as f64 / FAR_FADE as f64;
        pcm[i] = (pcm[i] as f64 * js::min(1.0, into)) as f32;
    }
    for i in to..(to + FAR_FADE).min(pcm.len()) {
        pcm[i] = (pcm[i] as f64 * ((i - to + 1) as f64 / FAR_FADE as f64)) as f32;
    }
}

// a level from the chain, for the event that follows it; null before the session knows its voice, or for a held phrase without voice
fn level_of(e: &ChainEvent) -> Option<Value> {
    let ChainEvent::Level { voice_db, noise_db, ref_db } = *e else { return None };
    let db = |x: f64| if x.is_nan() { Value::Null } else { x.into() };
    Some(obj([("voiceDb", db(voice_db)), ("noiseDb", db(noise_db)), ("refDb", db(ref_db))]))
}

// the enroller's clock starts with it: `tape` and `stream` are where the tape and Spot's input were then, in seconds
struct Enrolling {
    spot: Spot,
    enroller: Enroller,
    audio: Vec<Vec<f32>>,
    sent: bool,
    tape: f64,
    stream: f64,
}

struct Stats {
    speech: usize,
    hops: usize,
    raw_quiet: f64,
    out_quiet: f64,
}

struct Recent {
    raw: Vec<f32>,
    out: Vec<f32>,
    pos: usize,
    full: bool,
}

struct Recording {
    left: Vec<f32>,
    right: Vec<f32>,
    at: usize,
}

// a real-time input's own rules around the chain and Spot, counted in samples: learning windows, verified wakes, utterances with their pre-roll, enrollment, what it keeps
pub struct Pipeline {
    chain: Option<Chain>,
    spot: Option<(Listener, Vec<String>, f64)>,
    spot_model: Option<SpotModels>,
    // the app's commands, one compiled list per language
    commands: Vec<Commands>,
    transcript: Option<Transcript>,
    // the transcript's word last told as being said
    reading: Option<usize>,
    whispers: Option<Whispers>,
    enroll: Option<Enrolling>,
    tape: Option<Vec<f32>>,
    written: u64,
    // samples given to Spot so far: a listener or an enroller started later counts from there
    fed: u64,
    learn: Option<LearnTap>,
    mine: Option<(Mine, Span)>,
    mine_key: Option<u32>,
    restart: bool,
    told: Vec<Told>,
    held: Vec<Held>,
    keys: u32,
    history: Option<History>,
    utterance: Option<Utterance>,
    packer: Option<Packer>,
    output: Option<Output>,
    stats: Option<Stats>,
    recent: Option<Recent>,
    record: Option<Recording>,
    verify: bool,
    wake: bool,
    // the last wake word's start, and when its print is made again from the word and the request after it
    refine: Option<(f64, f64)>,
    trace: bool,
    cue_rows: usize,
    far_quiet_ms: f64,
    hops: u64,
    out: Vec<f32>,
    events: Vec<ChainEvent>,
    outs: Vec<Out>,
    level: Option<Value>,
    // with a chain: the user's turns and the interruptions of the far end
    turns: Option<Turns>,
    turn_events: Vec<Value>,
}

// a length of audio to keep: Infinity or NaN would size a buffer past memory
fn seconds(what: &str, s: f64) -> Result<f64, Error> {
    if (0.0..=600.0).contains(&s) {
        Ok(s)
    } else {
        Err(Error::Range(format!("{what}: expected 0 to 600 seconds")))
    }
}

fn event(fields: Vec<(&str, Value)>) -> Out {
    Out::Event(Value::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
}

fn energy(x: &[f32]) -> f64 {
    let mut s = 0.0;
    for &v in x {
        s += v as f64 * v as f64;
    }
    s
}

impl Pipeline {
    // Timbre for the far pass and the sample Focus takes from the stream, before the first hop; nothing without a chain
    pub fn attach_timbre(&mut self, timbre: &Arc<Model>) -> Result<(), Error> {
        self.chain.as_mut().map_or(Ok(()), |c| c.attach_timbre(timbre))
    }

    pub fn new(focus: Option<&Arc<Model>>, cue: Option<&Arc<Model>>, spot: Option<&SpotModels>, opts: PipelineOptions) -> Result<Pipeline, Error> {
        let turns = opts.chain.as_ref().filter(|_| opts.turn.is_some() || opts.interrupt.is_some()).map(|c| Turns::new(opts.turn, opts.interrupt, &c.speech));
        let chain = match (opts.chain, focus, cue) {
            // whose whisper it is cannot be told: with onlyMyVoice it stays out, unless the app takes any
            (Some(o), Some(f), Some(c)) => Some(Chain::new(f, Some(c), ChainOptions { whisper: o.whisper && (opts.any_whisper || !opts.only_my_voice), ..o })?),
            (Some(_), _, _) => return Err(Error::Missing("focus and cue")),
            _ => None,
        };
        let o = opts.output;
        if let Some(o) = &o {
            crate::rate(o.rate)?;
            if !(0.0..=1000.0).contains(&o.chunk_ms) {
                return Err(Error::Range("output.chunkMs: expected 0 to 1000 ms".into()));
            }
        }
        let keep = js::round(seconds("keepRecent", opts.keep_recent)? * RATE) as usize;
        let wake = opts.wake && chain.is_some();
        let mut p = Pipeline {
            learn: (opts.learn && chain.is_some()).then(LearnTap::new),
            mine: (opts.only_my_voice && chain.is_some()).then(|| (Mine::default(), Span { buf: vec![0.0; (crate::mine::LONG * RATE) as usize], pos: 0, total: 0 })),
            mine_key: None,
            restart: false,
            told: Vec::new(),
            tape: (chain.is_none() || wake).then(|| vec![0.0; TAPE]),
            chain,
            spot: None,
            spot_model: spot.cloned(),
            commands: Vec::new(),
            transcript: None,
            reading: None,
            whispers: match cue {
                _ if !opts.whispers => None,
                Some(c) => Some(Whispers::new(c)?),
                None => return Err(Error::Missing("cue")),
            },
            enroll: None,
            written: 0,
            fed: 0,
            held: Vec::new(),
            keys: 0,
            history: o.filter(|o| o.utterance).map(|_| History { buf: vec![0.0; HISTORY], pos: 0, total: 0 }),
            utterance: None,
            packer: o.filter(|o| o.audio).map(|o| Packer::new(&o)).transpose()?,
            output: o,
            stats: opts.stats.then_some(Stats { speech: 0, hops: 0, raw_quiet: 0.0, out_quiet: 0.0 }),
            recent: (keep > 0).then(|| Recent { raw: vec![0.0; keep], out: vec![0.0; keep], pos: 0, full: false }),
            record: None,
            verify: opts.verify,
            wake,
            refine: None,
            trace: opts.trace,
            cue_rows: 0,
            far_quiet_ms: f64::INFINITY,
            hops: 0,
            out: vec![0.0; HOP],
            events: Vec::with_capacity(16),
            outs: Vec::new(),
            level: None,
            turns,
            turn_events: Vec::new(),
        };
        if let Some((w, takes)) = opts.enroll {
            p.start_enroll(Some((w, takes)))?;
        }
        if !opts.words.is_empty() {
            p.set_words(opts.words, opts.context)?;
        }
        if opts.transcript.is_some() {
            p.set_transcript(opts.transcript)?;
        }
        p.hear_langs()?;
        Ok(p)
    }

    pub fn chain(&self) -> Option<&Chain> {
        self.chain.as_ref()
    }

    pub fn chain_mut(&mut self) -> Option<&mut Chain> {
        self.chain.as_mut()
    }

    // what the hops gave since the last call
    pub fn drain(&mut self) -> std::vec::Drain<'_, Out> {
        self.outs.drain(..)
    }

    pub fn hops(&self) -> u64 {
        self.hops
    }

    // how many outputs wait to be drained
    pub fn pending(&self) -> usize {
        self.outs.len()
    }

    // the chain's clock in seconds, else the hops'
    pub fn time(&self) -> f64 {
        self.chain.as_ref().map_or((self.hops * HOP as u64) as f64 / RATE, Chain::time)
    }

    // Spot's bottom and the tops loaded so far, once the input listens for words or enrolls one
    pub fn set_spot(&mut self, models: &SpotModels) -> Result<(), Error> {
        self.spot_model = Some(models.clone());
        self.hear_langs()
    }

    // the language of each utterance, with no word nor command too: a listener without the head starts again with it
    fn hear_langs(&mut self) -> Result<(), Error> {
        if !self.spot_model.as_ref().is_some_and(SpotModels::hears_langs) || self.spot.as_ref().is_some_and(|(l, _, _)| l.hears_langs()) {
            return Ok(());
        }
        let (words, names, context) = match &self.spot {
            Some((l, n, _)) => (l.words(), n.clone(), l.context()),
            None => (Vec::new(), Vec::new(), Context::Anywhere),
        };
        self.start_listener(words, names, context)
    }

    // words in a language the running Spot has no top for start it again, with that top
    pub fn set_words(&mut self, words: Vec<Word>, context: Context) -> Result<(), Error> {
        let names = words.iter().map(|w| w.text.clone()).collect();
        if let Some((l, n, _)) = &mut self.spot {
            if l.covers(&words) {
                l.spotter.set(words, context);
                *n = names;
                return Ok(());
            }
        }
        self.start_listener(words, names, context)
    }

    fn start_listener(&mut self, words: Vec<Word>, names: Vec<String>, context: Context) -> Result<(), Error> {
        let m = self.spot_model.clone().ok_or(Error::Missing("spot"))?;
        let shift = if self.wake { -((self.hops * HOP as u64) as f64) / RATE } else { self.chain.as_ref().map_or(0.0, |c| c.focus_lag() as f64 / RATE) - self.fed as f64 / RATE };
        let langs: Vec<String> = self.commands.iter().map(|c| c.lang.clone()).chain(self.transcript.iter().map(|t| t.lang.clone())).collect();
        let mut l = Listener::with_langs(&m, words, context, &langs)?;
        l.set_keep(!self.commands.is_empty());
        l.set_transcript(self.transcript.clone())?;
        self.spot = Some((l, names, shift));
        Ok(())
    }

    // the app's commands, compiled per language: Spot runs their languages' tops and decodes each utterance once it ends
    pub fn set_commands(&mut self, commands: Vec<Commands>) -> Result<(), Error> {
        let langs: Vec<String> = commands.iter().map(|c| c.lang.clone()).collect();
        self.commands = commands;
        if let Some((l, _, _)) = &mut self.spot {
            if l.runs(&langs) {
                l.set_keep(!self.commands.is_empty());
                return Ok(());
            }
        }
        if self.commands.is_empty() {
            return Ok(());
        }
        let (words, names, context) = match &self.spot {
            Some((l, n, _)) => (l.words(), n.clone(), l.context()),
            None => (Vec::new(), Vec::new(), Context::Anywhere),
        };
        self.start_listener(words, names, context)
    }

    // the transcript the voice is aligned on from now, read from its beginning; none stops it
    pub fn set_transcript(&mut self, text: Option<Transcript>) -> Result<(), Error> {
        let langs: Vec<String> = text.iter().map(|t| t.lang.clone()).collect();
        self.transcript = text;
        self.reading = None;
        if let Some((l, _, _)) = &mut self.spot {
            if l.runs(&langs) {
                return l.set_transcript(self.transcript.clone());
            }
        }
        if self.transcript.is_none() {
            return Ok(());
        }
        let (words, names, context) = match &self.spot {
            Some((l, n, _)) => (l.words(), n.clone(), l.context()),
            None => (Vec::new(), Vec::new(), Context::Anywhere),
        };
        self.start_listener(words, names, context)
    }

    pub fn start_enroll(&mut self, spec: Option<(Word, usize)>) -> Result<(), Error> {
        self.enroll = None;
        let Some((w, takes)) = spec else { return Ok(()) };
        let models = self.spot_model.as_ref().ok_or(Error::Missing("spot"))?.only(&langs_of(std::slice::from_ref(&w)))?.without_lang();
        let chain = if self.chain.is_some() { "focus" } else { "raw" };
        let enroller = Enroller::new(&w.text, &w.lang, w.phonemes, chain, EnrollOptions { takes, ..ENROLL });
        if self.tape.is_none() {
            self.tape = Some(vec![0.0; TAPE]);
            self.written = 0;
        }
        let (tape, stream) = (self.written as f64 / RATE, self.fed as f64 / RATE);
        self.enroll = Some(Enrolling { spot: Spot::new(&models)?, enroller, audio: Vec::new(), sent: false, tape, stream });
        Ok(())
    }

    // { strength?, enabled?, print?, words?, context?, commands?, transcript?, enroll?, listen?, hold?, learn? }, applied in that order; learn: true starts the learning windows
    pub fn set(&mut self, v: &Value) -> Result<(), Error> {
        if let Some(s) = v.get("strength").and_then(Value::num) {
            if let Some(c) = self.chain_mut() {
                c.set_strength(s);
            }
        }
        if let Some(on) = v.get("enabled").and_then(Value::bool) {
            if let Some(c) = self.chain_mut() {
                c.set_enabled(on);
            }
        }
        if let Some(pr) = v.get("print") {
            let print: Option<Vec<f32>> = match pr {
                Value::Arr(a) => Some(a.iter().map(|x| x.num().unwrap_or(f64::NAN) as f32).collect()),
                Value::Floats(x) => Some(x.clone()),
                _ => None,
            }
            .filter(|p| !p.is_empty());
            if let Some(c) = self.chain_mut() {
                c.set_print(print.as_deref())?;
            }
        }
        // after the print: a print of another person drops the sample
        if let Some(sv) = v.get("sample") {
            let pcm: Vec<f32> = match sv {
                Value::Arr(a) => a.iter().map(|x| x.num().unwrap_or(0.0) as f32).collect(),
                Value::Floats(x) => x.clone(),
                _ => Vec::new(),
            };
            if let Some(c) = self.chain_mut() {
                c.set_sample((!pcm.is_empty()).then_some(&pcm[..]));
            }
        }
        if v.get("words").is_some() {
            let words = v.get("words").and_then(Value::arr).unwrap_or(&[]).iter().map(Word::of).collect::<Result<Vec<_>, _>>()?;
            self.set_words(words, crate::spot::context_of(v.get("context").and_then(Value::str).unwrap_or("anywhere")))?;
        }
        if let Some(c) = v.get("commands") {
            let list = c.arr().unwrap_or(&[]).iter().map(Commands::from_value).collect::<Result<Vec<_>, _>>()?;
            self.set_commands(list)?;
        }
        if let Some(t) = v.get("transcript") {
            self.set_transcript(matches!(t, Value::Obj(_)).then(|| Transcript::from_value(t)).transpose()?)?;
        }
        if let Some(e) = v.get("enroll") {
            let spec = match e {
                Value::Obj(_) => Some((Word::of(e.get("word").unwrap_or(&Value::Null))?, e.get("takes").and_then(Value::num).unwrap_or(ENROLL.takes as f64) as usize)),
                _ => None,
            };
            self.start_enroll(spec)?;
        }
        if let (Some(on), Some(c)) = (v.get("listen").and_then(Value::bool), self.chain.as_mut()) {
            c.set_listen(on);
        }
        if let (Some(on), Some(c)) = (v.get("hold").and_then(Value::bool), self.chain.as_mut()) {
            if on {
                c.hold();
            } else {
                c.release();
            }
        }
        if v.get("learn").and_then(Value::bool) == Some(true) && self.chain.is_some() && self.learn.is_none() {
            self.learn = Some(LearnTap::new());
        }
        Ok(())
    }

    // `seconds` of raw and processed mic from the next hop; the WAV comes as `Out::Record`
    pub fn record(&mut self, seconds: f64) -> Result<(), Error> {
        let n = js::round(self::seconds("record", seconds)? * RATE) as usize;
        self.record = Some(Recording { left: vec![0.0; n], right: vec![0.0; n], at: 0 });
        Ok(())
    }

    pub fn recent(&self) -> Option<Vec<u8>> {
        let k = self.recent.as_ref()?;
        let order = |x: &[f32]| if k.full { [&x[k.pos..], &x[..k.pos]].concat() } else { x[..k.pos].to_vec() };
        Some(wav(&[&order(&k.raw), &order(&k.out)], RATE as u32))
    }

    pub fn stats(&self) -> Value {
        let Some(s) = &self.stats else { return Value::Null };
        let removed = if s.out_quiet > 0.0 { js::to_fixed(10.0 * log10(s.raw_quiet / s.out_quiet), 1).into() } else { Value::Null };
        obj([("speechSeconds", (s.speech as f64 * HOP as f64 / RATE).into()), ("seconds", (s.hops as f64 * HOP as f64 / RATE).into()), ("noiseRemovedDb", removed)])
    }

    // a hop of the raw mic while the worklet is in raw mode: the app's audio only
    pub fn raw(&mut self, hop: &[f32]) {
        if let Some(p) = &mut self.packer {
            p.push(hop, &mut self.outs);
        }
        self.keep_history(hop);
    }

    // one hop of 256 samples; `far_quiet_ms` how long the far end has been quiet; the output is valid until the next call
    pub fn step(&mut self, hop: &[f32], far_quiet_ms: f64) -> &[f32] {
        #[cfg(not(target_arch = "wasm32"))]
        let t0 = std::time::Instant::now();
        self.far_quiet_ms = far_quiet_ms;
        let raw = (self.record.is_some() || self.recent.is_some() || self.stats.is_some()).then(|| hop.to_vec());
        if let Some(l) = &mut self.learn {
            l.hop_mic.copy_from_slice(hop);
        }
        if self.chain.is_some() {
            let mut events = std::mem::take(&mut self.events);
            events.clear();
            self.chain.as_mut().expect("checked").far_end(far_quiet_ms <= 0.0);
            let out = self.chain.as_mut().expect("checked").step(hop, &mut events).to_vec();
            for e in &events {
                let mut app = None;
                match *e {
                    ChainEvent::Focus { t } => {
                        let focus = self.chain.as_ref().expect("checked").listened().to_vec();
                        self.on_focus(&focus, t);
                    }
                    ChainEvent::Cue { speech, t, .. } => {
                        if self.trace {
                            let row = self.cue_rows;
                            self.cue_rows += 1;
                            if row.is_multiple_of(3) {
                                self.outs.push(event(vec![("type", "trace".into()), ("primitive", "cue".into()), ("t", t.into()), ("speech", js::to_fixed(speech, 3).into())]));
                            }
                        }
                    }
                    ChainEvent::Level { .. } => self.level = level_of(e),
                    ref e => {
                        if let ChainEvent::Whisper { on: true, start, .. } = *e {
                            self.whispered(start);
                        }
                        if let Some(mut v) = e.to_value() {
                            if let (Some(Value::Obj(l)), Value::Obj(f)) = (self.level.take(), &mut v) {
                                match f.iter_mut().find(|(k, _)| k == "data") {
                                    Some((_, Value::Obj(data))) => data.extend(l),
                                    _ => f.extend(l),
                                }
                            }
                            app = Some(v);
                        }
                    }
                }
                if self.mine.is_some() && !matches!(e, ChainEvent::Focus { .. } | ChainEvent::Level { .. }) {
                    let (printed, now) = self.chain.as_ref().map_or((false, 0.0), |c| (c.has_print(), c.time()));
                    let mut told = std::mem::take(&mut self.told);
                    self.mine.as_mut().expect("checked").0.event(*e, app, far_quiet_ms, printed, (now, self.hops), &mut told);
                    self.tell(told);
                } else {
                    self.pass(e, app, far_quiet_ms);
                }
            }
            if std::mem::take(&mut self.restart) {
                self.chain.as_mut().expect("checked").reset_turn();
            }
            self.events = events;
            self.out.copy_from_slice(&out);
            if self.wake {
                self.tape_hop(hop);
                self.refine_print();
                self.feed_spot(hop);
                if !self.held.is_empty() {
                    self.release();
                }
            }
        } else {
            self.tape_hop(hop);
            self.feed_spot(hop);
            self.feed_whispers(hop);
            self.feed_enroll(hop);
            self.fed += HOP as u64;
            if !self.held.is_empty() {
                self.release();
            }
            self.out.copy_from_slice(hop);
        }
        self.hops += 1;
        let out = std::mem::take(&mut self.out);
        if let Some(p) = &mut self.packer {
            p.push(&out, &mut self.outs);
        }
        self.keep_history(&out);
        if let Some(raw) = raw {
            self.extras(&raw, &out);
        }
        self.out = out;
        // the whole hop, Spot and the rest included: what the device must fit in real time; wasm's host times it instead
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(c) = &mut self.chain {
            c.spent(t0.elapsed().as_secs_f64() * 1e3);
        }
        &self.out
    }

    // an event for the app, then for the turns
    fn pass(&mut self, e: &ChainEvent, app: Option<Value>, far_quiet_ms: f64) {
        if let Some(v) = app {
            self.on_event(&v);
            self.outs.push(Out::Event(v));
        }
        if let Some(tu) = &mut self.turns {
            self.restart |= tu.hop(std::slice::from_ref(e), far_quiet_ms, &mut self.turn_events);
        }
        self.outs.extend(self.turn_events.drain(..).map(Out::Event));
    }

    // what the print's gate gave: events as they are, a question for Timbre, a diag
    fn tell(&mut self, mut told: Vec<Told>) {
        for t in told.drain(..) {
            match t {
                Told::Event(e, app, far) => self.pass(&e, app, far),
                Told::Diag(v) => self.outs.push(Out::Event(v)),
                Told::Ask(seconds) => {
                    let Some((_, s)) = &self.mine else { continue };
                    let len = s.buf.len();
                    let n = (js::round(seconds * RATE) as usize).min(s.total.min(len as u64) as usize);
                    let pcm = (0..n).map(|i| s.buf[(s.pos + len - n + i) % len]).collect();
                    self.keys += 1;
                    self.mine_key = Some(self.keys);
                    self.outs.push(Out::Verify { key: self.keys, pcm });
                }
            }
        }
        self.told = told;
    }

    fn mine_hop(&mut self, hop: &[f32]) {
        let (speaking, now) = self.chain.as_ref().map_or((false, 0.0), |c| (c.speaking(), c.time()));
        let Some((m, s)) = &mut self.mine else { return };
        for &x in hop {
            s.buf[s.pos] = x;
            s.pos = (s.pos + 1) % s.buf.len();
        }
        s.total += hop.len() as u64;
        let mut told = std::mem::take(&mut self.told);
        m.hop(speaking, self.far_quiet_ms, now, self.hops, &mut told);
        if !m.asked() && told.is_empty() {
            self.mine_key = None;
        }
        self.tell(told);
    }

    fn on_focus(&mut self, hop: &[f32], t: f64) {
        if !self.wake {
            self.feed_spot(hop);
        }
        if self.mine.is_some() {
            self.mine_hop(hop);
        }
        if self.learn.is_some() {
            self.tap_learn(hop);
        }
        if self.enroll.is_some() {
            if !self.wake {
                self.tape_hop(hop);
            }
            self.feed_enroll(hop);
        }
        self.fed += HOP as u64;
        if self.trace && (t / HOP as f64) % TRACE_EVERY as f64 == 0.0 {
            let db = js::to_fixed(10.0 * log10(energy(hop) / HOP as f64 + 1e-12), 1);
            self.outs.push(event(vec![
                ("type", "trace".into()),
                ("primitive", "focus".into()),
                ("t", (t / RATE - self.chain.as_ref().map_or(FOCUS.lag, |c| c.focus_lag()) as f64 / RATE).into()),
                ("db", db.into()),
            ]));
        }
    }

    fn tape_hop(&mut self, hop: &[f32]) {
        if let Some(tape) = &mut self.tape {
            let at = (self.written % TAPE as u64) as usize;
            tape[at..at + HOP].copy_from_slice(hop);
            self.written += HOP as u64;
        }
    }

    fn cut(&self, start: f64, end: f64) -> Vec<f32> {
        let tape = self.tape.as_ref().expect("a tape");
        let now = self.written as i64;
        let from = js::max((now - TAPE as i64 + HOP as i64) as f64, js::round(start * RATE)) as i64;
        let to = js::min(now as f64, js::round(end * RATE)) as i64;
        (0..(to - from).max(0)).map(|i| tape[((from + i) as usize) % TAPE]).collect()
    }

    fn feed_whispers(&mut self, hop: &[f32]) {
        let (Some(w), outs) = (&mut self.whispers, &mut self.outs) else { return };
        let at = ((self.hops + 1) * HOP as u64) as f64 / RATE;
        w.push(hop, |e| {
            outs.push(match e {
                SpeechEvent::Start { start } => event(vec![("type", "whisperstart".into()), ("start", start.into()), ("at", at.into())]),
                SpeechEvent::End { start, end } => event(vec![("type", "whisperend".into()), ("start", start.into()), ("end", end.into()), ("at", at.into())]),
            })
        });
    }

    fn feed_spot(&mut self, pcm: &[f32]) {
        let Some((listener, names, shift)) = &mut self.spot else { return };
        let (names, shift) = (names.clone(), *shift);
        let mut heard = Vec::new();
        listener.push(pcm, |h| heard.push(h));
        let (utterances, said) = (listener.take_utterances(), listener.take_said());
        let reading = listener.reading().filter(|r| Some(r.0) != self.reading).map(|(i, w)| (i, w.to_string()));
        for h in heard {
            for w in h.wakes {
                let mut f = match w.to_value() {
                    Value::Obj(f) => f,
                    _ => unreachable!("an object"),
                };
                for (k, v) in f.iter_mut() {
                    if k == "start" || k == "end" {
                        *v = js::max(0.0, v.num().unwrap_or(0.0) - shift).into();
                    }
                }
                f.insert(0, ("type".into(), "wake".into()));
                self.on_wake(f);
            }
            let scores = || Value::Arr(names.iter().zip(&h.scores).map(|(w, &s)| obj([("word", w.as_str().into()), ("score", s.into())])).collect());
            if self.trace && h.step % 3 == 0 {
                let speech = h.speech.map_or(0.0, |p| p as f64);
                self.outs.push(event(vec![("type", "trace".into()), ("primitive", "spot".into()), ("t", (h.step as f64 * 0.03 - shift).into()), ("speech", speech.into()), ("scores", scores())]));
            }
            if let (None, Some(p), 0) = (&self.chain, h.speech, h.step % 10) {
                self.outs.push(event(vec![("type", "heard".into()), ("speech", (p as f64).into()), ("scores", scores())]));
            }
        }
        if let Some((i, text)) = reading {
            self.reading = Some(i);
            self.outs.push(event(vec![("type", "reading".into()), ("index", (i as f64).into()), ("text", text.into())]));
        }
        for w in said {
            let at = |t: f64| Value::from(js::max(0.0, t - shift));
            self.outs.push(event(vec![("type", "word".into()), ("index", (w.index as f64).into()), ("text", w.text.as_str().into()), ("start", at(w.start)), ("end", at(w.end))]));
        }
        for u in utterances {
            for e in commands::utterance_events(&u, &self.commands, shift) {
                self.outs.push(Out::Event(e));
            }
        }
    }

    fn on_wake(&mut self, mut w: Vec<(String, Value)>) {
        let get = |w: &[(String, Value)], k: &str| w.iter().find(|(x, _)| x == k).and_then(|(_, v)| v.num()).unwrap_or(0.0);
        if self.tape.is_none() || (self.chain.is_some() && !self.wake) {
            self.outs.push(Out::Event(Value::Obj(w)));
            return;
        }
        let (start, end) = (get(&w, "start"), get(&w, "end"));
        if let Some(c) = &mut self.chain {
            let gap = c.wake(start, end);
            let data = obj([("far", c.far().into()), ("gapDb", gap.map_or(Value::Null, |g| js::to_fixed(g, 1).into()))]);
            self.outs.push(event(vec![("type", "diag".into()), ("code", "wake.far".into()), ("level", "info".into()), ("data", data)]));
            // the word and whatever of the request the tape holds already: the print of whoever woke it
            self.wake_print(start, f64::INFINITY);
            self.refine = Some((start, start + REFINE_AFTER));
        }
        if !self.verify {
            let audio = self.cut(start, end);
            w.push(("audio".into(), Value::Floats(audio)));
            self.outs.push(Out::Event(Value::Obj(w)));
            return;
        }
        self.keys += 1;
        self.held.push(Held { wake: w, ready: js::round(end * RATE) as u64 + VERIFY_AFTER as u64, key: self.keys, cut: false });
    }

    fn wake_print(&mut self, start: f64, end: f64) {
        let pcm = self.cut(start, end);
        if let Some(c) = &mut self.chain {
            if c.print_from_wake(&pcm).unwrap_or(false) {
                self.outs.push(event(vec![("type", "diag".into()), ("code", "wake.print".into()), ("level", "info".into()), ("data", obj([("seconds", (pcm.len() as f64 / RATE).into())]))]));
                if self.mine.is_some() {
                    self.outs.push(Out::Window { pcm, far_quiet_ms: f64::INFINITY, t: WAKE_WINDOW });
                }
            }
        }
    }

    fn refine_print(&mut self) {
        let Some((start, at)) = self.refine else { return };
        if (self.written as f64) < at * RATE {
            return;
        }
        self.refine = None;
        self.wake_print(start, at);
    }

    fn release(&mut self) {
        for i in 0..self.held.len() {
            if self.held[i].ready > self.written || self.held[i].cut {
                continue;
            }
            let get = |k: &str| self.held[i].wake.iter().find(|(x, _)| x == k).and_then(|(_, v)| v.num()).unwrap_or(0.0);
            let (start, end) = (get("start"), get("end"));
            let audio = self.cut(start, end);
            let pcm = self.cut(start, end + VERIFY_AFTER as f64 / RATE);
            let h = &mut self.held[i];
            h.wake.push(("audio".into(), Value::Floats(audio)));
            h.cut = true;
            self.outs.push(Out::Verify { key: h.key, pcm });
        }
    }

    // Timbre's answer for a held wake: the wake with the likeness, or a diag for another voice
    pub fn verified(&mut self, key: u32, same: bool, score: f64) {
        if self.mine_key == Some(key) {
            self.mine_key = None;
            let mut told = std::mem::take(&mut self.told);
            if let Some((m, _)) = &mut self.mine {
                m.verdict(score, self.far_quiet_ms, self.hops, &mut told);
            }
            self.tell(told);
            return;
        }
        let Some(i) = self.held.iter().position(|h| h.key == key) else { return };
        let h = self.held.remove(i);
        if same {
            let mut f = h.wake;
            f.push(("voice".into(), score.into()));
            self.outs.push(Out::Event(Value::Obj(f)));
        } else {
            let word = h.wake.iter().find(|(k, _)| k == "word").map_or(Value::Null, |(_, v)| v.clone());
            self.outs.push(event(vec![
                ("type", "diag".into()),
                ("code", "wake.other-voice".into()),
                ("level", "info".into()),
                ("data", obj([("word", word), ("voice", js::to_fixed(score, 3).into())])),
            ]));
        }
    }

    fn feed_enroll(&mut self, hop: &[f32]) {
        let Some(en) = &mut self.enroll else { return };
        let shift = self.chain.as_ref().map_or(0.0, |c| c.focus_lag() as f64 / RATE) - en.stream;
        let tape = en.tape;
        let mut takes = Vec::new();
        let enroller = &mut en.enroller;
        en.spot.push(hop, |_, logp, speech| enroller.frame(logp, speech, |t| takes.push(t.clone())));
        let done = en.enroller.done();
        for take in takes {
            let mut v = match take.to_value() {
                Value::Obj(f) => f,
                _ => unreachable!("an object"),
            };
            for (k, x) in v.iter_mut() {
                if k == "start" {
                    *x = js::max(0.0, take.start - shift).into();
                } else if k == "end" {
                    *x = js::max(0.0, take.end - shift).into();
                }
            }
            v.insert(0, ("type".into(), "take".into()));
            self.outs.push(Out::Event(Value::Obj(v)));
            if take.ok {
                let audio = self.cut(tape + take.start, tape + take.end);
                self.enroll.as_mut().expect("enrolling").audio.push(audio);
            }
        }
        let en = self.enroll.as_mut().expect("enrolling");
        if done && !en.sent {
            en.sent = true;
            let e = match en.enroller.result() {
                Ok(r) => {
                    let audio = en.audio.concat();
                    event(vec![
                        ("type", "enrolled".into()),
                        ("word", r.word.to_value()),
                        ("takes", Value::Arr(r.takes.iter().map(|t| t.to_value()).collect())),
                        ("warnings", Value::Arr(r.warnings)),
                        ("audio", Value::Floats(audio)),
                    ])
                }
                Err(err) => event(vec![("type", "enrolled".into()), ("error", err.to_string().into())]),
            };
            self.outs.push(e);
        }
    }

    fn tap_learn(&mut self, hop: &[f32]) {
        let speaking = self.chain.as_ref().is_some_and(Chain::voicing);
        let t = ((self.hops + 1) * HOP as u64) as f64;
        let far_quiet_ms = self.far_quiet_ms;
        let l = self.learn.as_mut().expect("learning");
        let mic = std::mem::take(&mut l.hop_mic);
        let window = l.hop(hop, &mic, speaking);
        l.hop_mic = mic;
        if let Some(pcm) = window {
            self.outs.push(Out::Window { pcm, far_quiet_ms, t });
        }
    }

    fn keep_history(&mut self, out: &[f32]) {
        let Some(h) = &mut self.history else { return };
        for &x in out {
            h.buf[h.pos] = x;
            h.pos = (h.pos + 1) % h.buf.len();
        }
        h.total += out.len() as u64;
        if let Some(u) = &mut self.utterance {
            u.parts.push(out.to_vec());
        }
    }

    // the whisper Focus removed before it was told, put back from the mic: the phrase to come starts with it
    fn whispered(&mut self, start: f64) {
        let from = self.out_index(start);
        let (Some(h), Some(c)) = (&mut self.history, &self.chain) else { return };
        let n = (h.total as i64 - from).clamp(0, h.buf.len() as i64) as usize;
        let mic = c.passed_before(n);
        let len = h.buf.len();
        for (i, &x) in mic.iter().enumerate() {
            h.buf[(h.pos + len - mic.len() + i) % len] = x;
        }
        if let Some(u) = &mut self.utterance {
            let mut all = u.parts.concat();
            let k = mic.len().min(all.len());
            let at = all.len() - k;
            all[at..].copy_from_slice(&mic[mic.len() - k..]);
            u.parts = vec![all];
        }
    }

    // output sample index of a time on the chain's clock: the chain's delay
    fn out_index(&self, t: f64) -> i64 {
        js::round(t * RATE) as i64 + self.chain.as_ref().map_or(0, |c| c.delay() as i64)
    }

    fn on_event(&mut self, v: &Value) {
        let Some(h) = &self.history else { return };
        let (total, len) = (h.total as i64, h.buf.len() as i64);
        match v.get("type").and_then(Value::str) {
            Some("speechstart") => {
                let start = v.get("start").and_then(Value::num).unwrap_or(0.0);
                let at = self.out_index(start);
                let from = (total - len).max(at - js::round(PREROLL * RATE) as i64);
                let n = (total - from).max(0) as usize;
                let head: Vec<f32> = (0..n).map(|i| h.buf[(h.pos + h.buf.len() * 2 - n + i) % h.buf.len()]).collect();
                self.utterance = Some(Utterance { parts: vec![head], start: start - (at - from) as f64 / RATE, far: Vec::new() });
            }
            Some("speechcancel") => self.utterance = None,
            Some("diag") if v.get("code").and_then(Value::str) == Some("speech.far") => {
                let (Some(u), Some(d)) = (&mut self.utterance, v.get("data")) else { return };
                let t = |k: &str| d.get(k).and_then(Value::num).unwrap_or(0.0);
                u.far.push((t("start"), t("end")));
            }
            Some("speechend") => {
                let Some(u) = self.utterance.take() else { return };
                let end = v.get("end").and_then(Value::num).unwrap_or(0.0);
                let mut all = u.parts.concat();
                for &(a, b) in &u.far {
                    let at = |t: f64| js::round(js::max(0.0, t - u.start) * RATE) as usize;
                    silence(&mut all, at(a), at(b));
                }
                let keep = (all.len() as i64 - (total - self.out_index(end)).max(0)).max(0) as usize;
                let o = self.output.expect("utterances come with an output");
                let pcm = encode(&Resampler::all(&all[..keep], RATE, o.rate).expect("rate checked"), o.format);
                let level = v.get("voiceDb").map(|_| {
                    let field = |k: &str| v.get(k).cloned().unwrap_or(Value::Null);
                    obj([("voiceDb", field("voiceDb")), ("noiseDb", field("noiseDb")), ("refDb", field("refDb"))])
                });
                self.outs.push(Out::Utterance { pcm, start: u.start, end, level });
            }
            _ => {}
        }
    }

    fn extras(&mut self, raw: &[f32], out: &[f32]) {
        let speaking = self.chain.as_ref().is_some_and(Chain::speaking);
        if let Some(s) = &mut self.stats {
            s.hops += 1;
            if speaking {
                s.speech += 1;
            } else {
                s.raw_quiet += energy(raw);
                s.out_quiet += energy(out);
            }
        }
        if let Some(rec) = &mut self.record {
            let n = HOP.min(rec.left.len() - rec.at);
            rec.left[rec.at..rec.at + n].copy_from_slice(&raw[..n]);
            rec.right[rec.at..rec.at + n].copy_from_slice(&out[..n]);
            rec.at += n;
            if rec.at >= rec.left.len() {
                let w = wav(&[&rec.left, &rec.right], RATE as u32);
                self.outs.push(Out::Record(w));
                self.record = None;
            }
        }
        if let Some(k) = &mut self.recent {
            for i in 0..HOP {
                k.raw[k.pos] = raw[i];
                k.out[k.pos] = out[i];
                k.pos = (k.pos + 1) % k.raw.len();
                if k.pos == 0 {
                    k.full = true;
                }
            }
        }
    }
}

// one window every 1.5 s until the print holds 40, then one every 10 s; only while the far end and the agent's voice were quiet 2 s
const LEARN_GAP: [f64; 2] = [1.5 * RATE, 10.0 * RATE];
const LEARN_SLOW: usize = 40;
const LEARN_QUIET_MS: f64 = 2000.0;
// a voice this much over the print's, rejected by it in CLOSER_WINDOWS windows that sound alike, takes the print over; never once the print holds FROZEN windows (~20 s)
const CLOSER_DB: f64 = 6.0;
const CLOSER_WINDOWS: usize = 3;
const FROZEN: usize = 14;

fn median(v: &[f64]) -> f64 {
    let mut w = v.to_vec();
    w.sort_by(f64::total_cmp);
    w[w.len() / 2]
}

// the background side of an input: the print it learns from the user's windows, and the voice that verifies its wakes
pub struct Coach {
    pub reference: Option<Voiceprint>,
    learner: Option<Learner>,
    sent: Option<Vec<f32>>,
    // what Focus got before the print was ready
    early: Option<Vec<f32>>,
    at: f64,
    // the voice of the last wake word, for the checks when the app gave no print and none is learned
    wake: Option<Voiceprint>,
    // a print started from a wake word or the app's never moves to a closer voice
    fixed: bool,
    // the loudest window the mic gave, and the mic's level of each window of the print
    top: f64,
    levels: Vec<f64>,
    // a closer voice the print rejects, learned apart until it is heard enough to take over
    closer: Option<(Learner, Vec<f64>)>,
}

// a window at a negative time is a wake word's audio (Pipeline::wake_print), not speech to learn from
const WAKE_WINDOW: f64 = -1.0;

pub enum Coached {
    // a diag `print.learn`, `print.reject`, `print.restart` or `print.closer` (the platform adds how long Timbre took, `ms`), then maybe `learn` and `voiceprint`
    Event(Value),
    // the new print's embedding, for the chain
    Print(Vec<f32>),
}

impl Coach {
    pub fn new(reference: Option<Voiceprint>) -> Coach {
        Coach { reference, learner: None, sent: None, early: None, at: f64::NEG_INFINITY, wake: None, fixed: false, top: f64::NEG_INFINITY, levels: Vec::new(), closer: None }
    }

    // the checks go to the learned print from now on, as for an input that learned from the start
    pub fn learner(&mut self, start: Option<&Voiceprint>) -> f64 {
        self.reference = None;
        let l = Learner::new("focus", start);
        let progress = l.progress();
        self.learner = Some(l);
        self.sent = start.map(|p| p.embedding().to_vec());
        self.early = None;
        self.fixed = start.is_some();
        self.top = f64::NEG_INFINITY;
        self.levels.clear();
        self.closer = None;
        progress
    }

    pub fn forget(&mut self) {
        if let Some(l) = &mut self.learner {
            l.forget();
        }
        self.sent = None;
        self.early = None;
        self.top = f64::NEG_INFINITY;
        self.levels.clear();
        self.closer = None;
    }

    // a window from the real-time side at its sample `t`
    pub fn window(&mut self, timbre: &mut Timbre, pcm: &[f32], far_quiet_ms: f64, t: f64) -> Result<Vec<Coached>, Error> {
        if t == WAKE_WINDOW {
            self.wake = if pcm.len() >= timbre.min() { Some(timbre.embed(pcm, "wake")?) } else { None };
            return Ok(Vec::new());
        }
        let (pcm, mic) = pcm.split_at(pcm.len() / 2);
        let Some(l) = &mut self.learner else { return Ok(Vec::new()) };
        let count = l.voiceprint().map_or(0, |p| p.windows.len());
        let gap = LEARN_GAP[(count >= LEARN_SLOW) as usize];
        if t - self.at < gap || far_quiet_ms < LEARN_QUIET_MS || rms(mic) < LEVEL {
            return Ok(Vec::new());
        }
        let level = 20.0 * log10(rms(mic) + 1e-9);
        self.top = self.top.max(level);
        if level < self.top - NEAR_GAP_DB {
            return Ok(Vec::new());
        }
        self.at = t;
        // judged on the mic: Focus follows the print's voice and hides a closer one from its own output
        if !self.fixed && !self.levels.is_empty() && self.levels.len() < FROZEN && level >= median(&self.levels) + CLOSER_DB {
            let c = timbre.window(mic)?;
            if l.matches(&c) {
                self.closer = None;
            } else {
                let (cl, heard) = self.closer.get_or_insert_with(|| (Learner::new("focus", None), Vec::new()));
                if cl.learn(c).accepted {
                    heard.push(level);
                } else {
                    self.closer = None;
                }
                if self.closer.as_ref().is_some_and(|(_, h)| h.len() >= CLOSER_WINDOWS) {
                    let (cl, heard) = self.closer.take().expect("checked");
                    *l = cl;
                    self.levels = heard;
                    self.sent = None;
                    self.early = None;
                    let out = vec![Coached::Event(obj([("type", "diag".into()), ("code", "print.closer".into()), ("level", "info".into()), ("data", obj([("db", js::to_fixed(level, 1).into())]))]))];
                    return self.hand_off(out);
                }
                return Ok(Vec::new());
            }
        }
        if rms(pcm) < LEVEL {
            return Ok(Vec::new());
        }
        let r = l.learn(timbre.window(pcm)?);
        if r.accepted {
            self.levels.push(level);
        }
        let code = if r.accepted {
            "print.learn"
        } else if r.restarted {
            "print.restart"
        } else {
            "print.reject"
        };
        let mut out = vec![Coached::Event(obj([
            ("type", "diag".into()),
            ("code", code.into()),
            ("level", "info".into()),
            ("data", obj([("score", js::to_fixed(r.score, 3).into()), ("progress", l.progress().into())])),
        ]))];
        if !r.accepted {
            return Ok(out);
        }
        out.push(Coached::Event(obj([("type", "learn".into()), ("progress", l.progress().into())])));
        self.hand_off(out)
    }

    // the learner's print to Focus: early from its first windows, then the ready print when it moves
    fn hand_off(&mut self, mut out: Vec<Coached>) -> Result<Vec<Coached>, Error> {
        let l = self.learner.as_ref().expect("learning");
        let Some(print) = l.voiceprint() else {
            // Focus gets the voice from its first window (1.5 s): as good for it as the ready print, 5 s sooner
            if let Some(e) = l.early().filter(|e| !self.early.as_ref().is_some_and(|s| dot(e, s) >= RESEND)) {
                self.early = Some(e.clone());
                out.push(Coached::Print(e));
            }
            return Ok(out);
        };
        if self.sent.as_ref().is_some_and(|s| dot(print.embedding(), s) >= RESEND) {
            return Ok(out);
        }
        self.sent = Some(print.embedding().to_vec());
        out.push(Coached::Print(print.embedding().to_vec()));
        out.push(Coached::Event(obj([("type", "voiceprint".into()), ("json", print.to_value())])));
        Ok(out)
    }

    // a wake's or a phrase's audio against the reference print, else the learned one: same voice and score; no print, or too short, counts as the same
    pub fn verify(&self, timbre: &mut Timbre, pcm: &[f32]) -> Result<(bool, f64), Error> {
        let learned = if self.reference.is_none() { self.learner.as_ref().and_then(Learner::voiceprint) } else { None };
        match self.reference.as_ref().or(learned.as_ref()).or(self.wake.as_ref()) {
            // a word and its 0.5 s past one window: Timbre's windows, as for a print
            Some(r) if pcm.len() >= timbre.min() => {
                let v = verify(r, &timbre.windows(pcm)?, Level::Balanced);
                Ok((v.same, v.score))
            }
            _ => Ok((true, 1.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // the SDK's own models and fixtures (packages/alkove): skipped where they are not fetched
    #[test]
    fn a_wake_word_gives_the_checks_their_voice() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove");
        let Ok(bytes) = std::fs::read(root.join(".cache/models/alkove-timbre-1.alk")) else { return };
        let mut timbre = Timbre::new(&Arc::new(Model::load(&bytes).unwrap())).unwrap();
        let wav = |n: &str| {
            let b = std::fs::read(root.join("test/fixtures").join(n)).unwrap();
            let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
            b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect::<Vec<f32>>()
        };
        let (enroll, speech) = (wav("enroll.wav"), wav("speech.wav"));
        let mut noise = 0x2545_f491u32;
        let other: Vec<f32> = (0..24000)
            .map(|_| {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                noise as f32 / u32::MAX as f32 * 0.2 - 0.1
            })
            .collect();
        let mut coach = Coach::new(None);
        assert_eq!(coach.verify(&mut timbre, &other).unwrap(), (true, 1.0));
        assert!(coach.window(&mut timbre, &enroll[..48000], f64::INFINITY, WAKE_WINDOW).unwrap().is_empty());
        assert!(coach.verify(&mut timbre, &speech[..24000]).unwrap().0);
        assert!(!coach.verify(&mut timbre, &other).unwrap().0);
    }

    #[test]
    fn a_whisper_passes_from_its_start_and_a_voice_is_untouched() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove");
        let load = |n: &str| std::fs::read(root.join(".cache/models").join(n)).ok().map(|b| Arc::new(Model::load(&b).unwrap()));
        let (Some(focus), Some(cue)) = (load("alkove-focus-1.alk"), load("alkove-cue-1.alk")) else { return };
        let wav = |n: &str| {
            let b = std::fs::read(root.join("test/fixtures").join(n)).unwrap();
            let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
            b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect::<Vec<f32>>()
        };
        let run = |pcm: &[f32], whisper: bool, only_my_voice: bool| {
            let o = obj([("chain", obj([("whispers", whisper.into())])), ("onlyMyVoice", only_my_voice.into()), ("output", obj([("utterance", true.into())]))]);
            let mut p = Pipeline::new(Some(&focus), Some(&cue), None, PipelineOptions::from_value(&o).unwrap()).unwrap();
            let (mut out, mut told, mut phrases) = (Vec::new(), Vec::new(), Vec::new());
            for hop in [pcm, &[0.0; 32000]].concat().as_chunks::<HOP>().0 {
                out.extend_from_slice(p.step(hop, f64::INFINITY));
                for o in p.drain() {
                    match o {
                        Out::Event(e) if e.get("code").and_then(Value::str) == Some("speech.whisper") => told.push(e.get("data").unwrap().clone()),
                        Out::Utterance { pcm, start, .. } => phrases.push((start, pcm.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect::<Vec<f32>>())),
                        _ => {}
                    }
                }
            }
            (out, told, phrases)
        };
        let power = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32;
        let whisper = wav("whisper.wav");
        let (out, told, phrases) = run(&whisper, true, false);
        let start = told[0].get("start").and_then(Value::num).unwrap();
        let at = told[0].get("at").and_then(Value::num).unwrap();
        assert!(start < 0.5 && (0.5..1.2).contains(&(at - start)), "told within 1.2 s: {start} {at}");
        let first = &phrases[0].1[..16000];
        assert!(phrases[0].0 < 0.5 && power(first) > power(&whisper[4800..20800]) * 0.2, "the phrase has the second before it was told");
        let second = |x: &[f32]| power(&x[8000..24000]);
        assert!(second(&run(&whisper, false, false).0) < second(&out) * 0.1, "without it, Focus removes the whisper");
        assert!(run(&whisper, true, true).1.is_empty(), "onlyMyVoice: whose whisper it is cannot be told");
        let voice = wav("speech.wav");
        let ((a, told, _), (b, ..)) = (run(&voice, true, false), run(&voice, false, false));
        assert!(told.is_empty() && a == b);
        let both: Vec<f32> = voice[32000..48000].iter().zip(&whisper).map(|(v, w)| v + w).collect();
        let (_, told, _) = run(&[&whisper[..32000], &both, &whisper, &whisper].concat(), true, false);
        let time = |i: usize, k: &str| told[i].get(k).and_then(Value::num).unwrap();
        assert!(told.len() == 3 && time(2, "start") >= time(1, "at"), "a whisper told again starts where the last was over, not before");
    }

    #[test]
    fn with_only_my_voice_any_whisper_lets_a_whisper_through_and_no_other_voice() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove");
        let load = |n: &str| std::fs::read(root.join(".cache/models").join(n)).ok().map(|b| Arc::new(Model::load(&b).unwrap()));
        let (Some(focus), Some(cue), Some(timbre)) = (load("alkove-focus-1.alk"), load("alkove-cue-1.alk"), load("alkove-timbre-1.alk")) else { return };
        let wav = |n: &str| {
            let b = std::fs::read(root.join("test/fixtures").join(n)).unwrap();
            let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
            b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect::<Vec<f32>>()
        };
        let print = Timbre::new(&timbre).unwrap().embed(&wav("enroll.wav"), "raw").unwrap().embedding().to_vec();
        // Timbre answers someone else each time: what is told was never judged
        let run = |pcm: &[f32], any: bool| {
            let chain = obj([("whispers", true.into()), ("print", Value::Floats(print.clone()))]);
            let o = obj([("chain", chain), ("onlyMyVoice", true.into()), ("anyWhisper", any.into()), ("output", obj([("utterance", true.into())]))]);
            let mut p = Pipeline::new(Some(&focus), Some(&cue), None, PipelineOptions::from_value(&o).unwrap()).unwrap();
            let (mut whispers, mut phrases, mut out) = (0, Vec::new(), Vec::new());
            for hop in [pcm, &[0.0; 32000]].concat().as_chunks::<HOP>().0 {
                out.extend_from_slice(p.step(hop, f64::INFINITY));
                for o in p.drain().collect::<Vec<_>>() {
                    match o {
                        Out::Event(e) if e.get("code").and_then(Value::str) == Some("speech.whisper") => whispers += 1,
                        Out::Utterance { start, .. } => phrases.push(start),
                        Out::Verify { key, .. } => p.verified(key, false, 0.0),
                        _ => {}
                    }
                }
            }
            (whispers, phrases, out)
        };
        let (whisper, voice) = (wav("whisper.wav"), wav("speech.wav"));
        let (told, phrases, _) = run(&whisper, true);
        assert!(told > 0 && phrases.first().is_some_and(|s| *s < 0.5), "the whisper is a phrase from its start: {told} {phrases:?}");
        let (told, phrases, _) = run(&whisper, false);
        assert!(told == 0 && phrases.is_empty(), "without it, the whisper stays out");
        let (a, b) = (run(&voice, true), run(&voice, false));
        assert!(a.0 == 0 && a.1.is_empty() && a.2 == b.2, "a refused voice stays out, and the sound is the same to the bit");
    }

    #[test]
    fn a_closer_voice_takes_the_print_early_never_a_given_one() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove");
        let Ok(bytes) = std::fs::read(root.join(".cache/models/alkove-timbre-1.alk")) else { return };
        let mut timbre = Timbre::new(&Arc::new(Model::load(&bytes).unwrap())).unwrap();
        let wav = |n: &str| {
            let b = std::fs::read(root.join("test/fixtures").join(n)).unwrap();
            let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
            b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect::<Vec<f32>>()
        };
        let user = [wav("enroll.wav"), wav("speech.wav")].concat();
        // the same speech a third faster: another voice to Timbre
        let other: Vec<f32> = (0..user.len() * 3 / 4).map(|i| user[i * 4 / 3]).collect();
        let window = |v: &[f32], k: usize, gain: f32| {
            let n = v.len() / WINDOW;
            let w: Vec<f32> = v[k % n * WINDOW..][..WINDOW].iter().map(|x| x * gain).collect();
            [w.clone(), w].concat()
        };
        let closer = |out: &[Coached]| out.iter().any(|c| matches!(c, Coached::Event(e) if e.get("code").and_then(Value::str) == Some("print.closer")));
        let run = |coach: &mut Coach, timbre: &mut Timbre, first: usize| {
            let mut t = 0.0;
            let mut moved = false;
            for k in 0..first + 4 {
                let w = if k < first { window(&user, k, 0.1) } else { window(&other, k, 0.4) };
                t += 1.5 * RATE;
                moved |= closer(&coach.window(timbre, &w, f64::INFINITY, t).unwrap());
            }
            moved
        };
        let mut coach = Coach::new(None);
        coach.learner(None);
        assert!(run(&mut coach, &mut timbre, 3), "a voice 12 dB closer within the first seconds takes the print");
        assert!(coach.verify(&mut timbre, &other[..2 * WINDOW]).unwrap().0);
        assert!(!coach.verify(&mut timbre, &user[..2 * WINDOW]).unwrap().0);
        coach.learner(None);
        assert!(!run(&mut coach, &mut timbre, 2 * FROZEN), "the print is frozen once it holds FROZEN windows");
        let given = timbre.embed(&user, "app").unwrap();
        coach.learner(Some(&given));
        assert!(!run(&mut coach, &mut timbre, 3), "a print from the app or a wake word never moves");
    }
}
