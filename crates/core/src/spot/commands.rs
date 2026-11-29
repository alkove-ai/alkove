use super::phones::{inventory, to_ids, to_ipa};
use super::search::{Graph, NEG};
use super::CLASSES;
use crate::lex::Lex;
use crate::math::{exp, ln};
use crate::value::{obj, Value};
use crate::{js, Error};

// filler around the phrase: a blank frame is free, another frame costs its blank's distance to the best label, at most λ
pub const LAMBDA: f64 = 8.0;
// a speech frame spent off the phrase's sounds, in the filler or a blank of the phrase, costs μ more: a short phrase no longer wins by leaving the speech it does not explain to cheap blanks
pub const MU: f64 = 3.0;
// the best phrase is taken when it leads the best phrase of another command by this much per frame
pub const GAP: f64 = 0.25;
const READINGS: usize = 8;
const MAX_PHRASES: usize = 20_000;
const NUMBERS: std::ops::RangeInclusive<u32> = 1..=99;

// an app's command: its id and the ways to say it, with {number} (1 to 99) and {list} slots
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub id: String,
    pub phrases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub name: String,
    pub value: String,
    pub number: Option<u32>,
}

#[derive(Debug, Clone)]
struct Phrase {
    command: usize,
    text: String,
    slots: Vec<Slot>,
}

struct Reading {
    phrase: usize,
    ids: Vec<u32>,
    graph: Graph,
}

// the commands of one language, read by Lex as people say them
pub struct Commands {
    pub lang: String,
    ids: Vec<String>,
    phrases: Vec<Phrase>,
    readings: Vec<Reading>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub id: String,
    pub phrase: String,
    pub slots: Vec<Slot>,
    // the path's log-likelihood ratio per frame (0 = perfect)
    pub score: f64,
    // how far it leads the best phrase of another command, per frame
    pub gap: f64,
}

// a template's pieces: text, or a slot's name
fn pieces(t: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut rest = t;
    while let Some(a) = rest.find('{') {
        let Some(b) = rest[a..].find('}') else { break };
        if a > 0 {
            out.push((false, rest[..a].to_string()));
        }
        out.push((true, rest[a + 1..a + b].trim().to_string()));
        rest = &rest[a + b + 1..];
    }
    if !rest.is_empty() {
        out.push((false, rest.to_string()));
    }
    out
}

// every text a template stands for, with its slots' values
fn expand(t: &str, lists: &[(String, Vec<String>)]) -> Result<Vec<(String, Vec<Slot>)>, Error> {
    let mut out: Vec<(String, Vec<Slot>)> = vec![(String::new(), Vec::new())];
    for (slot, piece) in pieces(t) {
        if !slot {
            out.iter_mut().for_each(|(s, _)| s.push_str(&piece));
            continue;
        }
        let values: Vec<Slot> = if piece == "number" {
            NUMBERS.map(|n| Slot { name: piece.clone(), value: n.to_string(), number: Some(n) }).collect()
        } else {
            let list = lists.iter().find(|(k, _)| *k == piece).ok_or_else(|| Error::Type(format!("commands.slot: no list named {piece}")))?;
            list.1.iter().map(|v| Slot { name: piece.clone(), value: v.clone(), number: None }).collect()
        };
        out = out
            .into_iter()
            .flat_map(|(s, slots)| {
                values.iter().map(move |v| {
                    let mut s2 = s.clone();
                    s2.push_str(&v.value);
                    let mut sl = slots.clone();
                    sl.push(v.clone());
                    (s2, sl)
                })
            })
            .collect();
        if out.len() > MAX_PHRASES {
            return Err(Error::Range(format!("commands.size: \"{t}\" stands for more than {MAX_PHRASES} phrases")));
        }
    }
    Ok(out)
}

impl Commands {
    pub fn compile(commands: &[Command], lists: &[(String, Vec<String>)], lang: &str, lex: &mut Lex) -> Result<Commands, Error> {
        let mut c = Commands { lang: lang.to_string(), ids: Vec::new(), phrases: Vec::new(), readings: Vec::new() };
        for cmd in commands {
            let k = c.ids.len();
            c.ids.push(cmd.id.clone());
            for t in &cmd.phrases {
                for (text, slots) in expand(t, lists)? {
                    let p = c.phrases.len();
                    for r in lex.spoken_readings(&text, lang, READINGS)? {
                        if !r.ids.is_empty() && !c.readings.iter().any(|o| o.phrase == p && o.ids == r.ids) {
                            c.readings.push(Reading { phrase: p, graph: Graph::new(&r.ids, lang), ids: r.ids });
                        }
                    }
                    c.phrases.push(Phrase { command: k, text: text.trim().to_string(), slots });
                }
                if c.phrases.len() > MAX_PHRASES {
                    return Err(Error::Range(format!("commands.size: more than {MAX_PHRASES} phrases")));
                }
            }
        }
        Ok(c)
    }

    pub fn len(&self) -> usize {
        self.phrases.len()
    }

    // what crosses to a binding and back: { alkove: 'commands', lang, commands: [{ id, phrases: [{ text, slots: [{ name, value, number? }], readings: [ipa] }] }] }
    pub fn to_value(&self) -> Value {
        let commands = (0..self.ids.len())
            .map(|k| {
                let phrases = (0..self.phrases.len())
                    .filter(|&p| self.phrases[p].command == k)
                    .map(|p| {
                        let ph = &self.phrases[p];
                        let slots = ph.slots.iter().map(|s| match s.number {
                            Some(n) => obj([("name", s.name.as_str().into()), ("value", s.value.as_str().into()), ("number", (n as f64).into())]),
                            None => obj([("name", s.name.as_str().into()), ("value", s.value.as_str().into())]),
                        });
                        let readings = self.readings.iter().filter(|r| r.phrase == p).map(|r| Value::from(to_ipa(&r.ids).as_str()));
                        obj([("text", ph.text.as_str().into()), ("slots", Value::Arr(slots.collect())), ("readings", Value::Arr(readings.collect()))])
                    })
                    .collect();
                obj([("id", self.ids[k].as_str().into()), ("phrases", Value::Arr(phrases))])
            })
            .collect();
        obj([("alkove", "commands".into()), ("lang", self.lang.as_str().into()), ("commands", Value::Arr(commands))])
    }

    pub fn from_value(v: &Value) -> Result<Commands, Error> {
        let bad = || Error::Type("not Alkove commands".into());
        if v.get("alkove").and_then(Value::str) != Some("commands") {
            return Err(bad());
        }
        let lang = v.get("lang").and_then(Value::str).ok_or_else(bad)?.to_string();
        let mut c = Commands { lang: lang.clone(), ids: Vec::new(), phrases: Vec::new(), readings: Vec::new() };
        for cmd in v.get("commands").and_then(Value::arr).ok_or_else(bad)? {
            let k = c.ids.len();
            c.ids.push(cmd.get("id").and_then(Value::str).ok_or_else(bad)?.to_string());
            for ph in cmd.get("phrases").and_then(Value::arr).ok_or_else(bad)? {
                let p = c.phrases.len();
                let slots = ph.get("slots").and_then(Value::arr).unwrap_or(&[]).iter().map(|s| Slot {
                    name: s.get("name").and_then(Value::str).unwrap_or("").to_string(),
                    value: s.get("value").and_then(Value::str).unwrap_or("").to_string(),
                    number: s.get("number").and_then(Value::num).map(|n| n as u32),
                });
                c.phrases.push(Phrase { command: k, text: ph.get("text").and_then(Value::str).ok_or_else(bad)?.to_string(), slots: slots.collect() });
                for r in ph.get("readings").and_then(Value::arr).ok_or_else(bad)? {
                    let ids = to_ids(r.str().ok_or_else(bad)?, &lang).unwrap_or_default();
                    if !ids.is_empty() {
                        c.readings.push(Reading { phrase: p, graph: Graph::new(&ids, &lang), ids });
                    }
                }
            }
        }
        Ok(c)
    }

    // phrase i's text and its command's id, in the order `scores` gives them
    pub fn phrase(&self, i: usize) -> (&str, &str) {
        (&self.phrases[i].text, &self.ids[self.phrases[i].command])
    }

    pub fn readings(&self) -> usize {
        self.readings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.phrases.is_empty()
    }

    // each phrase's best path over the whole utterance: `logp` one top's frames, `speech` the speech head on the same frames
    pub fn scores(&self, logp: &[Vec<f32>], speech: &[f32]) -> Vec<f64> {
        let t_len = logp.len().min(speech.len());
        let inv = inventory();
        let mut blank = vec![0.0; t_len];
        let mut em = vec![0.0; t_len * CLASSES];
        let mut cum = vec![0.0; t_len + 1];
        for t in 0..t_len {
            let f = &logp[t];
            let best = f.iter().fold(f64::NEG_INFINITY, |a, &x| js::max(a, x as f64));
            let sp = if speech[t] > 0.5 { MU } else { 0.0 };
            blank[t] = f[0] as f64 - best - sp;
            for id in 1..CLASSES {
                let p: f64 = inv.same[id - 1].iter().map(|&k| exp(f[k as usize] as f64)).sum();
                em[t * CLASSES + id] = ln(js::max(p, 1e-10)) - best;
            }
            cum[t + 1] = cum[t] + js::max(f[0] as f64 - best, -LAMBDA) - sp;
        }
        let mut out = vec![NEG; self.phrases.len()];
        let (mut v, mut nv) = (Vec::new(), Vec::new());
        for r in &self.readings {
            let s_len = r.graph.allow.len();
            v.clear();
            v.resize(s_len, NEG);
            nv.resize(s_len, NEG);
            let mut best = NEG;
            for t in 0..t_len {
                v[0] = js::max(v[0], cum[t]);
                for s in 0..s_len {
                    let mut sc = NEG;
                    for &off in &r.graph.allow[s] {
                        if s >= off && v[s - off] > sc {
                            sc = v[s - off];
                        }
                    }
                    nv[s] = if sc <= NEG / 2.0 { NEG } else { sc + if s % 2 == 1 { em[t * CLASSES + r.ids[(s - 1) / 2] as usize] } else { blank[t] } };
                }
                std::mem::swap(&mut v, &mut nv);
                let end = r.graph.ends.iter().fold(NEG, |a, &e| js::max(a, v[e]));
                if end > NEG / 2.0 {
                    best = js::max(best, end + cum[t_len] - cum[t + 1]);
                }
            }
            out[r.phrase] = js::max(out[r.phrase], best);
        }
        out
    }

    // the best phrase, and its lead over the best phrase of another command (the second phrase when there is one command)
    pub fn decode(&self, logp: &[Vec<f32>], speech: &[f32]) -> Option<Heard> {
        let t_len = logp.len().min(speech.len());
        if t_len == 0 || self.phrases.is_empty() {
            return None;
        }
        let s = self.scores(logp, speech);
        let b = (0..s.len()).fold(0, |a, i| if s[i] > s[a] { i } else { a });
        if s[b] <= NEG / 2.0 {
            return None;
        }
        let one = self.ids.len() == 1;
        let other = (0..s.len()).filter(|&i| i != b && (one || self.phrases[i].command != self.phrases[b].command)).fold(NEG, |a, i| js::max(a, s[i]));
        let n = t_len as f64;
        let p = &self.phrases[b];
        Some(Heard { id: self.ids[p.command].clone(), phrase: p.text.clone(), slots: p.slots.clone(), score: s[b] / n, gap: if other <= NEG / 2.0 { f64::INFINITY } else { (s[b] - other) / n } })
    }
}

// an app's commands as it writes them, compiled per language: { commands: [{ id, phrases: [..] or { <lang>: [..] } }], lists?: { <name>: [..] or { <lang>: [..] } } }; a list of phrases is in the only language of `langs`
pub fn compile_spec(v: &Value, langs: &[String], lex: &mut Lex) -> Result<Vec<Commands>, Error> {
    let bad = |what: &str| Error::Type(format!("commands.spec: {what}"));
    let per_lang = |x: &Value, lang: &str| -> Result<Option<Vec<String>>, Error> {
        let strs = |a: &[Value]| a.iter().map(|s| s.str().map(str::to_string).ok_or_else(|| bad("phrases are strings"))).collect::<Result<Vec<_>, _>>();
        match x {
            Value::Arr(a) if langs.len() == 1 => strs(a).map(Some),
            Value::Arr(_) => Err(bad("phrases as a list need one language; give them per language: { fr: [...], en: [...] }")),
            Value::Obj(_) => x.get(lang).map(|a| strs(a.arr().unwrap_or(&[]))).transpose(),
            _ => Err(bad("phrases are a list, or lists per language")),
        }
    };
    let list = v.get("commands").and_then(Value::arr).ok_or_else(|| bad("no commands"))?;
    let mut out = Vec::new();
    for lang in langs {
        let mut cmds = Vec::new();
        for c in list {
            let id = c.get("id").and_then(Value::str).ok_or_else(|| bad("a command has no id"))?;
            if let Some(phrases) = per_lang(c.get("phrases").unwrap_or(&Value::Null), lang)? {
                cmds.push(Command { id: id.to_string(), phrases });
            }
        }
        let mut lists = Vec::new();
        if let Some(Value::Obj(ls)) = v.get("lists") {
            for (name, vals) in ls {
                if let Some(vals) = per_lang(vals, lang)? {
                    lists.push((name.clone(), vals));
                }
            }
        }
        if !cmds.is_empty() {
            out.push(Commands::compile(&cmds, &lists, lang, lex)?);
        }
    }
    Ok(out)
}

// what an ended utterance gives the app: { type: 'language', lang, p, start, end } when the language head ran, { type: 'command', ... } when a command leads by GAP; times in seconds, `shift` taken from Spot's
pub fn utterance_events(u: &super::Utterance, commands: &[Commands], shift: f64) -> Vec<Value> {
    let mut out = Vec::new();
    let (start, end) = (js::max(0.0, u.from as f64 * super::FRAME - shift), js::max(0.0, u.to as f64 * super::FRAME - shift));
    let said = u.lang();
    if let Some((l, p)) = said {
        out.push(obj([("type", "language".into()), ("lang", l.into()), ("p", js::to_fixed(p, 3).into()), ("start", start.into()), ("end", end.into())]));
    }
    // the commands of the language heard, else of the first language that has some
    let Some(c) = said.and_then(|(l, _)| commands.iter().find(|c| c.lang == l)).or_else(|| commands.first()) else { return out };
    let Some((_, frames)) = u.frames.iter().find(|(l, _)| *l == c.lang) else { return out };
    if let Some(h) = c.decode(frames, &u.speech).filter(|h| h.gap >= GAP) {
        if let Value::Obj(mut f) = h.to_value(&c.lang) {
            f.insert(0, ("type".into(), "command".into()));
            f.push(("start".into(), start.into()));
            f.push(("end".into(), end.into()));
            out.push(Value::Obj(f));
        }
    }
    out
}

impl Heard {
    pub fn to_value(&self, lang: &str) -> Value {
        let slots = self.slots.iter().map(|s| (s.name.clone(), s.number.map_or_else(|| s.value.as_str().into(), |n| (n as f64).into()))).collect::<Vec<(String, Value)>>();
        obj([
            ("id", self.id.as_str().into()),
            ("phrase", self.phrase.as_str().into()),
            ("slots", Value::Obj(slots)),
            ("score", self.score.into()),
            ("gap", (if self.gap.is_finite() { self.gap } else { 1e9 }).into()),
            ("lang", lang.into()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_expand_their_slots() {
        let lists = vec![("room".to_string(), vec!["salon".to_string(), "cuisine".to_string()])];
        let got = expand("allume le {room}", &lists).unwrap();
        assert_eq!(got.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["allume le salon", "allume le cuisine"]);
        let n = expand("{number} minutes", &lists).unwrap();
        assert_eq!(n.len(), 99);
        assert_eq!(n[5].1[0].number, Some(6));
        assert!(expand("allume le {piece}", &lists).is_err());
    }
}
