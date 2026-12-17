use std::collections::HashMap;
use std::sync::Arc;

use alkove_engine::Model;

use super::Meta;
use crate::lex::Lex;
use crate::spot::phones;
use crate::text::{nfc, spoken_with, Nouns};
use crate::Error;

const LIAISON: [(&str, &str); 3] = [
    (
        "z",
        "les des ces mes tes ses nos vos leurs aux nous vous ils elles très plusieurs quelques chez dans sans sous deux trois cents vingts \
         petits petites grands grandes gros grosses bons bonnes beaux belles autres mêmes certains certaines quels quelles toutes mauvais \
         nouveaux vieux divers premiers premières derniers dernières prochains prochaines anciens anciennes différents différentes nombreux nombreuses",
    ),
    ("n", "un aucun mon ton son on en rien bien"),
    ("t", "est c'est dont quand tout petit grand quant vingt cent"),
];
const DENASAL: &str = "bon certain prochain ancien moyen plein divin vain soudain lointain humain";
const TOUS_TU: &str = "les ces mes tes ses nos vos leurs ceux celles deux trois quatre cinq six sept huit neuf dix cas côtés genres publics risques sens terrains frais points temps";
const TOUS_Z: &str = "azimuts égards âges horizons";
const NO_LIAISON: &str = "et ou oui onze onzième huit huitième";
const H_ASPIRE: &str = "hache haie haine hall halte hamac hamburger hameau hanche handicap hangar hanter harceler hardi hareng haricot haricots harpe hasard hâte hausse haut haute \
     hauts hautes hauteur havre hennir hérisser hérisson hernie héron héros hêtre heurter hibou hideux hiérarchie hisser hockey hollande hollandais homard hongrie hongrois \
     honte honteux hors hotte houle housse huer hublot huit huitième hurler hutte hyène hachis hachoir hachée hachées haché hachés hamburgers handball harissa houmous";
const NUMBERS: &str = "un une deux trois quatre cinq six sept huit neuf dix onze douze treize quatorze quinze seize vingt vingts trente quarante cinquante soixante cent cents mille et";
const AFTER_NUMBER: &str = "et ou où à au aux avec en entre après avant y il ils elle elles on est a ont un une onze de du des pour par sur contre puis mais ni que qui ne se égale égal";
const ER_LOANS: &str = "checker booster liker forwarder debugger uploader downloader merger updater spammer";
const DETERMINERS: &str = "le la les un une du des au aux ce cet mon ton son notre votre leur l'";
const PUNCT: &str = " ,.?!;:-";
// a space inside a word's ids, which dedup never merges across
const BREAK: u32 = u32::MAX;
const VOWELS: u32 = 27;
const MAGIC: &[u8] = b"BRD1";

pub(super) struct Front {
    dict: HashMap<String, (bool, Vec<u32>)>,
    lex: Lex,
    nouns: Nouns,
    cache: HashMap<String, (bool, Vec<u32>)>,
    liaison: HashMap<&'static str, usize>,
    ph: [u32; 6],
    oral: Vec<(u32, u32)>,
    by_word: HashMap<String, u8>,
    by_phones: HashMap<Vec<u32>, u8>,
    lex_phones: Vec<i32>,
    lex_marks: Vec<i32>,
}

fn has(list: &str, w: &str) -> bool {
    list.split_whitespace().any(|x| x == w)
}

fn number(w: &str) -> bool {
    let parts: Vec<&str> = w.split('-').collect();
    parts.iter().enumerate().all(|(k, p)| has(NUMBERS, p) || (k == parts.len() - 1 && k > 0 && p.ends_with("ième")))
}

fn punct(c: char) -> Option<usize> {
    let c = match c {
        '…' => '.',
        '—' | '–' => '-',
        c => c,
    };
    PUNCT.chars().skip(1).position(|p| p == c).map(|i| i + 1)
}

// a bracket is said as a comma, unless its gap has a mark of its own
fn marks(sep: &str) -> Vec<usize> {
    let own: Vec<usize> = sep.chars().filter_map(punct).collect();
    if own.is_empty() && sep.contains(['(', ')', '[', ']']) {
        return punct(',').into_iter().collect();
    }
    own
}

fn dedup(mut ids: Vec<u32>) -> Vec<u32> {
    ids.dedup();
    ids
}

fn vowel(i: u32) -> bool {
    (1..=VOWELS).contains(&i)
}

fn caps(w: &str) -> bool {
    w.chars().filter(|c| c.is_alphabetic()).count() >= 2 && w.to_uppercase() == w && w.to_lowercase() != w
}

fn id(s: &str) -> Result<u32, Error> {
    phones::to_ids(s, "fr").and_then(|v| v.first().copied()).ok_or(Error::Model("tts: a French phoneme Lex lacks"))
}

// the written words, as the stress table names them
fn written(text: &str) -> Vec<String> {
    let cs: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < cs.len() {
        if !cs[i].is_alphabetic() {
            i += 1;
            continue;
        }
        let mut w = String::new();
        while i < cs.len() && cs[i].is_alphabetic() {
            w.push(cs[i]);
            i += 1;
            if i + 1 < cs.len() && matches!(cs[i], '\'' | '’' | '-') && cs[i + 1].is_alphabetic() {
                w.push(cs[i]);
                i += 1;
            }
        }
        out.push(w.to_lowercase().replace('’', "'"));
    }
    out
}

impl Front {
    pub(super) fn new(model: &Model, lex: &Arc<Model>, meta: &Meta) -> Result<Front, Error> {
        let bytes = model.data("dict").ok_or(Error::Model("tts: no dictionary"))?;
        let bad = || Error::Model("tts: dictionary truncated");
        if !bytes.starts_with(MAGIC) {
            return Err(Error::Model("tts: dictionary of another kind"));
        }
        let n = u32::from_le_bytes(bytes.get(4..8).ok_or_else(bad)?.try_into().map_err(|_| bad())?) as usize;
        let genders = std::str::from_utf8(bytes.get(8..8 + n).ok_or_else(bad)?).map_err(|_| bad())?;
        let (mut dict, mut prev, mut at) = (HashMap::new(), Vec::<u8>::new(), 8 + n);
        while at < bytes.len() {
            let (shared, rest) = (bytes[at] as usize, *bytes.get(at + 1).ok_or_else(bad)? as usize);
            let mut w = prev.get(..shared).ok_or_else(bad)?.to_vec();
            w.extend(bytes.get(at + 2..at + 2 + rest).ok_or_else(bad)?);
            at += 2 + rest;
            let head = *bytes.get(at).ok_or_else(bad)?;
            let n = (head & 63) as usize;
            let ids = bytes.get(at + 1..at + 1 + n).ok_or_else(bad)?.iter().map(|&b| b as u32).collect();
            at += 1 + n;
            dict.insert(String::from_utf8(w.clone()).map_err(|_| bad())?, (head >> 7 == 1, ids));
            prev = w;
        }
        let liaison = LIAISON.iter().enumerate().flat_map(|(c, &(_, ws))| ws.split_whitespace().map(move |w| (w, c))).collect();
        let mut ph = [0; 6];
        for (i, c) in ["s", "z", "t", "n", "f", "v"].iter().enumerate() {
            ph[i] = id(c)?;
        }
        let oral = vec![(id("ɔ̃")?, id("ɔ")?), (id("ɛ̃")?, id("ɛ")?), (id("ɑ̃")?, id("a")?)];
        let table = std::str::from_utf8(model.data("stress").ok_or(Error::Model("tts: no stress table"))?).map_err(|_| Error::Model("tts: stress table not UTF-8"))?;
        let (mut by_word, mut by_phones) = (HashMap::new(), HashMap::new());
        for line in table.lines() {
            let mut f = line.split('\t');
            let (Some(kind), Some(key), Some(v)) = (f.next(), f.next(), f.next().and_then(|v| v.parse::<u8>().ok())) else { continue };
            if kind == "p" {
                if let Some(ids) = key.split(' ').map(|s| meta.names.iter().position(|n| n == s).map(|i| i as u32)).collect::<Option<Vec<u32>>>() {
                    by_phones.insert(ids, v);
                }
            } else {
                by_word.insert(key.to_string(), v);
            }
        }
        if meta.lex_marks.len() != PUNCT.chars().count() {
            return Err(Error::Model("tts: marks of another count"));
        }
        let (lex_phones, lex_marks) = (meta.lex_phones.clone(), meta.lex_marks.clone());
        Ok(Front { dict, lex: Lex::new(lex)?, nouns: Nouns::parse(genders), cache: HashMap::new(), liaison, ph, oral, by_word, by_phones, lex_phones, lex_marks })
    }

    fn word(&mut self, typed: &str) -> Option<(bool, Vec<u32>)> {
        if let Some(v) = self.cache.get(typed) {
            return Some(v.clone());
        }
        let w = typed.to_lowercase();
        let got = self
            .dict
            .get(typed)
            .cloned()
            .or_else(|| if caps(typed) || typed.chars().count() == 1 && typed.chars().all(char::is_uppercase) { self.lex_word(typed) } else { None })
            .or_else(|| self.dict.get(&w).cloned())
            .or_else(|| self.compound(&w))
            .or_else(|| self.pieces(&w))
            .or_else(|| self.lex_word(&w))?;
        self.cache.insert(typed.to_string(), got.clone());
        Some(got)
    }

    fn part(&mut self, w: &str) -> Option<(bool, Vec<u32>)> {
        self.dict.get(w).cloned().or_else(|| self.lex_word(w))
    }

    fn compound(&mut self, w: &str) -> Option<(bool, Vec<u32>)> {
        let parts: Vec<&str> = w.split('-').collect();
        if parts.len() < 2 || !number(w) {
            return None;
        }
        let [s, z, t, ..] = self.ph;
        let (mut flag, mut ids) = (false, Vec::new());
        for (k, &part) in parts.iter().enumerate() {
            let (f, mut i) = self.part(part)?;
            match (part, parts.get(k + 1)) {
                ("vingt", Some(_)) if k == 0 || parts[k - 1] != "quatre" => i.push(t),
                ("dix", Some(&("huit" | "neuf" | "huitième" | "neuvième"))) => {
                    if i.last() == Some(&s) {
                        i.pop();
                    }
                    i.push(z);
                }
                _ => {}
            }
            if k == 0 {
                flag = f;
            } else if ids.last().is_some_and(|&l| i.first() == Some(&l) && vowel(l)) {
                ids.push(BREAK);
            }
            ids.extend(i);
        }
        Some((flag, dedup(ids)))
    }

    fn lex_word(&mut self, w: &str) -> Option<(bool, Vec<u32>)> {
        let p = self.lex.word(w, "fr").ok()?.into_iter().next()?;
        let ids = dedup(phones::to_ids(&p.ipa, "fr")?);
        Some((ids.first().is_some_and(|&i| vowel(i)), ids))
    }

    fn pieces(&mut self, w: &str) -> Option<(bool, Vec<u32>)> {
        if !w.contains(['\'', '-']) {
            return None;
        }
        let mut parts: Vec<(String, bool)> = Vec::new();
        let (mut cur, mut hyphen) = (String::new(), false);
        for c in w.chars() {
            if c == '\'' {
                cur.push(c);
                parts.push((std::mem::take(&mut cur), hyphen));
                hyphen = false;
            } else if c == '-' {
                if !cur.is_empty() {
                    parts.push((std::mem::take(&mut cur), hyphen));
                }
                hyphen = true;
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            parts.push((cur, hyphen));
        }
        let [_, z, t, ..] = self.ph;
        let (mut flag, mut ids): (bool, Vec<u32>) = (false, Vec::new());
        for (k, (p, hyphen)) in parts.iter().enumerate() {
            let tr = p.trim_end_matches('\'');
            let (f, i) = self.dict.get(p.as_str()).or_else(|| self.dict.get(tr)).cloned().or_else(|| self.lex_word(p))?;
            if k == 0 {
                flag = f;
            } else if *hyphen && f && ids.last().is_some_and(|&l| vowel(l)) {
                match parts[k - 1].0.chars().last() {
                    Some('s' | 'x' | 'z') => ids.push(z),
                    Some('t' | 'd') => ids.push(t),
                    _ => {}
                }
            }
            if ids.last().is_some_and(|&l| i.first() == Some(&l) && vowel(l)) {
                ids.push(BREAK);
            }
            ids.extend(i);
        }
        Some((flag, dedup(ids)))
    }

    /// Written text -> the model's symbols and their stress, empty when there is nothing to say.
    pub(super) fn phonemize(&mut self, text: &str, meta: &Meta) -> (Vec<u32>, Vec<u32>) {
        let said = spoken_with(&nfc(text).replace('’', "'"), "fr", Some(&self.nouns));
        let toks = self.said(&said);
        let syms = self.layout(&toks, meta);
        let stress = self.stress(&syms, text, meta);
        (syms, stress)
    }

    // the spoken form -> words, liaisons and marks as the model's symbols (-1 where it has none)
    fn said(&mut self, said: &str) -> Vec<i32> {
        let chars: Vec<char> = said.chars().collect();
        let (mut typed, mut seps) = (Vec::new(), Vec::new());
        let (mut i, mut sep) = (0, String::new());
        while i < chars.len() {
            if chars[i].is_alphabetic() {
                let mut w = String::new();
                while i < chars.len() && chars[i].is_alphabetic() {
                    w.push(chars[i]);
                    i += 1;
                    if i + 1 < chars.len() && (chars[i] == '\'' || chars[i] == '-') && chars[i + 1].is_alphabetic() {
                        w.push(chars[i]);
                        i += 1;
                    }
                }
                if i < chars.len() && chars[i] == '\'' {
                    w.push('\'');
                    i += 1;
                }
                seps.push(std::mem::take(&mut sep));
                typed.push(w);
            } else {
                sep.push(chars[i]);
                i += 1;
            }
        }
        seps.push(sep);
        let words: Vec<String> = typed.iter().map(|w| w.to_lowercase()).collect();
        let mut prons: Vec<(bool, Vec<u32>)> = typed.iter().map(|w| self.word(w).unwrap_or((false, Vec::new()))).collect();
        let [s, z, t, n, f, v] = self.ph;
        let er = phones::to_ids("œʁ", "fr").unwrap_or_default();
        let e = phones::to_ids("e", "fr").and_then(|x| x.first().copied()).unwrap_or(0);
        for k in 0..words.len() {
            let w = words[k].as_str();
            let prev = k.checked_sub(1).map(|j| words[j].rsplit('\'').find(|x| !x.is_empty()).map_or(words[j].as_str(), |x| x));
            if has(ER_LOANS, w) && prev.is_some_and(|d| has(DETERMINERS, d) || words[k - 1].ends_with("l'")) && prons[k].1.last() == Some(&e) {
                prons[k].1.pop();
                prons[k].1.extend(&er);
            }
        }
        for k in 0..words.len() {
            let next = words.get(k + 1).filter(|_| seps[k + 1].trim().is_empty()).map(String::as_str);
            let linkable = next.is_some_and(|nw| prons[k + 1].0 && !has(H_ASPIRE, nw) && !has(H_ASPIRE, nw.trim_end_matches(['s', 'x'])) && !has(NO_LIAISON, nw));
            let w = words[k].as_str();
            let last = w.rfind('-').map_or(w, |i| &w[i + 1..]);
            let ids = &mut prons[k].1;
            if number(w) {
                let group = next.filter(|nw| !has(AFTER_NUMBER, nw));
                let cent_un = last == "cent" && matches!(next, Some("un" | "une" | "onze" | "unième"));
                match last {
                    "six" | "dix" => {
                        if ids.last() == Some(&s) {
                            ids.pop();
                        }
                        match group {
                            None => ids.push(s),
                            Some(_) if linkable => ids.push(z),
                            _ => {}
                        }
                    }
                    "huit" if group.is_some() && !linkable && !next.is_some_and(|nw| has(H_ASPIRE, nw)) && ids.last() == Some(&t) => {
                        ids.pop();
                    }
                    "neuf" if matches!(group, Some("ans" | "heures" | "hommes")) && ids.last() == Some(&f) => {
                        ids.pop();
                        ids.push(v);
                    }
                    "vingt" if (next == Some("et") || linkable) && !w.starts_with("quatre-") => ids.push(t),
                    "deux" | "trois" | "vingts" | "cents" if group.is_some() && linkable => ids.push(z),
                    "cent" if group.is_some() && linkable && !cent_un => ids.push(t),
                    "un" if group.is_some() && linkable => ids.push(n),
                    _ => {}
                }
            } else if w == "tous" {
                if next.is_some_and(|nw| has(TOUS_Z, nw)) {
                    ids.push(z);
                } else if !next.is_some_and(|nw| has(TOUS_TU, nw)) && ids.last() != Some(&s) {
                    ids.push(s);
                }
            } else if has(DENASAL, w) && linkable {
                if let Some(o) = ids.last().and_then(|l| self.oral.iter().find(|(n, _)| n == l)).map(|(_, o)| *o) {
                    ids.pop();
                    ids.push(o);
                    ids.push(n);
                }
            } else if let Some(&c) = self.liaison.get(w) {
                if linkable {
                    let link = [z, n, t][c];
                    if ids.last() == Some(&s) && link == z {
                        ids.pop();
                    }
                    ids.push(link);
                }
            }
            *ids = dedup(std::mem::take(ids));
        }
        let (lp, lm) = (&self.lex_phones, &self.lex_marks);
        let mut all = Vec::new();
        for (k, (_, ids)) in prons.iter().enumerate() {
            if k > 0 {
                let alone = words.len() == k + 1 || !seps[k + 1].trim().is_empty();
                // « cent un »: the first model read it apart, after a short silence, which the model's symbols drop
                if !(alone && matches!(words[k].as_str(), "un" | "une") && words[k - 1].rsplit('-').next() == Some("cent") && seps[k].trim().is_empty()) {
                    all.extend(marks(&seps[k]).into_iter().map(|c| lm[c]));
                    all.push(lm[0]);
                }
            }
            all.extend(ids.iter().map(|&i| if i == BREAK { lm[0] } else { lp.get(i as usize).copied().unwrap_or(-1) }));
        }
        all.extend(seps[words.len()].chars().filter_map(punct).map(|c| lm[c]));
        all
    }

    // no space beside a mark, nor at the ends, one dash in a row, between the start and end symbols
    fn layout(&self, toks: &[i32], m: &Meta) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        for &t in toks {
            if t < 0 {
                continue;
            }
            let t = t as u32;
            if t == m.space && out.last().is_none_or(|&l| m.punct.contains(&l) || l == m.space) {
                continue;
            }
            if m.punct.contains(&t) && out.last() == Some(&m.space) {
                out.pop();
            }
            if t == m.dash && out.last() == Some(&m.dash) {
                continue;
            }
            out.push(t);
        }
        while out.last() == Some(&m.space) {
            out.pop();
        }
        if out.is_empty() {
            return out;
        }
        [vec![m.bos], out, vec![m.eos]].concat()
    }

    // each word's usual stress (by its written form, else its phonemes), 1 before a mark, on its last full vowel
    fn stress(&self, syms: &[u32], text: &str, m: &Meta) -> Vec<u32> {
        let brk = |s: u32| m.punct.contains(&s) || s == m.space || s == m.bos || s == m.eos;
        let mut words: Vec<Vec<usize>> = Vec::new();
        let mut cur = Vec::new();
        for (i, &s) in syms.iter().enumerate() {
            if brk(s) {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            } else {
                cur.push(i);
            }
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        let names = written(text);
        let names = (names.len() == words.len()).then_some(names);
        let mut out = vec![0; syms.len()];
        for (k, w) in words.iter().enumerate() {
            let mut value = match &names {
                Some(n) => self.by_word.get(&n[k]).copied().unwrap_or(1),
                None => self.by_phones.get(&w.iter().map(|&i| syms[i]).collect::<Vec<_>>()).copied().unwrap_or(1),
            };
            let after = syms.get(w[w.len() - 1] + 1).copied().unwrap_or(m.eos);
            if m.punct.contains(&after) || after == m.eos {
                value = 1;
            }
            let full: Vec<usize> = w.iter().copied().filter(|&i| m.full_vowels.contains(&syms[i]) && syms[i] != m.schwa).collect();
            let full = if full.is_empty() { w.iter().copied().filter(|&i| m.full_vowels.contains(&syms[i])).collect() } else { full };
            if value > 0 {
                if let Some(&i) = full.last() {
                    out[i] = value as u32;
                }
            }
        }
        out
    }
}
