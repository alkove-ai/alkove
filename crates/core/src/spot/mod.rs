mod enroll;
pub mod phones;
pub mod search;
mod tables;

use std::sync::Arc;

use alkove_engine::{Model, Session};

pub use enroll::{EnrollOptions, EnrollResult, Enroller, Take, ENROLL};
use phones::{to_ids, to_ipa};
use search::{Pause, Search, NEG};

use crate::level::Chunker;
use crate::lex::{check_text, Lex, Pronunciation};
use crate::value::{obj, Value};
use crate::{js, plan, stream_io, Error, SPOT_ID};

pub const CHUNK: usize = 480;
pub const CLASSES: usize = 66;
// the bottom's frame, what every top reads
pub const HIDDEN: usize = 192;
pub const LAG_STEPS: i64 = 3;
pub const SPEECH_LAG_STEPS: usize = 1;
pub const FRAME: f64 = 0.03;

// median of ~30 typed words per language at 0.5 false alarm / h on Spot as the engine runs it; ro's and sv's test sets (1 h or less) are too short: the common median
const UNCALIBRATED: [(&str, f64); 11] = [("fr", -1.12), ("en", -1.2), ("es", -1.07), ("it", -0.98), ("pt", -1.32), ("ca", -1.06), ("ro", -1.12), ("de", -1.12), ("nl", -1.47), ("pl", -1.34), ("sv", -1.12)];
const UNCALIBRATED_ANY: f64 = -1.12;
// the threshold after a pause sits this much under the one anywhere (mean over the typed words)
pub const PAUSE_GAP: f64 = -0.70;
pub const BOUNDS_MAX: f64 = -0.6;
pub const BOUNDS_MIN: f64 = -2.2;
// a threshold after a pause often sits under −2.2: it has its own floor
pub const BOUNDS_PAUSE_MIN: f64 = -2.9;
// a Lex variant under this probability is not searched: on common words variants only add false alarms
pub const VARIANT: f64 = 0.15;
const PAUSE_WAIT: i32 = 10;
const PAUSE_GUARD: i64 = 7;
const PAUSE_LEVEL: f64 = 0.7;
const REFRACTORY_S: f64 = 1.0;
// the tops run from 2 frames before what the speech head hears to 17 after (results/spot_gate.json)
const GATE_LEVEL: f32 = 0.7;
const GATE_HANG: i64 = 17;
// the bottom's last frames, replayed through the tops turned back on: their state is then exact again
const GATE_REPLAY: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub anywhere: f64,
    pub pause: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub ipa: String,
    pub ids: Vec<u32>,
    pub lang: String,
    pub p: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub lang: Vec<String>,
    pub phonemes: Vec<Variant>,
    pub thresholds: Thresholds,
    pub calibrated: bool,
    // 'raw' or 'focus': the audio it was set on
    pub chain: String,
    pub warnings: Vec<Value>,
}

pub fn default_thresholds(lang: &[String]) -> Thresholds {
    let known: Vec<f64> = lang.iter().filter_map(|l| UNCALIBRATED.iter().find(|(k, _)| k == l).map(|&(_, v)| v)).collect();
    let anywhere = if known.is_empty() { UNCALIBRATED_ANY } else { known.into_iter().fold(f64::INFINITY, js::min) };
    Thresholds { anywhere, pause: clamp_pause(anywhere + PAUSE_GAP) }
}

pub fn clamp_threshold(v: f64) -> f64 {
    js::max(BOUNDS_MIN, js::min(BOUNDS_MAX, v))
}

pub fn clamp_pause(v: f64) -> f64 {
    js::max(BOUNDS_PAUSE_MIN, js::min(BOUNDS_MAX, v))
}

fn warning(code: &str, message: &str, more: Vec<(&str, Value)>) -> Value {
    let mut f = vec![("code".to_string(), Value::from(code)), ("message".to_string(), Value::from(message))];
    f.extend(more.into_iter().map(|(k, v)| (k.to_string(), v)));
    Value::Obj(f)
}

impl Word {
    // what the web SDK's `word.toJSON()` gives: the variants' probabilities to 4 decimals
    pub fn to_value(&self) -> Value {
        let phonemes = self.phonemes.iter().map(|v| obj([("ipa", v.ipa.as_str().into()), ("lang", v.lang.as_str().into()), ("p", js::to_fixed(v.p, 4).into())])).collect::<Vec<_>>();
        obj([
            ("alkove", "word".into()),
            ("spot", SPOT_ID.into()),
            ("text", self.text.as_str().into()),
            ("lang", self.lang.iter().map(|l| Value::from(l.as_str())).collect::<Vec<_>>().into()),
            ("phonemes", Value::Arr(phonemes)),
            ("thresholds", obj([("anywhere", self.thresholds.anywhere.into()), ("pause", self.thresholds.pause.into())])),
            ("calibrated", self.calibrated.into()),
            ("chain", self.chain.as_str().into()),
        ])
    }

    // None for a word compiled for another Spot: its thresholds no longer hold, compile its text again
    pub fn from_value(v: &Value) -> Result<Option<Word>, Error> {
        if v.get("alkove").and_then(Value::str) != Some("word") {
            return Err(Error::Type("not an Alkove word".into()));
        }
        if v.get("spot").and_then(Value::str) != Some(SPOT_ID) {
            return Ok(None);
        }
        let bad = || Error::Type("not an Alkove word".into());
        let s = |k: &str| v.get(k).and_then(Value::str).map(str::to_string).ok_or_else(bad);
        let lang = v.get("lang").and_then(Value::arr).ok_or_else(bad)?.iter().map(|l| l.str().map(str::to_string).ok_or_else(bad)).collect::<Result<Vec<_>, _>>()?;
        let mut phonemes = Vec::new();
        for p in v.get("phonemes").and_then(Value::arr).ok_or_else(bad)? {
            let ipa = p.get("ipa").and_then(Value::str).ok_or_else(bad)?.to_string();
            let vlang = p.get("lang").and_then(Value::str).ok_or_else(bad)?.to_string();
            let ids = to_ids(&ipa, &vlang).unwrap_or_default();
            if !ids.is_empty() {
                phonemes.push(Variant { ipa, ids, lang: vlang, p: p.get("p").and_then(Value::num).ok_or_else(bad)? });
            }
        }
        if phonemes.is_empty() {
            return Err(bad());
        }
        let t = v.get("thresholds").ok_or_else(bad)?;
        let thresholds = Thresholds { anywhere: t.get("anywhere").and_then(Value::num).ok_or_else(bad)?, pause: t.get("pause").and_then(Value::num).ok_or_else(bad)? };
        let calibrated = v.get("calibrated").and_then(Value::bool).ok_or_else(bad)?;
        Ok(Some(Word { text: s("text")?, lang, phonemes, thresholds, calibrated, chain: s("chain")?, warnings: Vec::new() }))
    }

    // as `wordOf`: an outdated word is an error
    pub fn of(v: &Value) -> Result<Word, Error> {
        Word::from_value(v)?.ok_or_else(|| {
            let text = v.get("text").and_then(Value::str).unwrap_or("");
            Error::Alkove("word.outdated", format!("Compiled for another Spot: compile \"{text}\" again."))
        })
    }
}

// a typed word (Lex), or phonemes between slashes (no Lex)
pub fn compile(text: &str, langs: &[String], chain: Option<&str>, lex: Option<&mut Lex>) -> Result<Word, Error> {
    let mut warnings = Vec::new();
    let phonemes: Vec<Variant> = if let Some(typed) = crate::text::slashed(text) {
        let lang = langs.first().map_or("", String::as_str);
        let ids = to_ids(typed, lang).unwrap_or_default();
        if ids.is_empty() {
            return Err(Error::Type(format!("word.phonemes: no known phoneme in {text}")));
        }
        vec![Variant { ipa: to_ipa(&ids), ids, lang: lang.to_string(), p: 1.0 }]
    } else {
        if langs.is_empty() {
            return Err(Error::Type("lang is required for a typed word".into()));
        }
        let lex = lex.ok_or(Error::Missing("lex"))?;
        warnings.extend(check_text(&crate::text::spoken(text, &langs[0])));
        let mut seen: Vec<Vec<u32>> = Vec::new();
        let mut out = Vec::new();
        for l in langs {
            for v in lex.phonemize(text, l, 3, |v: &Pronunciation, i| i == 0 || v.p >= VARIANT)? {
                if seen.contains(&v.ids) {
                    continue;
                }
                seen.push(v.ids.clone());
                out.push(Variant { ipa: v.ipa, ids: v.ids, lang: l.clone(), p: v.p });
            }
        }
        if out.is_empty() {
            return Err(Error::Type(format!("word.phonemes: no phoneme for \"{text}\"")));
        }
        out
    };
    let vowels = phonemes[0].ids.iter().filter(|&&i| crate::lex::vowel(i)).count();
    if phonemes[0].ids.len() < 6 || vowels < 3 {
        warnings.push(warning("word.too-short", "Short words give more false alarms.", vec![("syllables", (vowels as f64).into()), ("phonemes", (phonemes[0].ids.len() as f64).into())]));
    }
    Ok(Word { text: text.to_string(), lang: langs.to_vec(), phonemes, thresholds: default_thresholds(langs), calibrated: false, chain: chain.unwrap_or("raw").to_string(), warnings })
}

// Spot's files: Cue's (its `speech` plan: audio in, a frame and the speech head out), Spot's bottom (that frame in, the frame the tops read out) and one top per language (log-posteriors out)
#[derive(Clone)]
pub struct SpotModels {
    pub cue: Arc<Model>,
    pub bottom: Arc<Model>,
    pub tops: Vec<(String, Arc<Model>)>,
}

impl SpotModels {
    pub fn new(cue: &Arc<Model>, bottom: &Arc<Model>) -> SpotModels {
        SpotModels { cue: cue.clone(), bottom: bottom.clone(), tops: Vec::new() }
    }

    // a language's top, its language read from the file; a second top of the same language replaces the first
    pub fn add(&mut self, top: &Arc<Model>) -> Result<String, Error> {
        let lang = top.data("lang").and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.lines().next()).map(str::trim).filter(|s| !s.is_empty()).ok_or(Error::Model("a Spot top names its language"))?.to_string();
        self.tops.retain(|(l, _)| *l != lang);
        self.tops.push((lang.clone(), top.clone()));
        Ok(lang)
    }

    pub fn langs(&self) -> Vec<String> {
        self.tops.iter().map(|(l, _)| l.clone()).collect()
    }

    // the tops of these languages only (the first top when none is named): a top no word reads costs a run every 30 ms
    pub fn only(&self, langs: &[String]) -> Result<SpotModels, Error> {
        let missing: Vec<&str> = langs.iter().filter(|l| !self.tops.iter().any(|(k, _)| k == *l)).map(String::as_str).collect();
        if !missing.is_empty() || self.tops.is_empty() {
            let what = if missing.is_empty() { "any language".to_string() } else { missing.join(", ") };
            return Err(Error::Alkove("models.missing", format!("Spot has no top for {what}: load it with the words' languages.")));
        }
        let tops = if langs.is_empty() { self.tops[..1].to_vec() } else { self.tops.iter().filter(|(k, _)| langs.contains(k)).cloned().collect() };
        Ok(SpotModels { cue: self.cue.clone(), bottom: self.bottom.clone(), tops })
    }
}

// one step's log-posteriors, each from its language's top
pub type Frames<'a> = [(&'a str, &'a [f32])];

// where a variant is searched: its language's top, else the word's first language's, else the first top
fn frame_of<'a>(frames: &'a Frames<'a>, lang: &str, word: &[String]) -> Option<&'a [f32]> {
    let find = |l: &str| frames.iter().find(|(k, _)| *k == l).map(|(_, f)| *f);
    find(lang).or_else(|| word.first().and_then(|l| find(l))).or_else(|| frames.first().map(|(_, f)| *f))
}

// the languages a word's variants are searched in, as `frame_of` picks them
pub fn langs_of(words: &[Word]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words {
        for v in &w.phonemes {
            let l = if v.lang.is_empty() { w.lang.first().cloned().unwrap_or_default() } else { v.lang.clone() };
            if !l.is_empty() && !out.contains(&l) {
                out.push(l);
            }
        }
    }
    out
}

// phoneme log-posteriors every 30 ms (`LAG_STEPS` late) per language, and the speech head (`SPEECH_LAG_STEPS` late)
pub struct Spot {
    front: Session,
    bottom: Session,
    tops: Vec<(String, Session)>,
    chunker: Chunker,
    chunk: Vec<f32>,
    steps: usize,
    gate: bool,
    on: bool,
    last_speech: i64,
    ring: std::collections::VecDeque<Vec<f32>>,
    blank: Vec<f32>,
}

impl Spot {
    pub fn new(models: &SpotModels) -> Result<Spot, Error> {
        let front = plan(&models.cue, "speech", "spot: Cue's file, with its speech plan")?;
        stream_io(&front, "audio", CHUNK, "frame", HIDDEN)?;
        stream_io(&front, "audio", CHUNK, "speech", 1)?;
        let bottom = Session::new(models.bottom.clone())?;
        stream_io(&bottom, "frame", HIDDEN, "h", HIDDEN)?;
        let mut tops = Vec::new();
        for (lang, m) in &models.tops {
            let top = Session::new(m.clone())?;
            stream_io(&top, "h", HIDDEN, "logp", CLASSES)?;
            tops.push((lang.clone(), top));
        }
        let mut blank = vec![-30.0; CLASSES];
        blank[0] = 0.0;
        Ok(Spot { front, bottom, tops, chunker: Chunker::new(CHUNK), chunk: vec![0.0; CHUNK], steps: 0, gate: true, on: false, last_speech: i64::MIN / 2, ring: Default::default(), blank })
    }

    // the tops always on, for the tests that compare the frames
    pub fn set_gate(&mut self, on: bool) {
        self.gate = on;
    }

    pub fn langs(&self) -> Vec<String> {
        self.tops.iter().map(|(l, _)| l.clone()).collect()
    }

    // each frame: its step, each top's log-posteriors (a certain blank while the tops sleep), the speech head once it has caught up
    pub fn push(&mut self, pcm: &[f32], mut on_frame: impl FnMut(usize, &Frames, Option<f32>)) {
        let mut at = 0;
        while let Some(c) = self.chunker.next(pcm, &mut at) {
            self.chunk.copy_from_slice(c);
            self.front.input_mut("audio").expect("checked").copy_from_slice(&self.chunk);
            self.front.run();
            self.bottom.input_mut("frame").expect("checked").copy_from_slice(self.front.output("frame").expect("checked"));
            self.bottom.run();
            let s = self.steps;
            self.steps += 1;
            let speech = (s >= SPEECH_LAG_STEPS).then(|| self.front.output("speech").expect("checked")[0]);
            if speech.is_some_and(|p| p >= GATE_LEVEL) {
                self.last_speech = (s - SPEECH_LAG_STEPS) as i64;
            }
            let on = !self.gate || self.last_speech >= s as i64 - LAG_STEPS - GATE_HANG;
            let h = self.bottom.output("h").expect("checked");
            if on {
                for (_, top) in &mut self.tops {
                    if !self.on {
                        for old in &self.ring {
                            top.input_mut("h").expect("checked").copy_from_slice(old);
                            top.run();
                        }
                    }
                    top.input_mut("h").expect("checked").copy_from_slice(h);
                    top.run();
                }
            }
            self.on = on;
            let mut keep = if self.ring.len() == GATE_REPLAY { self.ring.pop_front().expect("full") } else { vec![0.0; HIDDEN] };
            keep.copy_from_slice(h);
            self.ring.push_back(keep);
            let frames: Vec<(&str, &[f32])> = self.tops.iter().map(|(l, t)| (l.as_str(), if on { t.output("logp").expect("checked") } else { &self.blank[..] })).collect();
            on_frame(s, &frames, speech);
        }
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    Pause,
    Anywhere,
    Both,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WakeEvent {
    pub word: String,
    pub score: f64,
    pub threshold: f64,
    // after a pause, else anywhere
    pub pause: bool,
    pub start: f64,
    pub end: f64,
}

struct Listening {
    word: Word,
    searches: Vec<Search>,
    until: i64,
    last: f64,
}

// the words searched in Spot's frames, after a pause or anywhere; times in seconds on the clock of Spot's input
pub struct Spotter {
    list: Vec<Listening>,
    pause: Pause,
    context: Context,
    t: i64,
}

impl Spotter {
    pub fn new(words: Vec<Word>, context: Context) -> Spotter {
        let mut s = Spotter { list: Vec::new(), pause: Pause::new(PAUSE_WAIT, PAUSE_GUARD, PAUSE_LEVEL), context, t: 0 };
        s.set_words(words);
        s
    }

    // other words from the next frame, on the same clock and pause
    pub fn set(&mut self, words: Vec<Word>, context: Context) {
        self.context = context;
        self.set_words(words);
    }

    pub fn set_words(&mut self, words: Vec<Word>) {
        self.list = words
            .into_iter()
            .map(|word| {
                let searches = word.phonemes.iter().map(|v| Search::new(&v.ids, &v.lang, FRAME)).collect();
                Listening { word, searches, until: 0, last: NEG }
            })
            .collect();
    }

    // each word's best score on the last frame, as the web SDK's `spotter.scores`
    pub fn scores(&self) -> impl Iterator<Item = (&str, f64)> {
        self.list.iter().map(|w| (w.word.text.as_str(), w.last))
    }

    pub fn frame(&mut self, frames: &Frames, speech: Option<f32>, mut on_wake: impl FnMut(WakeEvent)) {
        let t = self.t;
        self.t += 1;
        if let Some(p) = speech {
            self.pause.push(p as f64);
        }
        for w in &mut self.list {
            let mut best: Option<WakeEvent> = None;
            let mut shown = NEG;
            for (s, v) in w.searches.iter_mut().zip(&w.word.phonemes) {
                let Some(logp) = frame_of(frames, &v.lang, &w.word.lang) else { continue };
                let r = s.step(logp, t);
                if r.score <= NEG / 2.0 {
                    continue;
                }
                let quiet = self.context != Context::Anywhere && self.pause.after(r.start - LAG_STEPS);
                if self.context == Context::Pause && !quiet {
                    continue;
                }
                let threshold = if quiet { w.word.thresholds.pause } else { w.word.thresholds.anywhere };
                shown = js::max(shown, r.score);
                if r.score >= threshold && best.as_ref().is_none_or(|b| r.score - threshold > b.score - b.threshold) {
                    let start = js::max(0.0, (r.start - LAG_STEPS) as f64 * FRAME);
                    best = Some(WakeEvent { word: w.word.text.clone(), score: r.score, threshold, pause: quiet, start, end: (t - LAG_STEPS + 1) as f64 * FRAME });
                }
            }
            w.last = shown;
            if let Some(b) = best {
                if t >= w.until {
                    on_wake(b);
                    for s in &mut w.searches {
                        s.reset();
                    }
                    w.until = t + js::round(REFRACTORY_S / FRAME) as i64;
                }
            }
        }
    }

    pub fn reset(&mut self) {
        self.t = 0;
        self.pause.reset();
        for w in &mut self.list {
            for s in &mut w.searches {
                s.reset();
            }
            w.until = 0;
        }
    }
}

// one of Spot's frames as a listener reports it: its step, the speech head (None until it caught up), each word's score, the wakes it gave
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub step: usize,
    pub speech: Option<f32>,
    pub scores: Vec<f64>,
    pub wakes: Vec<WakeEvent>,
}

// Spot and the words it listens for, on 16 kHz audio of any block size
pub struct Listener {
    spot: Spot,
    pub spotter: Spotter,
}

impl Listener {
    // Spot with the tops the words are searched in
    pub fn new(models: &SpotModels, words: Vec<Word>, context: Context) -> Result<Listener, Error> {
        Ok(Listener { spot: Spot::new(&models.only(&langs_of(&words))?)?, spotter: Spotter::new(words, context) })
    }

    // whether these words are searched in tops this Spot runs, so the spotter can take them as they come
    pub fn covers(&self, words: &[Word]) -> bool {
        let have = self.spot.langs();
        langs_of(words).iter().all(|l| have.contains(l))
    }

    // other words from the next frame; models.missing, words unchanged, when one is in a language this Spot runs no top for
    pub fn set(&mut self, words: Vec<Word>, context: Context) -> Result<(), Error> {
        if !self.covers(&words) {
            let have = self.spot.langs();
            let missing: Vec<String> = langs_of(&words).into_iter().filter(|l| !have.contains(l)).collect();
            return Err(Error::Alkove("models.missing", format!("This listener runs no Spot top for {}: start it again with the words.", missing.join(", "))));
        }
        self.spotter.set(words, context);
        Ok(())
    }

    pub fn push(&mut self, pcm: &[f32], mut each: impl FnMut(Heard)) {
        let spotter = &mut self.spotter;
        self.spot.push(pcm, |step, frames, speech| {
            let mut wakes = Vec::new();
            spotter.frame(frames, speech, |w| wakes.push(w));
            each(Heard { step, speech, scores: spotter.scores().map(|(_, s)| s).collect(), wakes });
        });
    }
}

impl WakeEvent {
    pub fn to_value(&self) -> Value {
        obj([
            ("word", self.word.as_str().into()),
            ("score", self.score.into()),
            ("threshold", self.threshold.into()),
            ("context", (if self.pause { "pause" } else { "anywhere" }).into()),
            ("start", self.start.into()),
            ("end", self.end.into()),
        ])
    }
}

pub fn context_of(s: &str) -> Context {
    match s {
        "pause" => Context::Pause,
        "both" => Context::Both,
        _ => Context::Anywhere,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(phonemes: Vec<Value>) -> Value {
        obj([
            ("alkove", "word".into()),
            ("spot", SPOT_ID.into()),
            ("text", "hey".into()),
            ("lang", Value::Arr(vec!["en".into()])),
            ("phonemes", Value::Arr(phonemes)),
            ("thresholds", obj([("anywhere", 1.0.into()), ("pause", 1.0.into())])),
            ("calibrated", false.into()),
            ("chain", "raw".into()),
        ])
    }

    // ALKOVE_SPOT_DIR: alkove-cue-1.alk, alkove-spot-1.alk and alkove-spot-1-fr.alk; without it, nothing to check
    #[test]
    fn a_top_woken_gives_the_frames_it_would_have_given() {
        let Ok(dir) = std::env::var("ALKOVE_SPOT_DIR") else { return };
        let load = |f: &str| Arc::new(Model::load(&std::fs::read(format!("{dir}/{f}")).unwrap()).unwrap());
        let mut models = SpotModels::new(&load("alkove-cue-1.alk"), &load("alkove-spot-1.alk"));
        models.add(&load("alkove-spot-1-fr.alk")).unwrap();
        let wav = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/alkove/test/fixtures/speech.wav")).unwrap();
        let pcm: Vec<f32> = wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let audio: Vec<f32> = [vec![0.0; 48000], pcm.clone(), vec![0.0; 48000], pcm].concat();
        let run = |gate: bool| {
            let mut spot = Spot::new(&models).unwrap();
            spot.set_gate(gate);
            let mut out = Vec::new();
            spot.push(&audio, |_, f, _| out.push(f[0].1.to_vec()));
            out
        };
        let (always, gated) = (run(false), run(true));
        let blank = |x: &[f32]| x[0] == 0.0 && x[1..].iter().all(|&v| v == -30.0);
        let on = gated.iter().filter(|x| !blank(x)).count();
        assert!(on > 0 && on < gated.len(), "{on} of {}", gated.len());
        for (k, (a, g)) in always.iter().zip(&gated).enumerate() {
            assert!(blank(g) || a == g, "frame {k}");
        }
    }

    #[test]
    fn a_word_needs_a_phoneme_this_spot_reads() {
        let variant = |ipa: &str| obj([("ipa", ipa.into()), ("lang", "en".into()), ("p", 1.0.into())]);
        assert!(Word::from_value(&word(vec![variant("heɪ")])).is_ok_and(|w| w.is_some()));
        assert!(Word::from_value(&word(vec![])).is_err());
        assert!(Word::from_value(&word(vec![variant("☃")])).is_err());
    }
}
