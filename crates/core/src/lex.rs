use std::collections::HashMap;
use std::sync::Arc;

use alkove_engine::{Model, Session};

use crate::math::exp;
use crate::spot::phones::{distance, to_ids, to_ipa};
use crate::text::{self, Nouns};
use crate::value::Value;
use crate::{js, plan, Error};

pub const LANGS: [&str; 11] = ["fr", "en", "es", "pt", "it", "ca", "ro", "de", "nl", "pl", "sv"];
pub const BEAMS: usize = 3;
const PHONEMES: u32 = 65;
const BOS: u32 = PHONEMES + 1;
const EOS: u32 = PHONEMES + 2;
const VOCAB: usize = PHONEMES as usize + 3;
const WORD: usize = 33;
const STEPS: usize = 39;
// the 27 vowels of the first inventory, then ʏ and ʉ
pub fn vowel(id: u32) -> bool {
    (1..=27).contains(&id) || id == 60 || id == 65
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pronunciation {
    pub ids: Vec<u32>,
    pub ipa: String,
    pub p: f64,
}

// text.normalize('NFC').toLowerCase().replace(/’/g, "'")
pub fn clean(t: &str) -> String {
    text::lower(&text::nfc(t)).replace('\u{2019}', "'")
}

// what the model reads: German writes every ß as ss
fn clean_in(t: &str, lang: &str) -> String {
    let c = clean(t);
    if lang == "de" {
        c.replace('ß', "ss")
    } else {
        c
    }
}

// l·l and ŀl read as one l, in one pass
fn geminate(c: &str) -> String {
    let mut s = String::with_capacity(c.len());
    let mut rest = c;
    while let Some(ch) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("l\u{b7}l").or_else(|| rest.strip_prefix("\u{140}l")) {
            s.push('l');
            rest = r;
        } else {
            s.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    s
}

pub fn split_words(t: &str) -> Vec<String> {
    text::words(&geminate(&clean(t)))
}

// the words as typed, capitals kept: a word typed in capitals may have its own reading
fn typed_words(t: &str) -> Vec<String> {
    text::words(&geminate(&text::nfc(t).replace('\u{2019}', "'")))
}

// typed in capitals: two letters at least, a lone capital starts a sentence (« O resultado », « A vell »)
fn is_caps(w: &str) -> bool {
    w.chars().filter(|&c| text::is_letter(c)).count() >= 2 && w.to_uppercase() == w && w.to_lowercase() != w
}

// [^'-]+'? : the pieces a hyphen or an apostrophe cuts a word into
fn pieces(w: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in w.char_indices() {
        match (c, start) {
            ('\'', Some(s)) => {
                out.push(&w[s..i + 1]);
                start = None;
            }
            ('-', Some(s)) => {
                out.push(&w[s..i]);
                start = None;
            }
            ('\'' | '-', None) => {}
            (_, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(&w[s..]);
    }
    out
}

fn merged(ids: &[u32]) -> Vec<u32> {
    let mut v = ids.to_vec();
    v.dedup();
    v
}

fn warning(code: &str, message: &str, words: Option<Vec<String>>) -> Value {
    let mut f = vec![("code".to_string(), Value::from(code)), ("message".to_string(), Value::from(message))];
    if let Some(w) = words {
        f.push(("words".to_string(), w.into()));
    }
    Value::Obj(f)
}

pub fn check_text(t: &str) -> Vec<Value> {
    let mut out = Vec::new();
    if t.chars().any(text::is_number) {
        out.push(warning("text.digits", "Numbers are not read: write them in letters.", None));
    }
    let acronyms = text::acronyms(t);
    if !acronyms.is_empty() {
        out.push(warning("text.acronym", "Acronyms are read as words: write them as they sound.", Some(acronyms)));
    }
    let abbreviations = text::abbreviations(t);
    if !abbreviations.is_empty() {
        out.push(warning("text.abbreviation", "Abbreviations are read as written.", Some(abbreviations)));
    }
    // the core normalizes Latin, IPA and Greek only: Lex never read other scripts anyway
    let other: Vec<String> = t.chars().filter(|&c| text::is_letter(c) && !text::is_covered(c)).map(String::from).collect();
    if !other.is_empty() {
        out.push(warning("text.script", "Lex reads the Latin alphabet: letters of other scripts give no pronunciation that holds.", Some(other)));
    }
    out
}

// 0 = same sound; IPA between slashes or not
pub fn distance_ipa(a: &str, b: &str) -> f64 {
    let ids = |s: &str| {
        let s = s.strip_prefix('/').unwrap_or(s);
        to_ids(s.strip_suffix('/').unwrap_or(s), "").unwrap_or_default()
    };
    distance(&ids(a), &ids(b))
}

#[derive(Clone)]
struct Beam {
    ids: Vec<u32>,
    score: f64,
    // the decoder's row this beam came from: its keys and values follow it there
    row: usize,
}

fn set(s: &mut Session, name: &str, x: &[f32]) -> Result<(), Error> {
    let to = s.input_mut(name).ok_or(Error::Model("lex: inputs of other names"))?;
    if to.len() != x.len() {
        return Err(Error::Model("lex: inputs of other sizes"));
    }
    to.copy_from_slice(x);
    Ok(())
}

fn text_of<'a>(model: &'a Model, name: &str) -> Result<&'a str, Error> {
    std::str::from_utf8(model.data(name).ok_or(Error::Model("lex: a language's data"))?).map_err(|_| Error::Model("lex: data not UTF-8"))
}

// one character per sound id, from '0' up
fn sounds(code: &str) -> Vec<u32> {
    code.chars().map(|c| c as u32 - 48).collect()
}

// one language's Lex: its model and the data its file carries
type Readings = Vec<(Vec<u32>, f64)>;

struct Tongue {
    lang: String,
    regions: Vec<String>,
    region: usize,
    // region code -> word as looked up -> its reading
    exceptions: HashMap<String, HashMap<String, Vec<u32>>>,
    compounds: HashMap<String, Vec<u32>>,
    nouns: Nouns,
    encoder: Session,
    decoder: Session,
    // (word, region, k) -> its readings: a command list says the same words again and again
    seen: HashMap<(String, usize, usize), Readings>,
}

impl Tongue {
    fn new(model: &Arc<Model>) -> Result<Tongue, Error> {
        let decoder = plan(model, "decoder", "lex: an encoder and a decoder plan")?;
        if decoder.plan().outputs().iter().find(|io| io.name == "logp").map(|io| io.shape.iter().product::<usize>()) != Some(BEAMS * VOCAB) {
            return Err(Error::Model("lex: logp of another size"));
        }
        let mut head = text_of(model, "lang")?.lines();
        let lang = head.next().unwrap_or("").to_string();
        let default = head.next().unwrap_or(&lang).to_string();
        let regions: Vec<String> = text_of(model, "regions")?.lines().map(String::from).collect();
        let region = regions.iter().position(|r| *r == default).ok_or(Error::Model("lex: its default region"))?;
        let mut exceptions: HashMap<String, HashMap<String, Vec<u32>>> = HashMap::new();
        for line in text_of(model, "exceptions")?.lines() {
            let mut f = line.splitn(3, '\t');
            if let (Some(code), Some(w), Some(ph)) = (f.next(), f.next(), f.next()) {
                exceptions.entry(code.to_string()).or_default().insert(w.to_string(), sounds(ph));
            }
        }
        let compounds = text_of(model, "compounds")?.lines().filter_map(|l| l.split_once('\t')).map(|(w, ph)| (w.to_string(), sounds(ph))).collect();
        let nouns = Nouns::parse(text_of(model, "genders")?);
        Ok(Tongue { lang, regions, region, exceptions, compounds, nouns, encoder: plan(model, "encoder", "lex: an encoder and a decoder plan")?, decoder, seen: HashMap::new() })
    }

    // the engine's beam search: the encoder once, then the decoder once per sound, always 3 beams
    fn nbest(&mut self, word: &str, caps: bool, region: usize) -> Result<Vec<(Vec<u32>, f64)>, Error> {
        let mut letters = [0f32; WORD];
        for (i, c) in clean_in(word, &self.lang).chars().take(WORD).enumerate() {
            letters[i] = c as u32 as f32;
        }
        set(&mut self.encoder, "word", &letters)?;
        set(&mut self.encoder, "token", &[region as f32])?;
        set(&mut self.encoder, "caps", &[caps as u8 as f32])?;
        self.encoder.run();
        let cross = self.encoder.output("cross").ok_or(Error::Model("lex: no cross"))?.to_vec();
        let pad = self.encoder.output("pad").ok_or(Error::Model("lex: no pad"))?.to_vec();
        self.decoder.clear_state();
        let mut beams = vec![Beam { ids: vec![BOS], score: 0.0, row: 0 }];
        let mut done: Vec<Beam> = Vec::new();
        for t in 0..STEPS {
            let rows: Vec<&Beam> = (0..BEAMS).map(|j| &beams[j.min(beams.len() - 1)]).collect();
            let token: Vec<f32> = rows.iter().map(|b| *b.ids.last().expect("bos") as f32).collect();
            let parent: Vec<f32> = rows.iter().map(|b| b.row as f32).collect();
            set(&mut self.decoder, "token", &token)?;
            set(&mut self.decoder, "parent", &parent)?;
            set(&mut self.decoder, "pos", &[t as f32])?;
            set(&mut self.decoder, "cross", &cross)?;
            set(&mut self.decoder, "pad", &pad)?;
            self.decoder.run();
            let out = self.decoder.output("logp").ok_or(Error::Model("lex: no logp"))?;
            let mut cand: Vec<Beam> = Vec::new();
            for (j, b) in beams.iter().enumerate() {
                let row = &out[j * VOCAB..(j + 1) * VOCAB];
                let mut top: Vec<usize> = (0..VOCAB).collect();
                js::sort(&mut top, |&a, &c| row[a] > row[c]);
                for &i in &top[..BEAMS] {
                    let mut ids = b.ids.clone();
                    ids.push(i as u32);
                    let next = Beam { ids, score: b.score + row[i] as f64, row: j };
                    if i as u32 == EOS {
                        done.push(next);
                    } else {
                        cand.push(next);
                    }
                }
            }
            js::sort(&mut done, |a, c| a.score > c.score);
            js::sort(&mut cand, |a, c| a.score > c.score);
            cand.truncate(BEAMS);
            beams = cand;
            if beams.is_empty() || (done.len() >= BEAMS && done[BEAMS - 1].score >= beams[0].score) {
                break;
            }
        }
        Ok(done.into_iter().take(BEAMS).map(|b| (b.ids[1..b.ids.len() - 1].to_vec(), exp(b.score))).collect())
    }

    fn own(&self, region: usize, key: &str) -> Option<&Vec<u32>> {
        self.exceptions.get(&self.regions[region]).and_then(|m| m.get(key))
    }

    // the exception first, then Lex; a word longer than the model takes is cut where both halves are likeliest
    fn pronounce(&mut self, word: &str, region: usize, k: usize) -> Result<Vec<(Vec<u32>, f64)>, Error> {
        let caps = is_caps(word);
        let w = clean_in(word, &self.lang);
        let key = if caps && self.own(region, word).is_some() { word.to_string() } else { w.clone() };
        if let Some(own) = self.own(region, &key).cloned() {
            let rest = if key.chars().count() <= WORD { self.nbest(word, caps, region)?.into_iter().filter(|(ids, _)| *ids != own).collect() } else { Vec::new() };
            return Ok(std::iter::once((own, 1.0)).chain(rest.into_iter().take(k - 1)).collect());
        }
        let n = w.chars().count();
        if n <= WORD {
            return Ok(self.nbest(word, caps, region)?.into_iter().take(k).collect());
        }
        let cs: Vec<char> = w.chars().collect();
        let mut best: Option<(f64, Vec<u32>)> = None;
        for cut in (n - WORD).max(4)..=(n - 3).min(WORD) {
            let (a, b) = (cs[..cut].iter().collect::<String>(), cs[cut..].iter().collect::<String>());
            let (a, b) = (self.nbest(&a, false, region)?, self.nbest(&b, false, region)?);
            if let (Some(a), Some(b)) = (a.first(), b.first()) {
                let s = a.1.ln() + b.1.ln();
                if best.as_ref().is_none_or(|(bs, _)| s > *bs) {
                    best = Some((s, [a.0.as_slice(), &b.0].concat()));
                }
            }
        }
        Ok(best.map(|(s, ids)| vec![(ids, exp(s))]).unwrap_or_default())
    }

    // a typed word: whole when the dictionary has it with its hyphen or apostrophe, else piece by piece; repeats merged
    fn typed(&mut self, word: &str, region: usize, k: usize) -> Result<Vec<(Vec<u32>, f64)>, Error> {
        let key = (word.to_string(), region, k);
        if let Some(r) = self.seen.get(&key) {
            return Ok(r.clone());
        }
        let r = self.typed_once(word, region, k)?;
        if self.seen.len() < 20_000 {
            self.seen.insert(key, r.clone());
        }
        Ok(r)
    }

    fn typed_once(&mut self, word: &str, region: usize, k: usize) -> Result<Vec<(Vec<u32>, f64)>, Error> {
        let ps = pieces(word);
        if ps.len() > 1 {
            if let Some(ids) = self.compounds.get(&clean_in(word, &self.lang)) {
                return Ok(vec![(merged(ids), 1.0)]);
            }
            let (mut ids, mut p) = (Vec::new(), 1.0);
            for piece in ps {
                match self.pronounce(piece, region, 1)?.into_iter().next() {
                    Some((i, q)) => {
                        ids.extend(i);
                        p *= q;
                    }
                    None => return Ok(Vec::new()),
                }
            }
            return Ok(vec![(merged(&ids), p)]);
        }
        let got = self.pronounce(word, region, k)?;
        let key = if is_caps(word) && self.own(region, word).is_some() { word.to_string() } else { clean_in(word, &self.lang) };
        let keep = if self.own(region, &key).is_some() { 1 } else { got.len() };
        Ok(got.into_iter().take(keep).map(|(ids, p)| (merged(&ids), p)).collect())
    }
}

fn fr_liaison(w: &str) -> Option<&'static str> {
    match w {
        "les" | "des" | "ces" | "mes" | "tes" | "ses" | "nos" | "vos" | "leurs" | "aux" | "nous" | "vous" | "ils" | "elles" | "deux" | "trois" | "six" | "dix" | "très" | "plusieurs" | "quelques"
        | "chez" | "dans" | "sans" | "sous" => Some("z"),
        "un" | "aucun" | "mon" | "ton" | "son" | "on" | "en" | "rien" | "bien" => Some("n"),
        "est" | "c'est" | "dont" | "quand" | "tout" | "petit" | "grand" => Some("t"),
        _ => None,
    }
}

// French numbers said otherwise before a vowel (V) or a consonant (C) of the next word, or last (P), and the pairs that change their first word: more readings for the commands
const FR_FORMS: [(&str, &[(char, &str)]); 10] = [
    ("six", &[('C', "si"), ('V', "siz"), ('P', "sis")]),
    ("dix", &[('C', "di"), ('V', "diz"), ('P', "dis")]),
    ("huit", &[('C', "ɥi"), ('P', "ɥit")]),
    ("cinq", &[('C', "sɛ̃"), ('P', "sɛ̃k")]),
    ("neuf", &[('V', "nœv"), ('P', "nœf")]),
    ("deux", &[('V', "døz")]),
    ("trois", &[('V', "tʁwaz")]),
    ("vingt", &[('V', "vɛ̃t")]),
    ("cent", &[('V', "sɑ̃t")]),
    ("un", &[('V', "ɛ̃n")]),
];
const FR_NUMBERS: [&str; 24] = [
    "et",
    "un",
    "une",
    "deux",
    "trois",
    "quatre",
    "cinq",
    "six",
    "sept",
    "huit",
    "neuf",
    "dix",
    "onze",
    "douze",
    "treize",
    "quatorze",
    "quinze",
    "seize",
    "vingt",
    "trente",
    "quarante",
    "cinquante",
    "soixante",
    "cent",
];
const FR_UNITS: [&str; 11] = ["et", "un", "une", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf"];
// no liaison before them although their first sound is a vowel
const FR_H_ASPIRE: [&str; 26] = [
    "huit",
    "huitième",
    "onze",
    "onzième",
    "oui",
    "haut",
    "hauteur",
    "hors",
    "hall",
    "hamburger",
    "handicap",
    "hangar",
    "hasard",
    "hausse",
    "héros",
    "hibou",
    "hockey",
    "homard",
    "honte",
    "housse",
    "hublot",
    "hurler",
    "hutte",
    "hache",
    "haine",
    "hareng",
];

// the French forms of word i before what follows it, as sounds
fn fr_forms(ws: &[String], first: &[Option<u32>], i: usize) -> Vec<Vec<u32>> {
    let ids = |s: &str| to_ids(s, "fr").unwrap_or_default();
    let w = ws[i].as_str();
    let next = ws.get(i + 1).map(String::as_str);
    let ctx = match (next, first.get(i + 1).copied().flatten()) {
        (None, _) => 'P',
        (Some(n), Some(p)) if vowel(p) && !FR_H_ASPIRE.contains(&n) => 'V',
        _ => 'C',
    };
    let mut out = Vec::new();
    if w == "dix" && matches!(next, Some("huit" | "neuf")) || w == "vingt" && next.is_some_and(|n| FR_UNITS.contains(&n)) {
        out.push(ids(if w == "dix" { "diz" } else { "vɛ̃t" }));
    } else if let Some((_, forms)) = FR_FORMS.iter().find(|(k, _)| *k == w) {
        out.extend(forms.iter().filter(|(c, _)| *c == ctx).map(|(_, f)| ids(f)));
    }
    out
}

// the sounds that change across a word boundary, as the labels have them: French liaison, Spanish and Catalan softening and n before a labial, Catalan voiced s, Polish and Dutch voicing, Swedish r before a dental
fn between(ws: &[String], toks: &mut [Vec<u32>], lang: &str) {
    let id = |s: &str| to_ids(s, "").and_then(|v| v.first().copied()).unwrap_or(0);
    let set = |ss: &[&str]| ss.iter().map(|s| id(s)).collect::<Vec<u32>>();
    let liaison = fr_liaison;
    let (s, z, n, m, t, d, r) = (id("s"), id("z"), id("n"), id("m"), id("t"), id("d"), id("r"));
    let ca_voicing = set(&["b", "d", "ɡ", "l", "m", "n", "v", "ʒ", "r", "j", "w"]);
    let labial = set(&["b", "p", "m", "f"]);
    let nasal = set(&["m", "n", "ɲ", "ŋ"]);
    let lenite = [(id("b"), id("β")), (id("d"), id("ð")), (id("ɡ"), id("ɣ"))];
    let voice = [("p", "b"), ("t", "d"), ("k", "ɡ"), ("f", "v"), ("s", "z"), ("ʃ", "ʒ"), ("ɕ", "ʑ"), ("x", "ɣ")].map(|(a, b)| (id(a), id(b)));
    let devoice = [("v", "f"), ("z", "s"), ("ɣ", "x")].map(|(a, b)| (id(a), id(b)));
    let voiced_next = if lang == "pl" { set(&["b", "d", "ɡ", "z", "ʒ", "ʑ"]) } else { set(&["b", "d"]) };
    let sibilant = set(&["s", "ʃ", "ɕ"]);
    let dental = set(&["t", "d", "n", "s", "l"]);
    let find = |pairs: &[(u32, u32)], x: u32| pairs.iter().find(|p| p.0 == x).map(|p| p.1);
    for i in 1..ws.len().min(toks.len()) {
        let (before, after) = toks.split_at_mut(i);
        let (prev, cur) = (&mut before[i - 1], &mut after[0]);
        if prev.is_empty() || cur.is_empty() {
            continue;
        }
        let pw = text::lower(&ws[i - 1]);
        if lang == "fr" && !text::lower(&ws[i]).starts_with('h') && vowel(cur[0]) {
            if let Some(l) = liaison(&pw) {
                prev.push(id(l));
            }
        }
        let last = *prev.last().expect("not empty");
        if lang == "ca" && last == s && (vowel(cur[0]) || ca_voicing.contains(&cur[0])) {
            *prev.last_mut().expect("not empty") = z;
        }
        if (lang == "es" || lang == "ca") && *prev.last().expect("not empty") == n && labial.contains(&cur[0]) {
            *prev.last_mut().expect("not empty") = m;
        }
        let last = *prev.last().expect("not empty");
        if (lang == "es" || lang == "ca") && !nasal.contains(&last) && !(cur[0] == d && last == id("l")) {
            if let Some(soft) = find(&lenite, cur[0]) {
                cur[0] = soft;
            }
        }
        if lang == "pl" || lang == "nl" {
            let last = *prev.last().expect("not empty");
            if let Some(v) = find(&voice, last) {
                if voiced_next.contains(&cur[0]) {
                    let len = prev.len();
                    if len > 1 && prev[len - 2] == t && sibilant.contains(&last) {
                        prev[len - 2] = d;
                    }
                    prev[len - 1] = v;
                }
            }
        }
        if lang == "nl" && find(&voice, *prev.last().expect("not empty")).is_some() {
            if let Some(v) = find(&devoice, cur[0]) {
                cur[0] = v;
            }
        }
        if lang == "sv" && *prev.last().expect("not empty") == r && dental.contains(&cur[0]) {
            prev.pop();
        }
    }
}

// a text's words as they are said, for its alignment: the pieces between spaces a word covers (« 10 € » is one word over two), its sounds, each with whether it may be left out
#[derive(Debug, Clone, PartialEq)]
pub struct Spoken {
    pub first: usize,
    pub last: usize,
    pub sounds: Vec<(u32, bool)>,
}

// text -> sounds: each word's readings from its language's Lex, the sounds across words, repeats merged
pub struct Lex {
    tongues: Vec<Tongue>,
}

impl Lex {
    // a language's file; more with add()
    pub fn new(model: &Arc<Model>) -> Result<Lex, Error> {
        Ok(Lex { tongues: vec![Tongue::new(model)?] })
    }

    pub fn add(&mut self, model: &Arc<Model>) -> Result<(), Error> {
        let t = Tongue::new(model)?;
        self.tongues.retain(|o| o.lang != t.lang);
        self.tongues.push(t);
        Ok(())
    }

    pub fn langs(&self) -> Vec<&str> {
        self.tongues.iter().map(|t| t.lang.as_str()).collect()
    }

    // "en", or a region the file knows: "en-GB"
    fn pick(&mut self, lang: &str) -> Result<(&mut Tongue, usize), Error> {
        let base = lang.split_once('-').map_or(lang, |(b, _)| b);
        let t = self.tongues.iter_mut().find(|t| t.lang == base).ok_or_else(|| Error::Range(format!("lang.unsupported: {lang}")))?;
        let region = t.regions.iter().position(|r| r == lang).unwrap_or(t.region);
        Ok((t, region))
    }

    pub fn word(&mut self, word: &str, lang: &str) -> Result<Vec<Pronunciation>, Error> {
        let (t, region) = self.pick(lang)?;
        Ok(t.typed(word, region, BEAMS)?.into_iter().map(|(ids, p)| Pronunciation { ipa: to_ipa(&ids), ids, p }).collect())
    }

    // a phrase: each word's readings (`keep` filters them), combined the `max` likeliest first, the sounds across words, repeats merged
    pub fn phonemize(&mut self, t: &str, lang: &str, max: usize, keep: impl Fn(&Pronunciation, usize) -> bool) -> Result<Vec<Pronunciation>, Error> {
        self.read(t, lang, max, keep, false)
    }

    // a phrase as people say it, for the commands: also, in French, the numbers' forms before the next word and the liaisons before an h that is not aspirated, each as one more reading of its word
    pub fn spoken_readings(&mut self, t: &str, lang: &str, max: usize) -> Result<Vec<Pronunciation>, Error> {
        self.read(t, lang, max, |v: &Pronunciation, i| i == 0 || v.p >= crate::spot::VARIANT, true)
    }

    // a whole text, each word's likeliest reading with the sounds across words: its pieces between spaces, and what is said of them
    pub fn transcript(&mut self, t: &str, lang: &str) -> Result<(Vec<String>, Vec<Spoken>), Error> {
        let (tongue, region) = self.pick(lang)?;
        let t = text::nfc(t);
        let (mut pieces, mut piece): (Vec<String>, Vec<usize>) = (Vec::new(), Vec::new());
        let mut gap = true;
        for c in t.chars() {
            if text::is_space(c) {
                gap = true;
            } else {
                if gap {
                    pieces.push(String::new());
                    gap = false;
                }
                pieces.last_mut().expect("pushed").push(c);
            }
            piece.push(pieces.len().saturating_sub(1));
        }
        let mut said = text::spoken_from(&t, lang, Some(&tongue.nouns));
        for x in &mut said {
            if x.0 == '\u{2019}' {
                x.0 = '\'';
            }
        }
        // l·l and ŀl read as one l, as `geminate`
        let mut k = 0;
        while k < said.len() {
            let at = |j: usize| said.get(j).map(|x: &(char, usize, usize)| x.0);
            if at(k) == Some('l') && at(k + 1) == Some('\u{b7}') && at(k + 2) == Some('l') {
                said.drain(k + 1..k + 3);
            } else if at(k) == Some('\u{140}') && at(k + 1) == Some('l') {
                said.remove(k);
            }
            k += 1;
        }
        let chars: Vec<char> = said.iter().map(|x| x.0).collect();
        let spans = text::word_spans(&chars);
        let ws: Vec<String> = spans.iter().map(|&(a, b)| chars[a..b].iter().collect()).collect();
        let mut toks = Vec::new();
        for w in &ws {
            toks.push(tongue.typed(w, region, BEAMS)?.into_iter().next().map_or(Vec::new(), |(ids, _)| ids));
        }
        let alone: Vec<usize> = toks.iter().map(Vec::len).collect();
        between(&ws, &mut toks, &tongue.lang);
        let fr = tongue.lang == "fr";
        let schwa = crate::spot::phones::inventory().schwa;
        let mut out: Vec<Spoken> = Vec::new();
        for (i, ids) in toks.iter().enumerate() {
            let mut sounds: Vec<(u32, bool)> = ids.iter().enumerate().map(|(j, &x)| (x, fr && (x == schwa || j >= alone[i]))).collect();
            // before an h, the liaison is as likely as not
            if let (true, Some(next), Some(&p)) = (fr, ws.get(i + 1), toks.get(i + 1).and_then(|n| n.first())) {
                let next = text::lower(next);
                if let (Some(l), true) = (fr_liaison(&text::lower(&ws[i])), !sounds.is_empty() && next.starts_with('h') && vowel(p) && !FR_H_ASPIRE.contains(&next.as_str())) {
                    sounds.extend(to_ids(l, "fr").unwrap_or_default().into_iter().map(|x| (x, true)));
                }
            }
            sounds.dedup_by_key(|x| x.0);
            if sounds.is_empty() {
                continue;
            }
            let (a, b) = spans[i];
            let first = said[a..b].iter().map(|x| piece[x.1.min(piece.len() - 1)]).min().expect("a word has letters");
            let last = said[a..b].iter().map(|x| piece[x.2.max(1) - 1]).max().expect("a word has letters");
            match out.last_mut() {
                Some(o) if first <= o.last => {
                    o.last = o.last.max(last);
                    let held = o.sounds.last().map(|x| x.0) == sounds.first().map(|x| x.0);
                    o.sounds.extend(sounds.into_iter().skip(usize::from(held)));
                }
                _ => out.push(Spoken { first, last, sounds }),
            }
        }
        Ok((pieces, out))
    }

    fn read(&mut self, t: &str, lang: &str, max: usize, keep: impl Fn(&Pronunciation, usize) -> bool, forms: bool) -> Result<Vec<Pronunciation>, Error> {
        let (tongue, region) = self.pick(lang)?;
        let spoken = text::spoken_with(t, lang, Some(&tongue.nouns));
        let mut ws = typed_words(&spoken);
        let forms = forms && tongue.lang == "fr";
        if forms {
            ws = ws.into_iter().flat_map(|w| if w.contains('-') && w.split('-').all(|p| FR_NUMBERS.contains(&p)) { w.split('-').map(String::from).collect() } else { vec![w] }).collect();
        }
        let mut per: Vec<Vec<Pronunciation>> = Vec::new();
        for w in &ws {
            per.push(tongue.typed(w, region, BEAMS)?.into_iter().map(|(ids, p)| Pronunciation { ipa: String::new(), ids, p }).enumerate().filter(|(i, v)| keep(v, *i)).map(|(_, v)| v).collect());
        }
        if forms {
            let first: Vec<Option<u32>> = per.iter().map(|vs| vs.first().and_then(|v| v.ids.first().copied())).collect();
            for i in 0..ws.len() {
                let Some(top) = per[i].first().cloned() else { continue };
                let mut more = fr_forms(&ws, &first, i);
                let lower = text::lower(&ws[i]);
                if let (Some(l), Some(next), Some(Some(p))) = (fr_liaison(&lower), ws.get(i + 1), first.get(i + 1)) {
                    if text::lower(next).starts_with('h') && vowel(*p) && !FR_H_ASPIRE.contains(&text::lower(next).as_str()) {
                        let mut ids = top.ids.clone();
                        ids.extend(to_ids(l, "fr").unwrap_or_default());
                        more.push(ids);
                    }
                }
                for ids in more {
                    if !ids.is_empty() && !per[i].iter().any(|v| v.ids == ids) {
                        per[i].push(Pronunciation { ipa: String::new(), ids, p: top.p });
                    }
                }
            }
        }
        let mut out: Vec<(Vec<Vec<u32>>, f64)> = vec![(Vec::new(), 1.0)];
        for vs in &per {
            let mut next: Vec<(Vec<Vec<u32>>, f64)> = out
                .iter()
                .flat_map(|(a, p)| {
                    vs.iter().map(move |v| {
                        let mut words = a.clone();
                        words.push(v.ids.clone());
                        (words, p * v.p)
                    })
                })
                .collect();
            js::sort(&mut next, |a, b| a.1 > b.1);
            next.truncate(max);
            out = next;
        }
        let mut found: Vec<Pronunciation> = Vec::new();
        for (mut words, p) in out {
            between(&ws, &mut words, &tongue.lang);
            let mut ids: Vec<u32> = words.concat();
            ids.dedup();
            if ids.is_empty() {
                continue;
            }
            match found.iter_mut().find(|f| f.ids == ids) {
                Some(f) => f.p += p,
                None => found.push(Pronunciation { ipa: to_ipa(&ids), ids, p }),
            }
        }
        js::sort(&mut found, |a, b| a.p > b.p);
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(s: &str) -> Vec<u32> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    // ALKOVE_LEX_DIR: the Lex files with their data and sdk_vectors.tsv (lab/tse/lex/sdk_vectors.py); without it, nothing to check
    #[test]
    fn reads_as_the_labels() {
        let Ok(dir) = std::env::var("ALKOVE_LEX_DIR") else { return };
        let dir = std::path::PathBuf::from(dir);
        let text = std::fs::read_to_string(dir.join("sdk_vectors.tsv")).unwrap();
        let mut lexes: HashMap<String, Lex> = HashMap::new();
        let (mut words, mut phrases, mut wrong) = (0, 0, Vec::new());
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let (kind, lang, what) = (f[0], f[1], f[2]);
            let lex = lexes.entry(lang.to_string()).or_insert_with(|| Lex::new(&Arc::new(Model::load(&std::fs::read(dir.join(format!("alkove-lex-{lang}.alk"))).unwrap()).unwrap())).unwrap());
            if kind == "W" {
                words += 1;
                let want: Vec<(Vec<u32>, f64)> =
                    f.get(3).filter(|s| !s.is_empty()).map_or(Vec::new(), |s| s.split('|').map(|r| r.rsplit_once(':').map(|(i, p)| (ids(i), p.parse().unwrap())).unwrap()).collect());
                let got = lex.word(what, lang).unwrap();
                let same = got.len() == want.len() && got.iter().zip(&want).all(|(g, (i, p))| g.ids == *i && (g.p - p).abs() <= 1e-4 * p.max(1e-9) + 1e-12);
                if !same {
                    wrong.push(format!("{lang} word {what}: {:?} vs {want:?}", got.iter().map(|g| (&g.ids, g.p)).collect::<Vec<_>>()));
                }
            } else {
                phrases += 1;
                let mut want = ids(f.get(3).copied().unwrap_or(""));
                want.dedup();
                let got = lex.phonemize(what, lang, 1, |_, i| i == 0).unwrap();
                if got.first().map(|g| &g.ids) != Some(&want) {
                    wrong.push(format!("{lang} phrase {what}: {:?} vs {want:?}", got.first().map(|g| &g.ids)));
                }
            }
        }
        assert!(wrong.is_empty(), "{} of {words} words and {phrases} phrases differ:\n{}", wrong.len(), wrong.join("\n"));
    }
}
