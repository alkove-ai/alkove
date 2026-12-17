pub mod align;
pub mod commands;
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
const UNCALIBRATED: [(&str, f64); 11] =
    [("fr", -1.12), ("en", -1.2), ("es", -1.07), ("it", -0.98), ("pt", -1.32), ("ca", -1.06), ("ro", -1.12), ("de", -1.12), ("nl", -1.47), ("pl", -1.34), ("sv", -1.12)];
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
const WARM: usize = 33;
// the steps an utterance keeps for the commands and the language: 12 s
const KEEP_STEPS: usize = 400;
// an utterance ends this many frames after the speech head last heard someone: a pause inside a command stays in it
pub const UTTERANCE_HANG: i64 = 27;
const ENDED_MAX: usize = 16;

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
    // the language head on the bottom's frame and speech head: it runs when two languages or more are loaded, and chooses among them
    pub lang: Option<Arc<Model>>,
    // every language loaded, with a top or for the language head alone (`add_langs`); the tops `only` keeps or not
    pub loaded: Vec<String>,
}

impl SpotModels {
    pub fn new(cue: &Arc<Model>, bottom: &Arc<Model>) -> SpotModels {
        SpotModels { cue: cue.clone(), bottom: bottom.clone(), tops: Vec::new(), lang: None, loaded: Vec::new() }
    }

    // the same models without the language head: for what never reads the utterances (enrolling a word, a file's words)
    pub fn without_lang(&self) -> SpotModels {
        SpotModels { lang: None, ..self.clone() }
    }

    pub fn set_lang(&mut self, head: &Arc<Model>) -> Result<(), Error> {
        LangHead::new(head)?;
        self.lang = Some(head.clone());
        Ok(())
    }

    // a language's top, its language read from the file; a second top of the same language replaces the first
    pub fn add(&mut self, top: &Arc<Model>) -> Result<String, Error> {
        let lang = top
            .data("lang")
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| s.lines().next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(Error::Model("a Spot top names its language"))?
            .to_string();
        self.tops.retain(|(l, _)| *l != lang);
        self.tops.push((lang.clone(), top.clone()));
        if !self.loaded.contains(&lang) {
            self.loaded.push(lang.clone());
        }
        Ok(lang)
    }

    pub fn langs(&self) -> Vec<String> {
        self.tops.iter().map(|(l, _)| l.clone()).collect()
    }

    // languages the language head chooses among with no top: an app that wants each utterance's language only
    pub fn add_langs(&mut self, langs: &[String]) -> Result<(), Error> {
        if let Some(l) = langs.iter().find(|l| !crate::lex::LANGS.contains(&l.as_str())) {
            return Err(Error::Type(format!("Spot has no language {l}: one of {}", crate::lex::LANGS.join(", "))));
        }
        for l in langs {
            if !self.loaded.contains(l) {
                self.loaded.push(l.clone());
            }
        }
        Ok(())
    }

    // whether the language head runs: it is loaded, with two languages or more
    pub fn hears_langs(&self) -> bool {
        self.lang.is_some() && self.loaded.len() > 1
    }

    // the tops of these languages only; none named, no top when the language head runs alone, else the first: a top no word reads costs a run every 30 ms
    pub fn only(&self, langs: &[String]) -> Result<SpotModels, Error> {
        let missing: Vec<&str> = langs.iter().filter(|l| !self.tops.iter().any(|(k, _)| k == *l)).map(String::as_str).collect();
        let alone = langs.is_empty() && self.hears_langs();
        if !missing.is_empty() || (self.tops.is_empty() && !alone) {
            let what = if missing.is_empty() { "any language".to_string() } else { missing.join(", ") };
            return Err(Error::Alkove("models.missing", format!("Spot has no top for {what}: load it with the words' languages.")));
        }
        let tops = match (langs.is_empty(), alone) {
            (_, true) => Vec::new(),
            (true, false) => self.tops[..1].to_vec(),
            _ => self.tops.iter().filter(|(k, _)| langs.contains(k)).cloned().collect(),
        };
        Ok(SpotModels { cue: self.cue.clone(), bottom: self.bottom.clone(), tops, lang: self.lang.clone(), loaded: self.loaded.clone() })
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

// the language head: each frame of an utterance pooled into the probability of each of its languages
struct LangHead {
    session: Session,
    langs: Vec<String>,
    // the loaded languages it chooses among
    among: Vec<String>,
}

impl LangHead {
    fn new(model: &Arc<Model>) -> Result<LangHead, Error> {
        let mut session = Session::new(model.clone())?;
        let langs: Vec<String> = model.data("langs").and_then(|b| std::str::from_utf8(b).ok()).map(|s| s.split_whitespace().map(String::from).collect()).unwrap_or_default();
        let sizes = (session.input_mut("h").map(|x| x.len()), session.input_mut("speech").map(|x| x.len()), session.output("lang").map(<[f32]>::len));
        if langs.is_empty() || sizes != (Some(HIDDEN), Some(1), Some(langs.len())) {
            return Err(Error::Model("the language head names its languages, one probability each, and reads the speech head"));
        }
        Ok(LangHead { session, langs, among: Vec::new() })
    }

    fn step(&mut self, h: &[f32], speech: f32) {
        self.session.input_mut("h").expect("checked").copy_from_slice(h);
        self.session.input_mut("speech").expect("checked")[0] = speech;
        self.session.run();
    }
}

// a step kept for the commands and the language: the speech head's raw output, each top's log-posteriors
struct Kept {
    step: usize,
    speech: f32,
    logp: Vec<Vec<f32>>,
}

// what Spot heard from 0.7 s before someone spoke to 0.8 s after: each top's frames with the speech head on the same frames, and the language head's probabilities over the loaded languages
#[derive(Debug, Clone, PartialEq)]
pub struct Utterance {
    pub from: usize,
    pub to: usize,
    pub frames: Vec<(String, Vec<Vec<f32>>)>,
    pub speech: Vec<f32>,
    pub langs: Vec<(String, f64)>,
}

impl Utterance {
    // the likeliest of the loaded languages, and its probability among them
    pub fn lang(&self) -> Option<(&str, f64)> {
        let total: f64 = self.langs.iter().map(|(_, p)| p).sum();
        let (l, p) = self.langs.iter().fold(None::<&(String, f64)>, |a, x| if a.is_none_or(|b| x.1 > b.1) { Some(x) } else { a })?;
        Some((l.as_str(), if total > 0.0 { p / total } else { 0.0 }))
    }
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
    keep: bool,
    kept: std::collections::VecDeque<Kept>,
    awake: bool,
    from: usize,
    last_raw: f32,
    lang: Option<LangHead>,
    ended: Vec<Utterance>,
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
        let lang = match &models.lang {
            Some(m) if models.loaded.len() > 1 => Some(LangHead { among: models.loaded.clone(), ..LangHead::new(m)? }),
            _ => None,
        };
        Ok(Spot {
            front,
            bottom,
            tops,
            chunker: Chunker::new(CHUNK),
            chunk: vec![0.0; CHUNK],
            steps: 0,
            gate: true,
            on: false,
            last_speech: i64::MIN / 2,
            ring: Default::default(),
            blank,
            keep: false,
            kept: Default::default(),
            awake: false,
            from: 0,
            last_raw: 0.0,
            lang,
            ended: Vec::new(),
        })
    }

    // a second of silence before the first sound: from nothing, the speech head takes seconds to hear a voice already talking
    pub fn warm(&mut self) {
        if self.steps > 0 {
            return;
        }
        for _ in 0..WARM {
            self.front.input_mut("audio").expect("checked").fill(0.0);
            self.front.run();
            self.bottom.input_mut("frame").expect("checked").copy_from_slice(self.front.output("frame").expect("checked"));
            self.bottom.run();
            for (_, top) in &mut self.tops {
                top.input_mut("h").expect("checked").copy_from_slice(self.bottom.output("h").expect("checked"));
                top.run();
            }
        }
    }

    // keep each utterance's frames for the commands, and tell when it ends; on by itself while the language head runs
    pub fn set_keep(&mut self, on: bool) {
        self.keep = on;
    }

    fn keeping(&self) -> bool {
        self.keep || self.lang.is_some()
    }

    // the utterances that ended since the last call
    pub fn take_utterances(&mut self) -> Vec<Utterance> {
        std::mem::take(&mut self.ended)
    }

    fn utterance(&self, to: usize) -> Utterance {
        let first = self.kept.front().map_or(to, |k| k.step);
        let from = self.from.max(first);
        let at = |step: usize| self.kept.get(step - first);
        // frame f: the tops' frame of step f + LAG_STEPS, the speech head's raw output of step f, as the commands were measured
        let last = (to as i64 - LAG_STEPS).max(from as i64) as usize;
        let speech: Vec<f32> = (from..last).map(|f| at(f).map_or(0.0, |k| k.speech)).collect();
        let frames =
            self.tops.iter().enumerate().map(|(i, (l, _))| (l.clone(), (from..last).map(|f| at(f + LAG_STEPS as usize).map_or_else(|| self.blank.clone(), |k| k.logp[i].clone())).collect())).collect();
        let langs = self.lang.as_ref().map_or_else(Vec::new, |h| {
            let p = h.session.output("lang").expect("checked");
            h.among.iter().filter_map(|l| h.langs.iter().position(|x| x == l).map(|i| (l.clone(), p[i] as f64))).collect()
        });
        Utterance { from, to, frames, speech, langs }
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
            let awake = self.last_speech >= s as i64 - LAG_STEPS - UTTERANCE_HANG;
            let on = !self.gate || self.last_speech >= s as i64 - LAG_STEPS - GATE_HANG;
            let raw = self.front.output("speech").expect("checked")[0];
            let keeping = self.keeping();
            if keeping && awake && !self.awake {
                self.from = s.saturating_sub(self.ring.len());
                if let Some(head) = &mut self.lang {
                    head.session.clear_state();
                    // the bottom's frame of step k pairs with the speech head of step k - 1, as the head was measured
                    let first = self.kept.front().map_or(s, |k| k.step);
                    for (j, old) in self.ring.iter().enumerate() {
                        let k = s - self.ring.len() + j;
                        let sp = if k > first { self.kept.get(k - 1 - first).map_or(0.0, |x| x.speech) } else { 0.0 };
                        head.step(old, sp);
                    }
                }
            }
            let h = self.bottom.output("h").expect("checked");
            if on {
                let first = self.kept.front().map_or(s, |k| k.step);
                for (i, (_, top)) in self.tops.iter_mut().enumerate() {
                    if !self.on {
                        for (j, old) in self.ring.iter().enumerate() {
                            top.input_mut("h").expect("checked").copy_from_slice(old);
                            top.run();
                            // the replayed frames are kept as they come back: the start of the utterance
                            let k = s - self.ring.len() + j;
                            if keeping && k >= first {
                                if let Some(kept) = self.kept.get_mut(k - first) {
                                    kept.logp[i].copy_from_slice(top.output("logp").expect("checked"));
                                }
                            }
                        }
                    }
                    top.input_mut("h").expect("checked").copy_from_slice(h);
                    top.run();
                }
            }
            if let (Some(head), true) = (&mut self.lang, awake) {
                head.step(h, self.last_raw);
            }
            self.last_raw = raw;
            self.on = on;
            let mut keep = if self.ring.len() == GATE_REPLAY { self.ring.pop_front().expect("full") } else { vec![0.0; HIDDEN] };
            keep.copy_from_slice(h);
            self.ring.push_back(keep);
            if keeping {
                let mut k = if self.kept.len() == KEEP_STEPS { self.kept.pop_front().expect("full") } else { Kept { step: 0, speech: 0.0, logp: vec![vec![0.0; CLASSES]; self.tops.len()] } };
                k.step = s;
                k.speech = raw;
                for (i, (_, t)) in self.tops.iter().enumerate() {
                    k.logp[i].copy_from_slice(if on { t.output("logp").expect("checked") } else { &self.blank[..] });
                }
                self.kept.push_back(k);
                if self.awake && !awake {
                    let u = self.utterance(s + 1);
                    // a listener whose events nobody reads keeps the last ones only
                    if self.ended.len() == ENDED_MAX {
                        self.ended.remove(0);
                    }
                    self.ended.push(u);
                }
            }
            self.awake = awake;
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

pub(crate) struct Listening {
    pub(crate) word: Word,
    searches: Vec<Search>,
    until: i64,
    last: f64,
}

// the words searched in Spot's frames, after a pause or anywhere; times in seconds on the clock of Spot's input
pub struct Spotter {
    pub(crate) list: Vec<Listening>,
    pause: Pause,
    pub(crate) context: Context,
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
    commands: Vec<commands::Commands>,
    aligner: Option<align::Aligner>,
    said: Vec<align::Said>,
}

impl Listener {
    // Spot with the tops the words are searched in
    pub fn new(models: &SpotModels, words: Vec<Word>, context: Context) -> Result<Listener, Error> {
        Listener::with_langs(models, words, context, &[])
    }

    // and the tops of these languages too: the commands'
    pub fn with_langs(models: &SpotModels, words: Vec<Word>, context: Context, langs: &[String]) -> Result<Listener, Error> {
        let mut need = langs_of(&words);
        need.extend(langs.iter().filter(|l| !need.contains(l)).cloned().collect::<Vec<_>>());
        Ok(Listener { spot: Spot::new(&models.only(&need)?)?, spotter: Spotter::new(words, context), commands: Vec::new(), aligner: None, said: Vec::new() })
    }

    // whether the language head runs on this Spot
    pub fn hears_langs(&self) -> bool {
        self.spot.lang.is_some()
    }

    // whether this Spot runs the tops of these languages
    pub fn runs(&self, langs: &[String]) -> bool {
        let have = self.spot.langs();
        langs.iter().all(|l| have.contains(l))
    }

    pub fn words(&self) -> Vec<Word> {
        self.spotter.list.iter().map(|w| w.word.clone()).collect()
    }

    pub fn context(&self) -> Context {
        self.spotter.context
    }

    // keep each utterance for the commands
    pub fn set_keep(&mut self, on: bool) {
        self.spot.set_keep(on);
    }

    pub fn take_utterances(&mut self) -> Vec<Utterance> {
        self.spot.take_utterances()
    }

    // commands compiled per language, decoded at the end of each utterance; models.missing when this Spot runs no top for one of their languages
    pub fn set_commands(&mut self, list: Vec<commands::Commands>) -> Result<(), Error> {
        let langs: Vec<String> = list.iter().map(|c| c.lang.clone()).collect();
        if !self.runs(&langs) {
            return Err(Error::Alkove("models.missing", format!("This listener runs no Spot top for {}: start it again with the commands' languages.", langs.join(", "))));
        }
        self.spot.set_keep(!list.is_empty());
        self.commands = list;
        Ok(())
    }

    // the transcript the voice is aligned on from the next frame, or none; models.missing when this Spot runs no top for its language
    pub fn set_transcript(&mut self, text: Option<align::Transcript>) -> Result<(), Error> {
        if let Some(t) = text.as_ref().filter(|t| !self.runs(std::slice::from_ref(&t.lang))) {
            return Err(Error::Alkove("models.missing", format!("This listener runs no Spot top for {}: start it again with the transcript's language.", t.lang)));
        }
        if text.is_some() {
            self.spot.warm();
        }
        self.aligner = text.map(|t| align::Aligner::new(t, self.spot.steps));
        Ok(())
    }

    // the transcript's words said since the last call, on Spot's clock
    pub fn take_said(&mut self) -> Vec<align::Said> {
        std::mem::take(&mut self.said)
    }

    // the transcript's word being said: its index and text
    pub fn reading(&self) -> Option<(usize, &str)> {
        self.aligner.as_ref()?.reading()
    }

    // the language and command events of the utterances that ended since the last call, on Spot's clock
    pub fn events(&mut self) -> Vec<Value> {
        self.spot.take_utterances().iter().flat_map(|u| commands::utterance_events(u, &self.commands, 0.0)).collect()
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
        let (spotter, aligner, said) = (&mut self.spotter, &mut self.aligner, &mut self.said);
        self.spot.push(pcm, |step, frames, speech| {
            if let Some(a) = aligner {
                if let Some((_, logp)) = frames.iter().find(|(l, _)| *l == a.lang()) {
                    a.step(logp, |w| said.push(w));
                }
            }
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
        let pcm: Vec<f32> = wav[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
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
