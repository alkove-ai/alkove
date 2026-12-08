//! The core for Node: the npm package's calls run here when the addon for the platform is installed, on its wasm otherwise.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use alkove_core::learner::Learner as CoreLearner;
use alkove_core::lex::Lex as CoreLex;
use alkove_core::spot::SpotModels;
use alkove_core::timbre::Timbre as CoreTimbre;
use alkove_core::value::obj;
use alkove_core::{Error, Models, ProcessOptions, Processor as CoreProcessor, Value};
use alkove_native as native;
use napi::bindgen_prelude::Uint8Array;
use napi_derive::napi;

// the error in the message, as the wasm gives it: { kind, code, message }
fn fail(e: Error) -> napi::Error {
    let kind = match e {
        Error::Type(_) => "TypeError",
        Error::Range(_) => "RangeError",
        Error::Alkove(..) => "AlkoveError",
        _ => "Error",
    };
    let code = if let Error::Alkove(c, _) = &e { Value::from(*c) } else { Value::Null };
    napi::Error::from_reason(native::json::stringify(&obj([("kind", kind.into()), ("code", code), ("message", e.to_string().into())])))
}

// panics unwind only in the `node` profile: under `release` they end the process
fn run<T>(f: impl FnOnce() -> Result<T, Error>) -> napi::Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r.map_err(fail),
        Err(p) => {
            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            Err(fail(Error::Type(format!("alkove: {why}"))))
        }
    }
}

fn input(b: &[u8]) -> Result<Value, Error> {
    Value::decode(b)
}

// napi throws only for a return type spelled `napi::Result`: behind an alias it returns the error as a value
fn out(f: impl FnOnce() -> Result<Value, Error>) -> napi::Result<Uint8Array> {
    let mut b = Vec::new();
    run(f)?.encode(&mut b);
    Ok(b.into())
}

#[napi]
pub fn info() -> napi::Result<Uint8Array> {
    out(|| Ok(native::info()))
}

#[napi]
pub struct Model(Arc<alkove_engine::Model>);

#[napi]
impl Model {
    #[napi(constructor)]
    pub fn new(bytes: &[u8]) -> napi::Result<Self> {
        run(|| native::load(bytes).map(|m| Model(Arc::new(m))))
    }
}

fn shared(m: Option<&Model>) -> Option<Arc<alkove_engine::Model>> {
    m.map(|m| m.0.clone())
}

#[napi]
pub struct Timbre(CoreTimbre);

#[napi]
impl Timbre {
    #[napi(constructor)]
    pub fn new(model: &Model) -> napi::Result<Self> {
        run(|| CoreTimbre::new(&model.0).map(Timbre))
    }

    // { source } → the print
    #[napi]
    pub fn embed(&mut self, pcm: &[f32], v: &[u8]) -> napi::Result<Uint8Array> {
        out(|| input(v).and_then(|v| native::timbre_embed(&mut self.0, pcm, &v)))
    }
}

#[napi]
pub struct Learner(CoreLearner);

#[napi]
impl Learner {
    // { source, start: print | null }
    #[napi(constructor)]
    pub fn new(v: &[u8]) -> napi::Result<Self> {
        run(|| input(v).and_then(|v| native::learner(&v)).map(Learner))
    }

    #[napi]
    pub fn offer(&mut self, timbre: &mut Timbre, pcm: &[f32]) -> napi::Result<Uint8Array> {
        out(|| native::learner_offer(&mut self.0, &mut timbre.0, pcm))
    }

    #[napi]
    pub fn state(&self) -> napi::Result<Uint8Array> {
        out(|| Ok(native::learner_state(&self.0)))
    }

    #[napi]
    pub fn voiceprint(&self, raw: bool) -> napi::Result<Uint8Array> {
        out(|| Ok(native::learner_voiceprint(&self.0, raw)))
    }

    #[napi]
    pub fn forget(&mut self) {
        self.0.forget();
    }
}

#[napi]
pub struct Lex(CoreLex);

#[napi]
impl Lex {
    #[napi(constructor)]
    pub fn new(model: &Model) -> napi::Result<Self> {
        run(|| CoreLex::new(&model.0).map(Lex))
    }

    // another language's model
    #[napi]
    pub fn add(&mut self, model: &Model) -> napi::Result<()> {
        run(|| native::lex_add(&mut self.0, Some(model.0.clone())))
    }

    // { texts, lang } → [[{ ids, ipa, p }]]
    #[napi]
    pub fn phonemize(&mut self, v: &[u8]) -> napi::Result<Uint8Array> {
        out(|| input(v).and_then(|v| native::phonemize(&mut self.0, &v)))
    }

    // { spec, langs } → one compiled value per language
    #[napi]
    pub fn commands(&mut self, v: &[u8]) -> napi::Result<Uint8Array> {
        out(|| input(v).and_then(|v| native::commands(&mut self.0, &v)))
    }
}

// { text, lang: [..], chain } → { word, warnings }; no Lex for phonemes between slashes
#[napi]
pub fn compile(lex: Option<&mut Lex>, v: &[u8]) -> napi::Result<Uint8Array> {
    out(|| input(v).and_then(|v| native::compile(lex.map(|l| &mut l.0), &v)))
}

// { op: 'verify' | 'identify' | 'merge' | 'read', .. }
#[napi]
pub fn voiceprint(v: &[u8]) -> napi::Result<Uint8Array> {
    out(|| input(v).and_then(|v| native::voiceprint(&v)))
}

// Cue's file and Spot's bottom, a top added per language
#[napi]
pub struct Spot(SpotModels);

#[napi]
impl Spot {
    #[napi(constructor)]
    pub fn new(cue: &Model, bottom: &Model) -> Self {
        Spot(SpotModels::new(&cue.0, &bottom.0))
    }

    // its language
    #[napi]
    pub fn add(&mut self, top: &Model) -> napi::Result<String> {
        run(|| native::spot_add(&mut self.0, Some(top.0.clone())).map(|l| l.str().unwrap_or_default().to_string()))
    }
}

// process() and stream() over blocks: each part's audio first, as float32, then { start, speech, wakes, diag, trace? }
#[napi]
pub struct Processor(Option<CoreProcessor>);

#[napi]
impl Processor {
    #[napi(constructor)]
    pub fn new(focus: Option<&Model>, cue: Option<&Model>, spot: Option<&Spot>, timbre: Option<&Model>, v: &[u8]) -> napi::Result<Self> {
        let models = Models { focus: shared(focus), cue: shared(cue), spot: spot.map(|s| s.0.clone()), timbre: shared(timbre) };
        run(|| input(v).and_then(|v| native::processor(&models, &v)).map(|p| Processor(Some(p))))
    }

    #[napi]
    pub fn push(&mut self, pcm: &[f32]) -> napi::Result<Uint8Array> {
        out(|| self.live().and_then(|p| native::processor_push(p, pcm)))
    }

    #[napi]
    pub fn end(&mut self) -> napi::Result<Uint8Array> {
        out(|| self.live().and_then(native::processor_end))
    }

    #[napi]
    pub fn release(&mut self) {
        self.0 = None;
    }

    fn live(&mut self) -> Result<&mut CoreProcessor, Error> {
        self.0.as_mut().ok_or(Error::Type("used after release".into()))
    }
}

// the print Focus learns from a whole recording at 16 kHz, with process()'s options; null without enough speech
#[napi]
pub fn recording_print(focus: &Model, cue: &Model, timbre: &Model, pcm: &[f32], v: &[u8]) -> napi::Result<Uint8Array> {
    let models = Models { focus: Some(focus.0.clone()), cue: Some(cue.0.clone()), spot: None, timbre: Some(timbre.0.clone()) };
    out(|| input(v).and_then(|v| ProcessOptions::from_value(&v)).and_then(|o| alkove_core::fp::exact(|| alkove_core::recording_print(&models, pcm, &o))).map(|p| p.map_or(Value::Null, Value::Floats)))
}
