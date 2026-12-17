//! The core and the engine for Python: samples cross as little-endian float32 bytes (the stable ABI has no buffer protocol before 3.11), the `alkove` package wraps them in numpy arrays.

use std::sync::Arc;

use alkove_core::spot::align::{FileAligner, Said, Transcript};
use alkove_core::spot::{context_of, langs_of, EnrollOptions, Enroller as CoreEnroller, Listener as CoreListener, Spot, SpotModels as CoreSpotModels, Word, ENROLL};
use alkove_core::turn::{FarClock, InterruptParams, TurnParams, Turns};
use alkove_core::{fp, lex, ChainEvent, ChainOptions, Models, Part, ProcessOptions, SpeechEvent, SpeechParams, Value};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyByteArray, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};

fn floats(b: &[u8]) -> PyResult<Vec<f32>> {
    if !b.len().is_multiple_of(4) {
        return Err(PyValueError::new_err("float32 samples expected"));
    }
    Ok(b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

fn bytes<'py>(py: Python<'py>, x: &[f32]) -> Bound<'py, PyByteArray> {
    PyByteArray::new_with(py, x.len() * 4, |out| {
        for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(x) {
            o.copy_from_slice(&v.to_le_bytes());
        }
        Ok(())
    })
    .expect("allocated")
}

fn error(e: alkove_core::Error) -> PyErr {
    match e {
        alkove_core::Error::Print(_) | alkove_core::Error::Type(_) | alkove_core::Error::Range(_) | alkove_core::Error::Value(_) => PyValueError::new_err(e.to_string()),
        alkove_core::Error::Alkove(code, message) => Python::attach(|py| {
            let made = py.import("alkove.errors").and_then(|m| m.getattr("AlkoveError")).and_then(|c| c.call1((code, message.as_str())));
            match made {
                Ok(err) => PyErr::from_value(err),
                Err(e) => e,
            }
        }),
        _ => PyRuntimeError::new_err(e.to_string()),
    }
}

// the core's values as Python's own: dict, list, str, float, bool, None
fn to_py<'py>(py: Python<'py>, v: &Value) -> PyResult<Bound<'py, PyAny>> {
    Ok(match v {
        Value::Null => py.None().into_bound(py),
        Value::Bool(b) => PyBool::new(py, *b).to_owned().into_any(),
        Value::Num(x) => PyFloat::new(py, *x).into_any(),
        Value::Str(s) => PyString::new(py, s).into_any(),
        Value::Arr(a) => PyList::new(py, a.iter().map(|x| to_py(py, x)).collect::<PyResult<Vec<_>>>()?)?.into_any(),
        Value::Obj(f) => {
            let d = PyDict::new(py);
            for (k, x) in f {
                d.set_item(k, to_py(py, x)?)?;
            }
            d.into_any()
        }
        Value::Bytes(b) => pyo3::types::PyBytes::new(py, b).into_any(),
        Value::Floats(x) => PyList::new(py, x.iter().map(|&v| v as f64))?.into_any(),
    })
}

fn from_py(o: &Bound<'_, PyAny>) -> PyResult<Value> {
    if o.is_none() {
        return Ok(Value::Null);
    }
    if let Ok(b) = o.cast::<PyBool>() {
        return Ok(Value::Bool(b.is_true()));
    }
    if o.is_instance_of::<PyInt>() || o.is_instance_of::<PyFloat>() {
        return Ok(Value::Num(o.extract::<f64>()?));
    }
    if let Ok(s) = o.cast::<PyString>() {
        return Ok(Value::Str(s.extract::<String>()?));
    }
    if let Ok(d) = o.cast::<PyDict>() {
        return d.iter().map(|(k, x)| Ok((k.extract::<String>()?, from_py(&x)?))).collect::<PyResult<Vec<_>>>().map(Value::Obj);
    }
    if o.is_instance_of::<PyList>() || o.is_instance_of::<PyTuple>() {
        return o.try_iter()?.map(|x| from_py(&x?)).collect::<PyResult<Vec<_>>>().map(Value::Arr);
    }
    // numpy arrays and scalars, and anything else that iterates or converts to a number
    if let Ok(x) = o.extract::<f64>() {
        return Ok(Value::Num(x));
    }
    if let Ok(it) = o.try_iter() {
        return it.map(|x| from_py(&x?)).collect::<PyResult<Vec<_>>>().map(Value::Arr);
    }
    Err(PyTypeError::new_err(format!("not a JSON value: {}", o.get_type().name()?)))
}

// four numbers per event, as the wasm gives them: the kind first
fn record(e: &ChainEvent) -> (u8, f64, f64, f64) {
    let b = |x: bool| x as u8 as f64;
    match *e {
        ChainEvent::Speech(SpeechEvent::Start { start }) => (0, start, 0.0, 0.0),
        ChainEvent::Speech(SpeechEvent::End { start, end }) => (1, start, end, 0.0),
        ChainEvent::Idle { asleep, at } => (2, b(asleep), at, 0.0),
        ChainEvent::Print { print, after, why } => (3, b(print), after, why as u8 as f64),
        ChainEvent::Focus { t } => (5, t, 0.0, 0.0),
        ChainEvent::Cue { speech, t, .. } => (6, speech, t, 0.0),
        ChainEvent::Level { voice_db, noise_db, ref_db } => (7, voice_db, noise_db, ref_db),
        ChainEvent::Far { start, end } => (8, start, end, 0.0),
        ChainEvent::Cancel { start } => (9, start, 0.0, 0.0),
        ChainEvent::Mode { focus, separator, threads } => (10, b(focus), b(separator), threads as f64),
        ChainEvent::Whisper { on, start, at } => (11, b(on), start, at),
    }
}

type Records = Vec<(u8, f64, f64, f64)>;

/// A model loaded from its .alk bytes, shared by every stream that runs on it.
#[pyclass(frozen, module = "alkove._alkove")]
struct Model {
    inner: Arc<alkove_engine::Model>,
}

#[pymethods]
impl Model {
    #[new]
    fn new(py: Python<'_>, data: &[u8]) -> PyResult<Self> {
        let data = data.to_vec();
        let m = py.detach(|| alkove_engine::Model::load(&data)).map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(Model { inner: Arc::new(m) })
    }

    #[getter]
    fn name(&self) -> &str {
        &self.inner.name
    }
}

/// Cue's file, Spot's shared bottom and the tops of the languages added to it.
#[pyclass(frozen, module = "alkove._alkove")]
struct SpotModels {
    inner: std::sync::Mutex<CoreSpotModels>,
}

impl SpotModels {
    fn get(&self) -> CoreSpotModels {
        self.inner.lock().expect("unpoisoned").clone()
    }
}

#[pymethods]
impl SpotModels {
    #[new]
    fn new(cue: &Model, bottom: &Model) -> Self {
        SpotModels { inner: std::sync::Mutex::new(CoreSpotModels::new(&cue.inner, &bottom.inner)) }
    }

    // a language's top; its language
    fn add(&self, top: &Model) -> PyResult<String> {
        self.inner.lock().expect("unpoisoned").add(&top.inner).map_err(error)
    }

    #[getter]
    fn langs(&self) -> Vec<String> {
        self.get().langs()
    }

    // the language head: it runs on the bottom when two tops or more do
    fn set_lang(&self, head: &Model) -> PyResult<()> {
        self.inner.lock().expect("unpoisoned").set_lang(&head.inner).map_err(error)
    }

    // languages the language head chooses among without a top
    fn add_langs(&self, langs: Vec<String>) -> PyResult<()> {
        self.inner.lock().expect("unpoisoned").add_langs(&langs).map_err(error)
    }
}

fn speech(s: (f64, f64, f64, f64)) -> SpeechParams {
    SpeechParams { confidence: s.0, exit_confidence: s.1, start_secs: s.2, stop_secs: s.3 }
}

type TurnOptions = (Option<TurnParams>, Option<InterruptParams>);

fn turn_options(turn: Option<&Bound<'_, PyAny>>, interrupt: Option<&Bound<'_, PyAny>>) -> PyResult<TurnOptions> {
    let turn = TurnParams::from_value(turn.map(from_py).transpose()?.as_ref()).map_err(error)?;
    let interrupt = InterruptParams::from_value(interrupt.map(from_py).transpose()?.as_ref()).map_err(error)?;
    Ok((turn, interrupt))
}

// None unless one of them is on
fn turns(turn: Option<&Bound<'_, PyAny>>, interrupt: Option<&Bound<'_, PyAny>>, speech: &SpeechParams, cue: Option<&Model>) -> PyResult<Option<Turns>> {
    let (turn, interrupt) = turn_options(turn, interrupt)?;
    if cue.is_none() && (turn.is_some() || interrupt.is_some()) {
        return Err(error(alkove_core::Error::Missing("cue")));
    }
    Ok((turn.is_some() || interrupt.is_some()).then(|| Turns::new(turn, interrupt, speech)))
}

/// Focus, Cue, the mix with the raw mic, the level and the gate, one hop of 256 samples at a time.
#[pyclass(module = "alkove._alkove")]
struct Chain {
    inner: alkove_core::Chain,
    events: Vec<ChainEvent>,
    turns: Option<Turns>,
    turned: Vec<Value>,
    far: FarClock,
}

#[pymethods]
impl Chain {
    #[new]
    #[pyo3(signature = (focus, cue, gate, normalize, strength, sleep, speech_params, print=None, levels=false, near=None, turn=None, interrupt=None, timbre=None, low_power=None, whispers=false))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        focus: &Model,
        cue: Option<&Model>,
        gate: bool,
        normalize: bool,
        strength: f64,
        sleep: bool,
        speech_params: (f64, f64, f64, f64),
        print: Option<&[u8]>,
        levels: bool,
        near: Option<f64>,
        turn: Option<&Bound<'_, PyAny>>,
        interrupt: Option<&Bound<'_, PyAny>>,
        timbre: Option<&Model>,
        low_power: Option<bool>,
        whispers: bool,
    ) -> PyResult<Self> {
        let opts = ChainOptions { gate, normalize, strength, print: print.map(floats).transpose()?, sample: None, speech: speech(speech_params), sleep, levels, near, low_power, whisper: whispers };
        let turns = turns(turn, interrupt, &opts.speech, cue)?;
        let mut inner = alkove_core::Chain::new(&focus.inner, cue.map(|c| &c.inner), opts).map_err(error)?;
        if let Some(t) = timbre {
            inner.attach_timbre(&t.inner).map_err(error)?;
        }
        Ok(Chain { inner, events: Vec::with_capacity(16), turns, turned: Vec::new(), far: FarClock::default() })
    }

    // the hop out, the events in order, Focus's output for the hop, the turns' and interruptions' events
    #[allow(clippy::type_complexity)]
    fn step<'py>(&mut self, py: Python<'py>, hop: &[u8]) -> PyResult<(Bound<'py, PyByteArray>, Records, Bound<'py, PyByteArray>, Bound<'py, PyAny>)> {
        let hop = floats(hop)?;
        if hop.len() != 256 {
            return Err(PyValueError::new_err("step() takes hops of 256 samples"));
        }
        let far_quiet_ms = self.far.tick(16.0);
        let (inner, events, turns, turned) = (&mut self.inner, &mut self.events, &mut self.turns, &mut self.turned);
        events.clear();
        turned.clear();
        let out = py.detach(|| {
            fp::exact(|| {
                inner.far_end(far_quiet_ms <= 0.0);
                let out = inner.step(&hop, events).to_vec();
                if turns.as_mut().is_some_and(|t| t.hop(events, far_quiet_ms, turned)) {
                    inner.reset_turn();
                }
                out
            })
        });
        let turned = to_py(py, &Value::Arr(std::mem::take(&mut self.turned)))?;
        Ok((bytes(py, &out), self.events.iter().map(record).collect(), bytes(py, self.inner.focus_out()), turned))
    }

    // the far end (the agent's voice) speaks or stops
    fn far_end_active(&mut self, on: bool) {
        self.far.set(on);
    }

    #[pyo3(signature = (print=None))]
    fn set_print(&mut self, print: Option<&[u8]>) -> PyResult<()> {
        let p = print.map(floats).transpose()?;
        self.inner.set_print(p.as_deref()).map_err(error)
    }

    #[pyo3(signature = (sample=None))]
    fn set_sample(&mut self, sample: Option<&[u8]>) -> PyResult<bool> {
        let s = sample.map(floats).transpose()?;
        Ok(self.inner.set_sample(s.as_deref()))
    }

    fn set_strength(&mut self, s: f64) {
        self.inner.set_strength(s);
    }

    fn set_enabled(&mut self, on: bool) {
        self.inner.set_enabled(on);
    }

    fn set_listen(&mut self, on: bool) {
        self.inner.set_listen(on);
    }

    fn hold(&mut self) {
        self.inner.hold();
    }

    fn release(&mut self) {
        self.inner.release();
    }

    #[getter]
    fn speaking(&self) -> bool {
        self.inner.speaking()
    }

    #[getter]
    fn sleeping(&self) -> bool {
        self.inner.sleeping()
    }

    #[getter]
    fn time(&self) -> f64 {
        self.inner.time()
    }

    #[getter]
    fn gain_db(&self) -> f64 {
        self.inner.gain_db()
    }

    #[getter]
    fn input_gain_db(&self) -> f64 {
        self.inner.input_gain_db()
    }

    #[getter]
    fn delay(&self) -> usize {
        self.inner.delay()
    }
}

#[pyclass(module = "alkove._alkove")]
struct CueTurns {
    inner: alkove_core::CueTurns,
}

#[pymethods]
impl CueTurns {
    #[new]
    #[pyo3(signature = (cue, rate, speech_params, turn=None, interrupt=None))]
    fn new(cue: &Model, rate: f64, speech_params: (f64, f64, f64, f64), turn: Option<&Bound<'_, PyAny>>, interrupt: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        let (turn, interrupt) = turn_options(turn, interrupt)?;
        let inner = alkove_core::CueTurns::new(&cue.inner, rate, speech(speech_params), turn, interrupt).map_err(error)?;
        Ok(CueTurns { inner })
    }

    // the phrases, turns and interruptions the samples gave
    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let inner = &mut self.inner;
        let out = py.detach(|| {
            fp::exact(|| {
                let mut out = Vec::new();
                inner.push(&pcm, &mut out);
                out
            })
        });
        to_py(py, &Value::Arr(out))
    }

    fn far_end_active(&mut self, on: bool) {
        self.inner.far_end_active(on);
    }
}

fn models(focus: Option<&Model>, cue: Option<&Model>, spot: Option<&SpotModels>, timbre: Option<&Model>) -> Models {
    Models { focus: focus.map(|m| m.inner.clone()), cue: cue.map(|m| m.inner.clone()), spot: spot.map(SpotModels::get), timbre: timbre.map(|m| m.inner.clone()) }
}

fn options(o: &Bound<'_, PyDict>) -> PyResult<ProcessOptions> {
    ProcessOptions::from_value(&from_py(o.as_any())?).map_err(error)
}

/// The chain on a live stream at any rate: frames in, the processed samples that are ready out, at the same rate.
#[pyclass(module = "alkove._alkove")]
struct Live {
    inner: alkove_core::Live,
    events: Vec<ChainEvent>,
}

#[pymethods]
impl Live {
    #[new]
    #[pyo3(signature = (focus, cue, rate, gate, normalize, strength, sleep, speech_params, print=None, levels=false, near=None, turn=None, interrupt=None, timbre=None, low_power=None, spot=None, whispers=false))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        focus: &Model,
        cue: Option<&Model>,
        rate: f64,
        gate: bool,
        normalize: bool,
        strength: f64,
        sleep: bool,
        speech_params: (f64, f64, f64, f64),
        print: Option<&[u8]>,
        levels: bool,
        near: Option<f64>,
        turn: Option<&Bound<'_, PyAny>>,
        interrupt: Option<&Bound<'_, PyAny>>,
        timbre: Option<&Model>,
        low_power: Option<bool>,
        spot: Option<&SpotModels>,
        whispers: bool,
    ) -> PyResult<Self> {
        let opts = ChainOptions { gate, normalize, strength, print: print.map(floats).transpose()?, sample: None, speech: speech(speech_params), sleep, levels, near, low_power, whisper: whispers };
        let turns = turns(turn, interrupt, &opts.speech, cue)?;
        let mut inner = alkove_core::Live::new(&focus.inner, cue.map(|c| &c.inner), rate, opts).map_err(error)?;
        if let Some(t) = timbre {
            inner.attach_timbre(&t.inner).map_err(error)?;
        }
        inner.set_turns(turns);
        if let Some(s) = spot {
            inner.attach_spot(&s.get()).map_err(error)?;
        }
        Ok(Live { inner, events: Vec::new() })
    }

    // the samples ready, the events in order, then the turns', interruptions' and learned print's events
    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<(Bound<'py, PyByteArray>, Records, Bound<'py, PyAny>)> {
        let pcm = floats(pcm)?;
        let (inner, events) = (&mut self.inner, &mut self.events);
        events.clear();
        let out = py.detach(|| {
            fp::exact(|| {
                let mut out = Vec::with_capacity(pcm.len() + 1024);
                inner.push(&pcm, &mut out, events);
                out
            })
        });
        let mut turned = self.inner.take_turned();
        turned.extend(self.inner.take_learned());
        let turned = to_py(py, &Value::Arr(turned))?;
        Ok((bytes(py, &out), self.events.iter().map(record).collect(), turned))
    }

    // the far end (the agent's voice) speaks or stops
    fn far_end_active(&mut self, on: bool) {
        self.inner.far_end_active(on);
    }

    #[pyo3(signature = (print=None))]
    fn set_print(&mut self, print: Option<&[u8]>) -> PyResult<()> {
        let p = print.map(floats).transpose()?;
        self.inner.set_print(p.as_deref()).map_err(error)
    }

    #[pyo3(signature = (sample=None))]
    fn set_sample(&mut self, sample: Option<&[u8]>) -> PyResult<bool> {
        let s = sample.map(floats).transpose()?;
        Ok(self.inner.chain_mut().set_sample(s.as_deref()))
    }

    fn set_strength(&mut self, s: f64) {
        self.inner.chain_mut().set_strength(s);
    }

    fn set_enabled(&mut self, on: bool) {
        self.inner.chain_mut().set_enabled(on);
    }

    fn set_listen(&mut self, on: bool) {
        self.inner.chain_mut().set_listen(on);
    }

    fn hold(&mut self) {
        self.inner.chain_mut().hold();
    }

    fn release(&mut self) {
        self.inner.chain_mut().release();
    }

    #[getter]
    fn input_gain_db(&self) -> f64 {
        self.inner.chain().input_gain_db()
    }

    #[getter]
    fn speaking(&self) -> bool {
        self.inner.chain().speaking()
    }

    #[getter]
    fn sleeping(&self) -> bool {
        self.inner.chain().sleeping()
    }
}

/// Cue's state machine on speech probabilities, one per frame of `frame_secs`.
#[pyclass(module = "alkove._alkove")]
struct SpeechTracker {
    inner: alkove_core::SpeechTracker,
}

#[pymethods]
impl SpeechTracker {
    #[new]
    fn new(speech_params: (f64, f64, f64, f64), frame_secs: f64) -> Self {
        SpeechTracker { inner: alkove_core::SpeechTracker::new(speech(speech_params), frame_secs) }
    }

    // frame k's probability: None, (0, start, 0) when speech starts, (1, start, end) when it ends
    fn push(&mut self, p: f64, k: i64) -> Option<(u8, f64, f64)> {
        self.inner.push(p, k).map(|e| match e {
            SpeechEvent::Start { start } => (0, start, 0.0),
            SpeechEvent::End { start, end } => (1, start, end),
        })
    }

    fn reset(&mut self) {
        self.inner.reset();
    }

    #[getter]
    fn active(&self) -> bool {
        self.inner.active
    }

    #[getter]
    fn confirmed(&self) -> bool {
        self.inner.confirmed
    }
}

/// Focus, Cue and Spot over audio pushed in blocks of any size, the output aligned with the input.
#[pyclass(module = "alkove._alkove")]
struct Processor {
    inner: alkove_core::Processor,
}

// the part's audio, and the rest as the web SDK gives it
fn part(py: Python<'_>, mut p: Part) -> PyResult<(Bound<'_, PyByteArray>, Bound<'_, PyAny>)> {
    let audio = std::mem::take(&mut p.audio);
    Ok((bytes(py, &audio), to_py(py, &p.to_value())?))
}

#[pymethods]
impl Processor {
    #[new]
    #[pyo3(signature = (focus_model, cue_model, spot_model, options, timbre_model=None))]
    fn new(focus_model: Option<&Model>, cue_model: Option<&Model>, spot_model: Option<&SpotModels>, options: &Bound<'_, PyDict>, timbre_model: Option<&Model>) -> PyResult<Self> {
        let inner = alkove_core::Processor::new(&models(focus_model, cue_model, spot_model, timbre_model), self::options(options)?).map_err(error)?;
        Ok(Processor { inner })
    }

    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<(Bound<'py, PyByteArray>, Bound<'py, PyAny>)> {
        let pcm = floats(pcm)?;
        let inner = &mut self.inner;
        let p = py.detach(|| fp::exact(|| inner.push(&pcm))).map_err(error)?;
        part(py, p)
    }

    fn end<'py>(&mut self, py: Python<'py>) -> PyResult<(Bound<'py, PyByteArray>, Bound<'py, PyAny>)> {
        let inner = &mut self.inner;
        let p = py.detach(|| fp::exact(|| inner.end())).map_err(error)?;
        part(py, p)
    }
}

/// A whole recording at 16 kHz.
#[pyfunction]
#[pyo3(signature = (focus_model, cue_model, spot_model, pcm, options, timbre_model=None))]
fn process<'py>(
    py: Python<'py>,
    focus_model: Option<&Model>,
    cue_model: Option<&Model>,
    spot_model: Option<&SpotModels>,
    pcm: &[u8],
    options: &Bound<'_, PyDict>,
    timbre_model: Option<&Model>,
) -> PyResult<(Bound<'py, PyByteArray>, Bound<'py, PyAny>)> {
    let pcm = floats(pcm)?;
    let opts = self::options(options)?;
    let m = models(focus_model, cue_model, spot_model, timbre_model);
    let p = py.detach(|| fp::exact(|| alkove_core::process(&m, &pcm, opts))).map_err(error)?;
    part(py, p)
}

/// Lex's beam search: text to phonemes, word by word.
#[pyclass(module = "alkove._alkove")]
struct Lex {
    inner: lex::Lex,
}

#[pymethods]
impl Lex {
    #[new]
    fn new(model: &Model) -> PyResult<Self> {
        Ok(Lex { inner: lex::Lex::new(&model.inner).map_err(error)? })
    }

    // another language's Lex
    fn add(&mut self, model: &Model) -> PyResult<()> {
        self.inner.add(&model.inner).map_err(error)
    }

    // each text's pronunciations, the likeliest first: [{ ids, ipa, p }]
    fn phonemize<'py>(&mut self, py: Python<'py>, texts: Vec<String>, lang: &str) -> PyResult<Bound<'py, PyAny>> {
        let inner = &mut self.inner;
        let out = py
            .detach(|| {
                fp::exact(|| {
                    texts
                        .iter()
                        .map(|t| {
                            let ps = inner.phonemize(t, lang, lex::BEAMS, |_, _| true)?;
                            Ok(Value::Arr(
                                ps.iter()
                                    .map(|p| alkove_core::value::obj([("ids", p.ids.iter().map(|&i| i as f64).collect::<Vec<_>>().into()), ("ipa", p.ipa.as_str().into()), ("p", p.p.into())]))
                                    .collect(),
                            ))
                        })
                        .collect::<Result<Vec<_>, alkove_core::Error>>()
                })
            })
            .map_err(error)?;
        to_py(py, &Value::Arr(out))
    }
}

/// A typed word (with Lex) or phonemes between slashes (lex may be None): { word, warnings }.
#[pyfunction]
#[pyo3(signature = (lex, text, lang, chain=None))]
fn compile<'py>(py: Python<'py>, lex: Option<PyRefMut<'_, Lex>>, text: &str, lang: Vec<String>, chain: Option<&str>) -> PyResult<Bound<'py, PyAny>> {
    let mut lex = lex;
    let w = fp::exact(|| alkove_core::spot::compile(text, &lang, chain, lex.as_mut().map(|l| &mut l.inner))).map_err(error)?;
    to_py(py, &alkove_core::value::obj([("word", w.to_value()), ("warnings", Value::Arr(w.warnings))]))
}

/// An app's commands { commands: [{ id, phrases }], lists? }, compiled for each language: [compiled commands].
#[pyfunction]
fn commands<'py>(py: Python<'py>, mut lex: PyRefMut<'_, Lex>, spec: &Bound<'_, PyAny>, langs: Vec<String>) -> PyResult<Bound<'py, PyAny>> {
    let spec = from_py(spec)?;
    let list = alkove_core::spot::commands::compile_spec(&spec, &langs, &mut lex.inner).map_err(error)?;
    to_py(py, &Value::Arr(list.iter().map(|c| c.to_value()).collect()))
}

/// A text as Spot reads it, for `align` and `Aligner`.
#[pyfunction]
fn transcript<'py>(py: Python<'py>, mut lex: PyRefMut<'_, Lex>, text: &str, lang: &str) -> PyResult<Bound<'py, PyAny>> {
    let lex = &mut lex.inner;
    let t = py.detach(|| fp::exact(|| Transcript::compile(text, lang, lex))).map_err(error)?;
    to_py(py, &t.to_value())
}

fn said(ws: &[Said]) -> Value {
    Value::Arr(ws.iter().map(Said::to_value).collect())
}

/// A recording at 16 kHz aligned on its transcript: [{ index, text, start, end }].
#[pyfunction]
fn align<'py>(py: Python<'py>, spot: &SpotModels, pcm: &[u8], transcript: &Bound<'_, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let (models, pcm) = (spot.get(), floats(pcm)?);
    let t = Transcript::from_value(&from_py(transcript)?).map_err(error)?;
    let words = py
        .detach(|| {
            fp::exact(|| {
                let mut a = FileAligner::new(&models, t)?;
                a.push(&pcm);
                Ok(a.end())
            })
        })
        .map_err(error)?;
    to_py(py, &said(&words))
}

/// The voice aligned on a transcript as it comes.
#[pyclass(module = "alkove._alkove")]
struct Aligner {
    inner: CoreListener,
}

#[pymethods]
impl Aligner {
    #[new]
    fn new(spot: &SpotModels, transcript: &Bound<'_, PyAny>) -> PyResult<Self> {
        let t = Transcript::from_value(&from_py(transcript)?).map_err(error)?;
        let mut inner = CoreListener::with_langs(&spot.get(), Vec::new(), context_of("anywhere"), std::slice::from_ref(&t.lang)).map_err(error)?;
        inner.set_transcript(Some(t)).map_err(error)?;
        Ok(Aligner { inner })
    }

    // models.missing when its language is not this aligner's
    fn set_transcript(&mut self, transcript: &Bound<'_, PyAny>) -> PyResult<()> {
        let t = Transcript::from_value(&from_py(transcript)?).map_err(error)?;
        self.inner.set_transcript(Some(t)).map_err(error)
    }

    // [{ index, text, start, end }]
    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let inner = &mut self.inner;
        let words = py.detach(|| {
            fp::exact(|| {
                inner.push(&pcm, |_| {});
                inner.take_said()
            })
        });
        to_py(py, &said(&words))
    }

    // (index, text)
    #[getter]
    fn reading(&self) -> Option<(usize, String)> {
        self.inner.reading().map(|(i, w)| (i, w.to_string()))
    }
}

fn compiled(v: &Value) -> PyResult<Vec<alkove_core::spot::commands::Commands>> {
    v.get("commands").and_then(Value::arr).unwrap_or(&[]).iter().map(alkove_core::spot::commands::Commands::from_value).collect::<Result<Vec<_>, _>>().map_err(error)
}

/// A word's JSON as this version reads it, or None when it was compiled for another Spot.
#[pyfunction]
fn word<'py>(py: Python<'py>, json: &Bound<'_, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    match Word::from_value(&from_py(json)?).map_err(error)? {
        Some(w) => to_py(py, &w.to_value()),
        None => Ok(py.None().into_bound(py)),
    }
}

/// 0 = the same sound; IPA between slashes or not.
#[pyfunction]
fn distance(a: &str, b: &str) -> f64 {
    lex::distance_ipa(a, b)
}

/// Spot's 65 phonemes, in the order of its classes.
#[pyfunction]
fn inventory() -> Vec<String> {
    alkove_core::spot::phones::inventory().phones.iter().map(|p| alkove_core::text::nfc(p)).collect()
}

fn words(v: &Bound<'_, PyDict>) -> PyResult<(Vec<Word>, alkove_core::spot::Context)> {
    let v = from_py(v.as_any())?;
    let ws = v.get("words").and_then(Value::arr).unwrap_or(&[]).iter().map(Word::of).collect::<Result<Vec<_>, _>>().map_err(error)?;
    Ok((ws, context_of(v.get("context").and_then(Value::str).unwrap_or("anywhere"))))
}

/// Spot and the words it listens for, frame by frame.
#[pyclass(module = "alkove._alkove")]
struct Listener {
    inner: CoreListener,
}

#[pymethods]
impl Listener {
    // options { words, context, commands? }: the commands' languages' tops run too
    #[new]
    fn new(spot: &SpotModels, options: &Bound<'_, PyDict>) -> PyResult<Self> {
        let (ws, context) = words(options)?;
        let cmds = compiled(&from_py(options.as_any())?)?;
        let langs: Vec<String> = cmds.iter().map(|c| c.lang.clone()).collect();
        let mut inner = CoreListener::with_langs(&spot.get(), ws, context, &langs).map_err(error)?;
        inner.set_commands(cmds).map_err(error)?;
        Ok(Listener { inner })
    }

    // { commands: [compiled commands] }; models.missing when a language has no top in this listener
    fn set_commands(&mut self, options: &Bound<'_, PyDict>) -> PyResult<()> {
        let cmds = compiled(&from_py(options.as_any())?)?;
        self.inner.set_commands(cmds).map_err(error)
    }

    // the language and command events of the utterances that ended since the last call
    fn events<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let evs = self.inner.events();
        to_py(py, &Value::Arr(evs))
    }

    // models.missing when a word's language has no top in this listener
    fn set_words(&mut self, options: &Bound<'_, PyDict>) -> PyResult<()> {
        let (ws, context) = words(options)?;
        self.inner.set(ws, context).map_err(error)
    }

    // [[step, speech or None, [scores], [wakes]]] per frame of 30 ms
    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let inner = &mut self.inner;
        let frames = py.detach(|| {
            fp::exact(|| {
                let mut frames = Vec::new();
                inner.push(&pcm, |h| {
                    frames.push(Value::Arr(vec![
                        (h.step as f64).into(),
                        h.speech.map_or(Value::Null, |p| (p as f64).into()),
                        h.scores.into(),
                        Value::Arr(h.wakes.iter().map(|w| w.to_value()).collect()),
                    ]))
                });
                frames
            })
        });
        to_py(py, &Value::Arr(frames))
    }
}

/// A word said `takes` times, on Spot's own speech head.
#[pyclass(module = "alkove._alkove")]
struct Enroller {
    spot: Spot,
    inner: CoreEnroller,
}

#[pymethods]
impl Enroller {
    #[new]
    #[pyo3(signature = (spot, word, takes, chain))]
    fn new(spot: &SpotModels, word: &Bound<'_, PyAny>, takes: usize, chain: &str) -> PyResult<Self> {
        let w = Word::of(&from_py(word)?).map_err(error)?;
        let opts = EnrollOptions { takes, ..ENROLL };
        let models = spot.get().only(&langs_of(std::slice::from_ref(&w))).map_err(error)?.without_lang();
        Ok(Enroller { spot: Spot::new(&models).map_err(error)?, inner: CoreEnroller::new(&w.text, &w.lang, w.phonemes, chain, opts) })
    }

    // { takes, done }: the takes heard in this block
    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let (spot, inner) = (&mut self.spot, &mut self.inner);
        let takes = py.detach(|| {
            fp::exact(|| {
                let mut takes = Vec::new();
                spot.push(&pcm, |_, frames, speech| inner.frame(frames, speech, |t| takes.push(t.to_value())));
                takes
            })
        });
        to_py(py, &alkove_core::value::obj([("takes", Value::Arr(takes)), ("done", self.inner.done().into())]))
    }

    // { word, takes, warnings }
    fn result<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let r = self.inner.result().map_err(error)?;
        to_py(py, &alkove_core::value::obj([("word", r.word.to_value()), ("takes", Value::Arr(r.takes.iter().map(|t| t.to_value()).collect())), ("warnings", Value::Arr(r.warnings))]))
    }
}

/// Timbre: a voice from 16 kHz audio, on windows of 1.5 s.
#[pyclass(module = "alkove._alkove")]
struct Timbre {
    inner: alkove_core::timbre::Timbre,
}

#[pymethods]
impl Timbre {
    #[new]
    fn new(model: &Model) -> PyResult<Self> {
        Ok(Timbre { inner: alkove_core::timbre::Timbre::new(&model.inner).map_err(error)? })
    }

    // [{ embedding, id, seconds }], half overlapping
    fn windows<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let inner = &mut self.inner;
        let ws = py.detach(|| fp::exact(|| inner.windows(&pcm))).map_err(error)?;
        to_py(py, &Value::Arr(ws.iter().map(alkove_core::timbre::Center::to_value).collect()))
    }

    // the print's JSON
    fn embed<'py>(&mut self, py: Python<'py>, pcm: &[u8], source: &str) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let inner = &mut self.inner;
        let p = py.detach(|| fp::exact(|| inner.embed(&pcm, source))).map_err(error)?;
        to_py(py, &p.to_value())
    }
}

/// What can be asked of prints: { op: 'verify', a, b, level } | { op: 'identify', voice, known, level } | { op: 'merge', prints } | { op: 'read', print }.
#[pyfunction]
fn voiceprint<'py>(py: Python<'py>, op: &Bound<'_, PyDict>) -> PyResult<Bound<'py, PyAny>> {
    let v = fp::exact(|| alkove_core::timbre::op(&from_py(op.as_any())?).map_err(error))?;
    to_py(py, &v)
}

/// A print learned window by window: a window joins only if it looks like the windows so far.
#[pyclass(module = "alkove._alkove")]
struct Learner {
    inner: alkove_core::learner::Learner,
}

#[pymethods]
impl Learner {
    #[new]
    #[pyo3(signature = (source, start=None))]
    fn new(source: &str, start: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        let start = match start {
            Some(s) if !s.is_none() => alkove_core::timbre::Voiceprint::from_value(&from_py(s)?).map_err(error)?,
            _ => None,
        };
        Ok(Learner { inner: alkove_core::learner::Learner::new(source, start.as_ref()) })
    }

    fn learn<'py>(&mut self, py: Python<'py>, timbre: &mut Timbre, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let (inner, t) = (&mut self.inner, &mut timbre.inner);
        let r = py.detach(|| fp::exact(|| t.window(&pcm).map(|w| inner.learn(w)))).map_err(error)?;
        to_py(
            py,
            &alkove_core::value::obj([
                ("accepted", r.accepted.into()),
                ("score", r.score.into()),
                ("restarted", r.restarted.into()),
                ("progress", self.inner.progress().into()),
                ("ready", self.inner.ready().into()),
            ]),
        )
    }

    fn offer<'py>(&mut self, py: Python<'py>, timbre: &mut Timbre, pcm: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let pcm = floats(pcm)?;
        let (inner, t) = (&mut self.inner, &mut timbre.inner);
        let o = py.detach(|| fp::exact(|| inner.offer(&pcm, |w| t.window(w)))).map_err(error)?;
        to_py(
            py,
            &alkove_core::value::obj([
                ("accepted", (o.accepted as f64).into()),
                ("rejected", (o.rejected as f64).into()),
                ("restarted", o.restarted.into()),
                ("progress", o.progress.into()),
                ("ready", o.ready.into()),
            ]),
        )
    }

    #[pyo3(signature = (raw=false))]
    fn voiceprint<'py>(&self, py: Python<'py>, raw: bool) -> PyResult<Bound<'py, PyAny>> {
        to_py(py, &self.inner.voiceprint().map_or(Value::Null, |p| if raw { p.to_raw_value() } else { p.to_value() }))
    }

    fn forget(&mut self) {
        self.inner.forget();
    }

    #[getter]
    fn progress(&self) -> f64 {
        self.inner.progress()
    }

    #[getter]
    fn ready(&self) -> bool {
        self.inner.ready()
    }
}

/// Windowed sinc between any two rates, across chunks.
#[pyclass(module = "alkove._alkove")]
struct Resampler {
    inner: alkove_core::Resampler,
}

#[pymethods]
impl Resampler {
    #[new]
    #[pyo3(signature = (in_rate, out_rate, aligned=false))]
    fn new(in_rate: f64, out_rate: f64, aligned: bool) -> PyResult<Self> {
        Ok(Resampler { inner: alkove_core::Resampler::new(in_rate, out_rate, aligned).map_err(error)? })
    }

    fn push<'py>(&mut self, py: Python<'py>, pcm: &[u8]) -> PyResult<Bound<'py, PyByteArray>> {
        let pcm = floats(pcm)?;
        let mut out = Vec::new();
        fp::exact(|| self.inner.push(&pcm, &mut out));
        Ok(bytes(py, &out))
    }
}

/// A whole signal from one rate to another, its edges padded so nothing is cut.
#[pyfunction]
fn resample<'py>(py: Python<'py>, pcm: &[u8], in_rate: f64, out_rate: f64) -> PyResult<Bound<'py, PyByteArray>> {
    let pcm = floats(pcm)?;
    let out = py.detach(|| fp::exact(|| alkove_core::Resampler::all(&pcm, in_rate, out_rate))).map_err(error)?;
    Ok(bytes(py, &out))
}

#[pymodule]
fn _alkove(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("MANIFEST", alkove_core::MANIFEST)?;
    m.add("VERSION", env!("CARGO_PKG_VERSION"))?;
    m.add("NEAR_GAP_DB", alkove_core::NEAR_GAP_DB)?;
    m.add_class::<Model>()?;
    m.add_class::<SpotModels>()?;
    m.add_class::<Chain>()?;
    m.add_class::<Processor>()?;
    m.add_class::<Live>()?;
    m.add_class::<CueTurns>()?;
    m.add_class::<SpeechTracker>()?;
    m.add_class::<Lex>()?;
    m.add_class::<Listener>()?;
    m.add_class::<Enroller>()?;
    m.add_class::<Aligner>()?;
    m.add_class::<Timbre>()?;
    m.add_class::<Learner>()?;
    m.add_function(wrap_pyfunction!(voiceprint, m)?)?;
    m.add("LANGS", lex::LANGS.to_vec())?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add_function(wrap_pyfunction!(commands, m)?)?;
    m.add_function(wrap_pyfunction!(transcript, m)?)?;
    m.add_function(wrap_pyfunction!(align, m)?)?;
    m.add_function(wrap_pyfunction!(word, m)?)?;
    m.add_function(wrap_pyfunction!(distance, m)?)?;
    m.add_function(wrap_pyfunction!(inventory, m)?)?;
    m.add_class::<Resampler>()?;
    m.add_function(wrap_pyfunction!(process, m)?)?;
    m.add_function(wrap_pyfunction!(resample, m)?)?;
    Ok(())
}
