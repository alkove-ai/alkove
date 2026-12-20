mod front;
mod passages;
mod vocoder;

use std::sync::Arc;

use alkove_engine::{Model, Session};

use crate::value::Value;
use crate::Error;

const PASSAGE: usize = 320;
const SENTENCE_PAUSE: f64 = 0.4;
const PARAGRAPH_PAUSE: f64 = 0.9;
const PEAK: f32 = 0.99;
// the sounds whose spectrum the vocoder holds steady: the networks move it at every frame there, which crackles
const FRICATIVES: [&str; 4] = ["s", "f", "ʃ", "ʁ"];

type Mix = (String, f32, Vec<(String, f32)>);
// a passage's audio and the frames of each symbol, none when it is too long for one call
type Said = Option<(Vec<f32>, Vec<u32>)>;

pub(crate) struct Meta {
    speakers: Vec<String>,
    pitch_offsets: Vec<f32>,
    channels: usize,
    heads: usize,
    max_tokens: usize,
    max_frames: usize,
    sample_rate: usize,
    hop: usize,
    synth_fft: usize,
    synth_hop: usize,
    noise_fft: usize,
    noise_hop: usize,
    cep_causal: usize,
    cep_anti: usize,
    noise_cep: usize,
    harmonic_limit: f64,
    pitch_reference_hz: f32,
    f0_min: f32,
    f0_max: f32,
    tokens: Vec<usize>,
    frames: Vec<usize>,
    symbols: usize,
    bos: u32,
    eos: u32,
    space: u32,
    dash: u32,
    schwa: u32,
    phones: Vec<u32>,
    vowels: Vec<u32>,
    full_vowels: Vec<u32>,
    punct: Vec<u32>,
    lex_phones: Vec<i32>,
    lex_marks: Vec<i32>,
    names: Vec<String>,
    mixes: Vec<Mix>,
}

impl Meta {
    // an object of numbers, lists of numbers and names, and the mixes: [name, semitones, [[voice, weight]]]
    fn parse(bytes: &[u8]) -> Result<Meta, Error> {
        let v = Value::decode(bytes)?;
        let bad = || Error::Model("tts: model description");
        let field = |k: &str| v.get(k).ok_or_else(bad);
        let list = |k: &str| -> Result<Vec<f64>, Error> {
            let x = field(k)?;
            match x.arr() {
                Some(a) => a.iter().map(|n| n.num().ok_or_else(bad)).collect(),
                None => Ok(vec![x.num().ok_or_else(bad)?]),
            }
        };
        let strs = |k: &str| -> Result<Vec<String>, Error> { field(k)?.arr().ok_or_else(bad)?.iter().map(|n| n.str().map(String::from).ok_or_else(bad)).collect() };
        let one = |k: &str| -> Result<f64, Error> { list(k)?.first().copied().ok_or_else(bad) };
        let us = |k: &str| one(k).map(|x| x as usize);
        let ids = |k: &str| list(k).map(|v| v.into_iter().map(|x| x as u32).collect::<Vec<u32>>());
        let mut mixes = Vec::new();
        for m in field("mixes")?.arr().ok_or_else(bad)? {
            let (Some(name), Some(shift), Some(parts)) = (m.arr().and_then(|a| a.first()?.str()), m.arr().and_then(|a| a.get(1)?.num()), m.arr().and_then(|a| a.get(2)?.arr())) else {
                return Err(bad());
            };
            let parts = parts.iter().map(|p| Some((p.arr()?.first()?.str()?.to_string(), p.arr()?.get(1)?.num()? as f32))).collect::<Option<Vec<_>>>().ok_or_else(bad)?;
            mixes.push((name.to_string(), shift as f32, parts));
        }
        Ok(Meta {
            speakers: strs("speakers")?,
            pitch_offsets: list("pitch_offsets")?.into_iter().map(|x| x as f32).collect(),
            channels: us("channels")?,
            heads: us("heads")?,
            max_tokens: us("max_tokens")?,
            max_frames: us("max_frames")?,
            sample_rate: us("sample_rate")?,
            hop: us("hop")?,
            synth_fft: us("synth_fft")?,
            synth_hop: us("synth_hop")?,
            noise_fft: us("noise_fft")?,
            noise_hop: us("noise_hop")?,
            cep_causal: us("cep_causal")?,
            cep_anti: us("cep_anti")?,
            noise_cep: us("noise_cep")?,
            harmonic_limit: one("harmonic_limit")?,
            pitch_reference_hz: one("pitch_reference_hz")? as f32,
            f0_min: one("f0_min")? as f32,
            f0_max: one("f0_max")? as f32,
            tokens: list("tokens")?.into_iter().map(|x| x as usize).collect(),
            frames: list("frames")?.into_iter().map(|x| x as usize).collect(),
            symbols: us("symbols")?,
            bos: one("bos")? as u32,
            eos: one("eos")? as u32,
            space: one("space")? as u32,
            dash: one("dash")? as u32,
            schwa: one("schwa")? as u32,
            phones: ids("phones")?,
            vowels: ids("vowels")?,
            full_vowels: ids("full_vowels")?,
            punct: ids("punct")?,
            lex_phones: list("lex_phones")?.into_iter().map(|x| x as i32).collect(),
            lex_marks: list("lex_marks")?.into_iter().map(|x| x as i32).collect(),
            names: strs("names")?,
            mixes,
        })
    }
}

struct Voice {
    name: String,
    tokens: Vec<f32>,
    frames: Vec<f32>,
    pitch: f32,
}

struct Params {
    tokens: Vec<f32>,
    stress: Vec<f32>,
    position: Vec<f32>,
    position_bias: Vec<f32>,
}

/// xorshift64* and Box-Muller: the white noise of the unvoiced sounds.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f32 {
        let (u, v) = (self.next(), self.next());
        ((-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()) as f32
    }
}

pub struct Tts {
    model: Arc<Model>,
    meta: Meta,
    front: front::Front,
    vocoder: vocoder::Vocoder,
    params: Params,
    voices: Vec<Voice>,
}

/// What speak returns, in order: audio, or the sound the text names between brackets, which the app plays.
pub enum Part {
    Audio(Vec<f32>),
    Sound(String),
}

/// One call of the networks: its symbols, their stress, the frames of each, and the sample its audio starts at.
pub struct Passage {
    pub symbols: Vec<u32>,
    pub stress: Vec<u32>,
    pub durations: Vec<u32>,
    pub start: usize,
}

/// A symbol of the model as the voice says it, its start and end in seconds of its part's audio: a phone, a space between words or a punctuation mark.
#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    pub name: String,
    pub start: f64,
    pub end: f64,
}

// the symbols said, in order; those the voice gives no frame to have the same start and end
fn phones(said: &[Passage], names: &[String], hop: usize, rate: usize) -> Vec<Phone> {
    let mut out = Vec::new();
    for p in said {
        let mut at = p.start;
        for (&s, &d) in p.symbols.iter().zip(&p.durations) {
            let end = at + d as usize * hop;
            out.push(Phone { name: names.get(s as usize).cloned().unwrap_or_default(), start: at as f64 / rate as f64, end: end as f64 / rate as f64 });
            at = end;
        }
    }
    out
}

fn peak(audio: Vec<&mut Vec<f32>>) {
    let loudest = audio.iter().flat_map(|a| a.iter()).fold(0f32, |m, &x| m.max(x.abs()));
    if loudest > PEAK {
        audio.into_iter().flatten().for_each(|x| *x *= PEAK / loudest);
    }
}

fn floats(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
}

fn set(s: &mut Session, name: &str, x: &[f32]) -> Result<(), Error> {
    let to = s.input_mut(name).ok_or(Error::Model("tts: inputs of other names"))?;
    if to.len() != x.len() {
        return Err(Error::Model("tts: inputs of other sizes"));
    }
    to.copy_from_slice(x);
    Ok(())
}

fn get<'a>(s: &'a Session, name: &str, len: usize) -> Result<&'a [f32], Error> {
    s.output(name).filter(|o| o.len() == len).ok_or(Error::Model("tts: outputs of other names or sizes"))
}

impl Tts {
    /// The voice model and Lex's French model.
    pub fn new(model: &Arc<Model>, lex: &Arc<Model>) -> Result<Tts, Error> {
        let model = model.clone();
        let meta = Meta::parse(model.data("meta").ok_or(Error::Model("tts: no model description"))?)?;
        let v = floats(model.data("params").ok_or(Error::Model("tts: no embeddings"))?);
        let (c, ns) = (meta.channels, meta.speakers.len());
        let sizes = [meta.symbols * c, 3 * c, ns * c, ns * c, 3 * c, c];
        if v.len() != sizes.iter().sum::<usize>() || meta.pitch_offsets.len() != ns {
            return Err(Error::Model("tts: embeddings of another size"));
        }
        let mut at = 0;
        let mut take = |n: usize| {
            at += n;
            v[at - n..at].to_vec()
        };
        let (tokens, stress, voices, frame_voices, position, position_bias) = (take(sizes[0]), take(sizes[1]), take(sizes[2]), take(sizes[3]), take(sizes[4]), take(sizes[5]));
        let semitone = std::f32::consts::LN_2 / 12.0;
        let mut all: Vec<Voice> = (0..ns)
            .map(|i| Voice { name: meta.speakers[i].clone(), tokens: voices[i * c..(i + 1) * c].to_vec(), frames: frame_voices[i * c..(i + 1) * c].to_vec(), pitch: meta.pitch_offsets[i] })
            .collect();
        for (name, shift, parts) in &meta.mixes {
            let (mut t, mut f, mut p) = (vec![0f32; c], vec![0f32; c], 0f32);
            for (v, w) in parts {
                let i = meta.speakers.iter().position(|s| s == v).ok_or(Error::Model("tts: a mix of an unknown voice"))?;
                for k in 0..c {
                    t[k] += w * all[i].tokens[k];
                    f[k] += w * all[i].frames[k];
                }
                p += w * all[i].pitch;
            }
            all.push(Voice { name: name.clone(), tokens: t, frames: f, pitch: p + shift });
        }
        for v in &mut all {
            v.pitch *= semitone;
        }
        let front = front::Front::new(&model, lex, &meta)?;
        let vocoder = vocoder::Vocoder::new(&meta);
        Ok(Tts { model, front, vocoder, params: Params { tokens, stress, position, position_bias }, voices: all, meta })
    }

    pub fn sample_rate(&self) -> usize {
        self.meta.sample_rate
    }

    /// The voices, trained then mixed.
    pub fn voices(&self) -> Vec<&str> {
        self.voices.iter().map(|v| v.name.as_str()).collect()
    }

    /// Text of any length -> its parts, the loudest sample at most 0.99.
    pub fn speak(&mut self, text: &str, voice: &str, speed: f32) -> Result<Vec<Part>, Error> {
        Ok(self.speak_timed(text, voice, speed)?.into_iter().map(|(part, _)| part).collect())
    }

    /// `speak`, each part with the symbols said in it and when: for a mouth or subtitles that follow the voice.
    pub fn speak_timed(&mut self, text: &str, voice: &str, speed: f32) -> Result<Vec<(Part, Vec<Phone>)>, Error> {
        let mut parts = Vec::new();
        for piece in passages::sounds(text) {
            parts.push(match piece {
                Ok(text) => {
                    let (wave, said) = self.read(text, voice, speed, true)?;
                    (Part::Audio(wave), phones(&said, &self.meta.names, self.meta.hop, self.meta.sample_rate))
                }
                Err(sound) => (Part::Sound(sound), Vec::new()),
            });
        }
        let audio = parts.iter_mut().filter_map(|(p, _)| if let Part::Audio(a) = p { Some(a) } else { None });
        peak(audio.collect());
        Ok(parts)
    }

    /// The model's symbols and their stress for one passage of text.
    pub fn phonemize(&mut self, text: &str) -> (Vec<u32>, Vec<u32>) {
        self.front.phonemize(text, &self.meta)
    }

    /// Text without sounds -> audio without the noise of the unvoiced sounds, and the passages said.
    pub fn trace(&mut self, text: &str, voice: &str, speed: f32) -> Result<(Vec<f32>, Vec<Passage>), Error> {
        let (mut wave, said) = self.read(text, voice, speed, false)?;
        peak(vec![&mut wave]);
        Ok((wave, said))
    }

    fn plan(&self, kind: &str, size: usize) -> Result<Session, Error> {
        let name = format!("{kind}{size}");
        let dotted = format!(".{name}");
        let i = self.model.plans().iter().position(|p| p.name == name || p.name.ends_with(&dotted)).ok_or(Error::Model("tts: a plan is missing"))?;
        Ok(Session::of(self.model.clone(), i)?)
    }

    // rotary tables, the padding's mask and the attention's bias at a plan's length
    fn positions(&self, size: usize, n: usize) -> [Vec<f32>; 4] {
        let w = self.meta.channels / self.meta.heads;
        let inv: Vec<f32> = (0..w / 2).map(|i| 1.0 / 10000f32.powf((2 * i) as f32 / w as f32)).collect();
        let (mut cos, mut sin) = (vec![0f32; size * w], vec![0f32; size * w]);
        for t in 0..size {
            for j in 0..w {
                let a = t as f32 * inv[j / 2];
                cos[t * w + j] = a.cos();
                sin[t * w + j] = a.sin();
            }
        }
        let keep = (0..size).map(|t| if t < n { 1.0 } else { 0.0 }).collect();
        let bias = (0..size).map(|t| if t < n { 0.0 } else { -1e9 }).collect();
        [keep, cos, sin, bias]
    }

    fn run(&self, kind: &str, size: usize, n: usize, inputs: &[(&str, &[f32])], outputs: &[(&str, usize)]) -> Result<Vec<Vec<f32>>, Error> {
        let mut s = self.plan(kind, size)?;
        let [keep, cos, sin, bias] = self.positions(size, n);
        for (name, x) in inputs.iter().copied().chain([("keep", &keep[..]), ("cos", &cos[..]), ("sin", &sin[..]), ("bias", &bias[..])]) {
            set(&mut s, name, x)?;
        }
        s.run();
        outputs.iter().map(|&(name, width)| get(&s, name, size * width).map(|o| o[..n * width].to_vec())).collect()
    }

    fn say(&self, symbols: &[u32], stress: &[u32], voice: usize, speed: f32, seed: u64, noise: bool) -> Result<Said, Error> {
        let (m, c) = (&self.meta, self.meta.channels);
        let n = symbols.len();
        let Some(&size) = m.tokens.iter().find(|&&t| t >= n) else { return Ok(None) };
        let v = &self.voices[voice];
        let mut x = vec![0f32; size * c];
        for t in 0..n {
            let (a, b) = (&self.params.tokens[symbols[t] as usize * c..], &self.params.stress[stress[t] as usize * c..]);
            for k in 0..c {
                x[t * c + k] = a[k] + b[k] + v.tokens[k];
            }
        }
        let out = self.run("enc", size, n, &[("x", &x)], &[("hidden", c), ("dur", 2)])?;
        let (hidden, dur) = (&out[0], &out[1]);
        let most = 401f32.ln();
        let durations: Vec<u32> = (0..n)
            .map(|t| {
                let frames = ((dur[2 * t].max(0.0).min(most).exp_m1() / speed).round_ties_even() as u32).max(1);
                if m.phones.contains(&symbols[t]) || dur[2 * t + 1] > 0.0 {
                    frames
                } else {
                    0
                }
            })
            .collect();
        let total = durations.iter().sum::<u32>() as usize;
        if total == 0 {
            return Ok(Some((Vec::new(), durations)));
        }
        if total > m.max_frames {
            return Ok(None);
        }
        let Some(&fsize) = m.frames.iter().find(|&&f| f >= total) else { return Ok(None) };
        let mut frames = vec![0f32; fsize * c];
        let mut vowel = vec![false; total];
        let mut f = 0;
        for (t, &d) in durations.iter().enumerate() {
            let owned = d.max(1) as f32;
            for j in 0..d {
                let rel = (j as f32 + 0.5) / owned;
                let feat = [rel, 1.0 - rel, owned.ln_1p() / 4.0];
                for k in 0..c {
                    let p = &self.params.position[k * 3..k * 3 + 3];
                    frames[f * c + k] = hidden[t * c + k] + (feat[0] * p[0] + feat[1] * p[1] + feat[2] * p[2] + self.params.position_bias[k]) + v.frames[k];
                }
                vowel[f] = m.vowels.contains(&symbols[t]);
                f += 1;
            }
        }
        let out = self.run("pro", fsize, total, &[("x", &frames)], &[("hidden", c), ("prosody", 3)])?;
        let (mut ph, mut prosody) = (out[0].clone(), out[1].clone());
        ph.resize(fsize * c, 0.0);
        let mut cond = vec![0f32; fsize * 3];
        for f in 0..total {
            if vowel[f] {
                prosody[3 * f + 1] = prosody[3 * f + 1].max(2.0);
            }
            cond[3 * f] = prosody[3 * f].clamp(-2.0, 1.5);
            cond[3 * f + 1] = if prosody[3 * f + 1] > 0.0 { 1.0 } else { 0.0 };
            cond[3 * f + 2] = prosody[3 * f + 2].clamp(-4.5, 3.0);
        }
        let (hh, nh) = self.vocoder.heads();
        let out = self.run("aco", fsize, total, &[("ph", &ph), ("cond", &cond)], &[("harmonic", hh), ("noise", nh)])?;
        let f0: Vec<f32> = (0..total).map(|f| (m.pitch_reference_hz * (prosody[3 * f] + v.pitch).exp()).max(m.f0_min).min(m.f0_max)).collect();
        let source: Option<Vec<f32>> = noise.then(|| {
            let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
            (0..total * m.hop).map(|_| r.normal()).collect()
        });
        let voiced: Vec<bool> = (0..total).map(|f| cond[3 * f + 1] > 0.0).collect();
        let mut end = 0;
        let still: Vec<(usize, usize)> = symbols
            .iter()
            .zip(&durations)
            .filter_map(|(&s, &d)| {
                end += d as usize;
                (d >= 2 && m.names.get(s as usize).is_some_and(|n| FRICATIVES.contains(&n.as_str()))).then_some((end - d as usize, end))
            })
            .collect();
        let wave = self.vocoder.run(&out[0], &out[1], &f0, &voiced, &still, source.as_deref());
        if wave.iter().any(|x| !x.is_finite()) {
            return Err(Error::Model("tts: the model's audio is not finite"));
        }
        Ok(Some((wave, durations)))
    }

    fn read(&mut self, text: &str, voice: &str, speed: f32, noise: bool) -> Result<(Vec<f32>, Vec<Passage>), Error> {
        if !(0.25..=4.0).contains(&speed) {
            return Err(Error::Range("tts.speed: between 0.25 and 4".into()));
        }
        let voice = self.voices.iter().position(|v| v.name == voice).ok_or_else(|| Error::Range(format!("tts.voice: {voice}")))?;
        let mut r = Reading { tts: self, voice, speed, noise, waves: Vec::new(), said: Vec::new(), gap: 0.0 };
        let cap = PASSAGE.min(r.tts.meta.max_tokens - 12);
        for paragraph in passages::paragraphs(&passages::finished(text)) {
            let (mut group, mut size): (Vec<String>, usize) = (Vec::new(), 0);
            for sentence in passages::sentences(&paragraph) {
                let n = r.phonemize(&sentence).0.len();
                if n == 0 {
                    continue;
                }
                if !group.is_empty() && size + n > cap {
                    r.passage(&std::mem::take(&mut group))?;
                    r.gap = r.gap.max(SENTENCE_PAUSE);
                    size = 0;
                }
                if n > cap || passages::question(&sentence) {
                    if !group.is_empty() {
                        r.passage(&std::mem::take(&mut group))?;
                        r.gap = r.gap.max(SENTENCE_PAUSE);
                        size = 0;
                    }
                    r.piece(&sentence)?;
                    r.gap = r.gap.max(SENTENCE_PAUSE);
                    continue;
                }
                group.push(sentence);
                size += n + 1;
            }
            if !group.is_empty() {
                r.passage(&group)?;
            }
            r.gap = PARAGRAPH_PAUSE;
        }
        Ok((r.waves.concat(), r.said))
    }
}

struct Reading<'a> {
    tts: &'a mut Tts,
    voice: usize,
    speed: f32,
    noise: bool,
    waves: Vec<Vec<f32>>,
    said: Vec<Passage>,
    gap: f64,
}

impl Reading<'_> {
    fn phonemize(&mut self, text: &str) -> (Vec<u32>, Vec<u32>) {
        self.tts.front.phonemize(text, &self.tts.meta)
    }

    fn say(&mut self, symbols: Vec<u32>, stress: Vec<u32>) -> Result<bool, Error> {
        let seed = self.said.len() as u64;
        let Some((wave, durations)) = self.tts.say(&symbols, &stress, self.voice, self.speed, seed, self.noise)? else { return Ok(false) };
        if !self.waves.is_empty() && self.gap > 0.0 {
            self.waves.push(vec![0.0; (self.gap * self.tts.meta.sample_rate as f64 / self.speed as f64) as usize]);
        }
        let start = self.waves.iter().map(Vec::len).sum();
        self.waves.push(wave);
        self.said.push(Passage { symbols, stress, durations, start });
        self.gap = 0.0;
        Ok(true)
    }

    fn piece(&mut self, piece: &str) -> Result<(), Error> {
        let (symbols, stress) = self.phonemize(piece);
        if symbols.is_empty() {
            return Ok(());
        }
        if symbols.len() <= self.tts.meta.max_tokens - 12 && self.say(symbols, stress)? {
            return Ok(());
        }
        let parts = passages::shorter(piece);
        if parts.is_empty() {
            return Err(Error::Range("tts.text: one word is too long to say".into()));
        }
        for part in parts {
            self.piece(&part)?;
        }
        Ok(())
    }

    fn passage(&mut self, group: &[String]) -> Result<(), Error> {
        let (symbols, stress) = self.phonemize(&group.join(" "));
        if !symbols.is_empty() && self.say(symbols, stress)? {
            return Ok(());
        }
        for sentence in group {
            self.piece(sentence)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_follow_the_passages_and_the_silence_between() {
        let names = ["^", "b", "a", " "].map(String::from);
        let passage = |symbols: &[u32], durations: &[u32], start| Passage { symbols: symbols.to_vec(), stress: vec![0; symbols.len()], durations: durations.to_vec(), start };
        // 100 samples a frame at 1000 Hz: 0.1 s a frame, the second passage after 0.5 s of silence
        let got = phones(&[passage(&[0, 1, 2], &[0, 1, 2], 0), passage(&[2, 3, 9], &[3, 0, 1], 800)], &names, 100, 1000);
        let want = [("^", 0.0, 0.0), ("b", 0.0, 0.1), ("a", 0.1, 0.3), ("a", 0.8, 1.1), (" ", 1.1, 1.1), ("", 1.1, 1.2)];
        assert_eq!(got, want.map(|(name, start, end)| Phone { name: name.into(), start, end }));
    }
}
