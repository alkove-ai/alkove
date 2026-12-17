//! Text as it is said, before Lex reads it word by word: numbers, ordinals, times, percentages, currencies, units and common abbreviations in words, for fr en es pt it ca ro de nl pl sv.

use std::collections::HashMap;

use super::{is_letter, is_space, lower};

/// Nouns whose gender is not the language's default, for numbers to agree with them: one « f word » or « n word » a line; « f -ette » a suffix, « m musée » an exception to one.
pub struct Nouns(HashMap<String, char>, Vec<(String, char)>);

impl Nouns {
    pub fn parse(text: &str) -> Nouns {
        let all = text.lines().filter_map(|l| l.split_once(' ')).filter_map(|(g, w)| g.chars().next().map(|g| (w.to_string(), g)));
        let (mut ends, words): (Vec<_>, Vec<_>) = all.partition(|(w, _)| w.starts_with('-') && w.len() > 1);
        ends = ends.into_iter().map(|(w, g)| (w[1..].to_string(), g)).collect();
        ends.sort_by_key(|(w, _)| std::cmp::Reverse(w.chars().count()));
        Nouns(words.into_iter().collect(), ends)
    }

    // the word's own entry, else its longest suffix, a letter longer at least
    fn get(&self, w: &str) -> Option<char> {
        self.0.get(w).copied().or_else(|| self.1.iter().find(|(s, _)| w.ends_with(s.as_str()) && w.chars().count() > s.chars().count() + 1).map(|(_, g)| *g))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum G {
    M,
    F,
    // Romanian neuter: un, două
    N,
}

#[derive(Clone, Copy)]
struct L<'a> {
    lang: &'a str,
    region: &'a str,
    nouns: Option<&'a Nouns>,
}

const MAX: u64 = 999_999_999_999;

pub fn spoken(text: &str, lang: &str) -> String {
    spoken_with(text, lang, None)
}

/// `spoken` with the language's nouns, so that « 1 heure » is read « une heure »
pub fn spoken_with(text: &str, lang: &str, nouns: Option<&Nouns>) -> String {
    let out: String = spoken_from(text, lang, nouns).into_iter().map(|(c, _, _)| c).collect();
    if !known(lang) {
        return out;
    }
    out.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn known(lang: &str) -> bool {
    ["fr", "en", "es", "pt", "it", "ca", "ro", "de", "nl", "pl", "sv"].contains(&lang.split_once('-').map_or(lang, |(l, _)| l))
}

/// The same characters, spaces not yet tidied, each with the range of `text`'s characters it says
pub fn spoken_from(text: &str, lang: &str, nouns: Option<&Nouns>) -> Vec<(char, usize, usize)> {
    let c: Vec<char> = text.chars().collect();
    if !known(lang) {
        return c.iter().enumerate().map(|(i, &x)| (x, i, i + 1)).collect();
    }
    let (lang, region) = lang.split_once('-').unwrap_or((lang, ""));
    let l = L { lang, region, nouns };
    let mut said: Vec<(char, usize, usize)> = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    // a number may start here though a letter is before it: « A380 », « PS5 »
    let mut glued = usize::MAX;
    while i < c.len() {
        if said.last().is_some_and(|&(x, _, _)| x == '\u{1}') {
            said.pop();
            if is_letter(c[i]) || c[i].is_ascii_digit() {
                said.push((' ', i, i));
            }
        }
        out.clear();
        let n = step(&c, i, l, &mut glued, &mut out);
        said.extend(out.chars().map(|x| (x, i, n)));
        i = n;
    }
    while said.last().is_some_and(|&(x, _, _)| x == '\u{1}') {
        said.pop();
    }
    said
}

// what is said at position i, into `out`; the position after it
fn step(c: &[char], i: usize, l: L, glued: &mut usize, out: &mut String) -> usize {
    let start = i == 0 || !(is_letter(c[i - 1]) || c[i - 1].is_ascii_digit());
    if start {
        if let Some((n, words)) = abbreviation(&c[i..], l) {
            say(out, words);
            return i + n;
        }
        if let Some((n, words)) = roman(c, i, &before(c, i), l) {
            say(out, &words);
            return n;
        }
        if l.lang == "fr" {
            if let Some((n, words)) = address(c, i, l) {
                say(out, &words);
                return n;
            }
        }
        let caps = (i..).take_while(|&j| c.get(j).is_some_and(|&x| x.is_ascii_uppercase())).count();
        if (1..=4).contains(&caps) && digit(c, i + caps) {
            out.extend(&c[i..i + caps]);
            out.push(' ');
            *glued = i + caps;
            return *glued;
        }
    }
    if l.lang == "fr" {
        if let Some((n, words)) = fr_symbol(c, i) {
            say(out, &words);
            return n;
        }
    }
    if matches!(c[i], '-' | '\u{2212}') && digit(c, i + 1) && (i == 0 || is_space(c[i - 1])) {
        say(out, word(l, "minus"));
        return i + 1;
    }
    if let Some(&sym) = c.get(i).filter(|s| matches!(s, '€' | '$' | '£')) {
        if digit(c, i + 1) {
            if let Some((n, number)) = read_number(c, i + 1, l) {
                say(out, &money(&number, sym, l));
                return n;
            }
        }
    }
    if digit(c, i) && (i == 0 || i == *glued || !(c[i - 1].is_ascii_digit() || is_letter(c[i - 1]))) {
        if let Some((n, words)) = date(c, i, l).or_else(|| dotted(c, i, l)).or_else(|| time(c, i, l)) {
            say(out, &words);
            return n;
        }
        if let Some((n, number)) = read_number(c, i, l) {
            let (n, words) = after_number(c, n, &number, &before(c, i), l);
            say(out, &words);
            return n;
        }
    }
    out.push(c[i]);
    i + 1
}

// the word before position i, across spaces
fn before(c: &[char], i: usize) -> String {
    let mut e = i;
    while e > 0 && is_space(c[e - 1]) {
        e -= 1;
    }
    let mut b = e;
    while b > 0 && is_letter(c[b - 1]) {
        b -= 1;
    }
    c[b..e].iter().collect()
}

// the word after position i, across one space
fn after(c: &[char], i: usize) -> String {
    let b = i + usize::from(matches!(c.get(i), Some(' ' | '\u{a0}')));
    let mut e = b;
    while e < c.len() && is_letter(c[e]) {
        e += 1;
    }
    c[b..e].iter().collect()
}

// « March 3, 1999 »: a month, a day and a comma before position i
fn dated(c: &[char], i: usize, l: L) -> bool {
    let mut k = i;
    while k > 0 && (is_space(c[k - 1]) || c[k - 1] == ',') {
        k -= 1;
    }
    let digits = (0..k).rev().take_while(|&j| c[j].is_ascii_digit()).count();
    digits > 0 && digits <= 2 && month(&before(c, k - digits), l).is_some()
}

fn month(w: &str, l: L) -> Option<usize> {
    let w = lower(w);
    months(l).iter().position(|m| lower(m) == w).map(|k| k + 1)
}

fn months(l: L) -> [&'static str; 12] {
    match l.lang {
        "fr" => ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"],
        "en" => ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
        "es" => ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"],
        "pt" => ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"],
        "it" => ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"],
        "ca" => ["gener", "febrer", "març", "abril", "maig", "juny", "juliol", "agost", "setembre", "octubre", "novembre", "desembre"],
        "ro" => ["ianuarie", "februarie", "martie", "aprilie", "mai", "iunie", "iulie", "august", "septembrie", "octombrie", "noiembrie", "decembrie"],
        "de" => ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"],
        "nl" => ["januari", "februari", "maart", "april", "mei", "juni", "juli", "augustus", "september", "oktober", "november", "december"],
        // genitive, as in « 3 marca »
        "pl" => ["stycznia", "lutego", "marca", "kwietnia", "maja", "czerwca", "lipca", "sierpnia", "września", "października", "listopada", "grudnia"],
        _ => ["januari", "februari", "mars", "april", "maj", "juni", "juli", "augusti", "september", "oktober", "november", "december"],
    }
}

// a day of the month, said before or after the month's name
fn day(d: u64, l: L) -> String {
    match l.lang {
        "fr" if d == 1 => "premier".into(),
        "it" if d == 1 => "primo".into(),
        "pt" if d == 1 => "primeiro".into(),
        "es" if d == 1 => "primero".into(),
        "ca" if d == 1 => "primer".into(),
        "ro" if d == 1 => "întâi".into(),
        "en" => en_ordinal(&card(d, l, G::M, false)),
        "de" => format!("{}er", de_stem(d, l)),
        "pl" => pl_ordinal(d, true),
        "sv" => sv_ordinal(d, l),
        _ => card(d, l, G::M, false),
    }
}

// a year as it is said: « nineteen oh five », « neunzehnhundert », « deux mille vingt-six »
fn year(y: u64, l: L) -> String {
    let (h, r) = (y / 100, y % 100);
    match l.lang {
        "en" if (1100..2000).contains(&y) || (2010..2100).contains(&y) => match r {
            0 => format!("{} hundred", card(h, l, G::M, false)),
            r if r < 10 => format!("{} oh {}", card(h, l, G::M, false), card(r, l, G::M, false)),
            r => format!("{} {}", card(h, l, G::M, false), card(r, l, G::M, false)),
        },
        "de" | "nl" if (1100..2000).contains(&y) => {
            let head = format!("{}{}", card(h, l, G::M, false), if l.lang == "de" { "hundert" } else { "honderd" });
            if r == 0 {
                head
            } else {
                format!("{head} {}", card(r, l, G::M, false))
            }
        }
        _ => card(y, l, G::M, false),
    }
}

fn date_words(d: u64, m: usize, y: u64, l: L) -> String {
    let month = months(l)[m - 1];
    let (dd, yy) = (day(d, l), year(y, l));
    match l.lang {
        "en" if l.region == "GB" => format!("{dd} of {month} {yy}"),
        "en" => format!("{month} {dd} {yy}"),
        "es" | "pt" => format!("{dd} de {month} de {yy}"),
        "ca" => format!("{dd} {}{month} de {yy}", if month.starts_with(['a', 'o']) { "d'" } else { "de " }),
        _ => format!("{dd} {month} {yy}"),
    }
}

// 1.2.3, 192.168.0.1: numbers joined by two dots or more, each read, « point » between
fn dotted(c: &[char], i: usize, l: L) -> Option<(usize, String)> {
    let mut parts = Vec::new();
    let mut sizes = Vec::new();
    let mut j = i;
    loop {
        let n = (j..).take_while(|&k| digit(c, k)).count();
        if n == 0 || n > 3 {
            return None;
        }
        sizes.push(n);
        parts.push(c[j..j + n].iter().collect::<String>().parse::<u64>().ok()?);
        j += n;
        if c.get(j) == Some(&'.') && digit(c, j + 1) {
            j += 1;
        } else {
            break;
        }
    }
    // 1.000.000 is a number where the dot groups thousands
    let grouped = !matches!(l.lang, "en" | "fr" | "sv" | "pl") && sizes[1..].iter().all(|&n| n == 3);
    if parts.len() < 3 || !ends(c, j) || grouped {
        return None;
    }
    let dot = match l.lang {
        "fr" | "en" => "point",
        "es" | "it" => "punto",
        "pt" => "ponto",
        "ca" | "nl" => "punt",
        "ro" => "punct",
        "de" => "Punkt",
        "pl" => "kropka",
        _ => "punkt",
    };
    Some((j, parts.iter().map(|&n| card(n, l, G::M, false)).collect::<Vec<_>>().join(&format!(" {dot} "))))
}

// 12/03/2026, 12.03.2026, 12-03-26, 2026-03-12; month first in American English
fn date(c: &[char], i: usize, l: L) -> Option<(usize, String)> {
    let run = |k: usize| (k..).take_while(|&j| digit(c, j)).count();
    let num = |k: usize, n: usize| c[k..k + n].iter().collect::<String>().parse::<u64>().ok();
    let a = run(i);
    let sep = *c.get(i + a)?;
    if !matches!(sep, '/' | '.' | '-') {
        return None;
    }
    let b = run(i + a + 1);
    if b == 0 || c.get(i + a + 1 + b) != Some(&sep) {
        return None;
    }
    let k = i + a + 1 + b + 1;
    let z = run(k);
    let end = k + z;
    if z == 0 || !ends(c, end) {
        return None;
    }
    let (x, mid, w) = (num(i, a)?, num(i + a + 1, b)?, num(k, z)?);
    let (d, m, y) = if a == 4 && sep == '-' && z <= 2 {
        (w, mid, x)
    } else if (1..=2).contains(&a) && b <= 2 && (z == 2 || z == 4) {
        if l.lang == "en" && l.region != "GB" && sep == '/' {
            (mid, x, w)
        } else {
            (x, mid, w)
        }
    } else {
        return None;
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((end, date_words(d, m as usize, y, l)))
}

fn digit(c: &[char], i: usize) -> bool {
    c.get(i).is_some_and(|d| d.is_ascii_digit())
}

// the words, and a mark asking for a space only if a letter or a digit follows
fn say(out: &mut String, words: &str) {
    out.push(' ');
    out.push_str(words);
    out.push('\u{1}');
}

// a letter or digit right after a match: not a match
fn ends(c: &[char], i: usize) -> bool {
    c.get(i).is_none_or(|&x| !(is_letter(x) || x.is_ascii_digit()))
}

struct Number {
    int: u64,
    digits: String,
    frac: Option<String>,
}

fn read_number(c: &[char], i: usize, l: L) -> Option<(usize, Number)> {
    let group: &[char] = if l.lang == "en" {
        &[',']
    } else if l.lang == "fr" || l.lang == "sv" || l.lang == "pl" {
        &[]
    } else {
        &['.']
    };
    let mut j = i;
    let mut digits = String::new();
    while digit(c, j) {
        digits.push(c[j]);
        j += 1;
    }
    let mut grouped = false;
    loop {
        let sep = c.get(j).copied();
        let spaced = matches!(sep, Some(' ' | '\u{a0}' | '\u{202f}'));
        if !((spaced || sep.is_some_and(|s| group.contains(&s))) && (1..=3).all(|k| digit(c, j + k)) && !digit(c, j + 4) && (grouped || digits.len() <= 3)) {
            break;
        }
        digits.extend(&c[j + 1..j + 4]);
        j += 4;
        grouped = true;
    }
    let decimal: &[char] = if l.lang == "en" { &['.'] } else { &[',', '.'] };
    let mut frac = None;
    if c.get(j).is_some_and(|s| decimal.contains(s)) && digit(c, j + 1) {
        let mut k = j + 1;
        let mut f = String::new();
        while digit(c, k) {
            f.push(c[k]);
            k += 1;
        }
        frac = Some(f);
        j = k;
    }
    let int = digits.parse::<u64>().ok().filter(|&n| n <= MAX)?;
    Some((j, Number { int, digits, frac }))
}

fn after_number(c: &[char], i: usize, n: &Number, prev: &str, l: L) -> (usize, String) {
    if n.frac.is_none() {
        if let Some((k, words)) = ordinal(c, i, n.int, prev, l) {
            return (k, words);
        }
        let next = after(c, i);
        if (1..=31).contains(&n.int) && n.digits.len() <= 2 && month(&next, l).is_some() && l.lang != "de" {
            return (i, if l.lang == "en" && l.region == "GB" { format!("{} of", day(n.int, l)) } else { day(n.int, l) });
        }
        if (1..=31).contains(&n.int) && n.digits.len() <= 2 && l.lang == "en" && month(prev, l).is_some() {
            return (i, day(n.int, l));
        }
        let years: &[&str] = match l.lang {
            "en" => &["in", "since", "until", "by", "from", "of"],
            "de" => &["im", "Jahr", "seit", "bis", "von", "um"],
            "nl" => &["in", "sinds", "tot", "van"],
            _ => &[],
        };
        if n.digits.len() == 4 && (1100..2100).contains(&n.int) && (years.contains(&prev) || month(prev, l).is_some() || dated(c, i - 4, l)) {
            return (i, year(n.int, l));
        }
    }
    if l.lang == "fr" && n.frac.is_none() {
        if let Some(found) = fr_slash(c, i, n, prev, l) {
            return found;
        }
        // 10-15 ans, 3-2: a range or a score, the first number agreeing with the noun after the second
        if c.get(i) == Some(&'-') && digit(c, i + 1) {
            if let Some((k, m)) = read_number(c, i + 1, l).filter(|(k, _)| !(c.get(*k) == Some(&'-') && digit(c, k + 1))) {
                let (e, second) = after_number(c, k, &m, "", l);
                return (e, format!("{} à {second}", card(n.int, l, gender_at(c, k, l), true)));
            }
        }
    }
    let gap = usize::from(matches!(c.get(i), Some(' ' | '\u{a0}' | '\u{202f}')));
    let j = i + gap;
    if c.get(j) == Some(&'%') {
        return (j + 1, format!("{} {}", plain(n, l, G::M, false), word(l, "percent")));
    }
    if let Some(&sym) = c.get(j).filter(|s| matches!(s, '€' | '$' | '£')) {
        return (j + 1, money(n, sym, l));
    }
    if l.lang == "fr" && n.frac.is_none() && c.get(j..j + 3) == Some(&['m', 'i', 'n']) && digit(c, j + 3) && digit(c, j + 4) && ends(c, j + 5) {
        let s: u64 = c[j + 3..j + 5].iter().collect::<String>().parse().unwrap_or(0);
        return (j + 5, format!("{} {}", counted(n, unit("min", l), l), card(s, l, G::M, false)));
    }
    if let Some((e, u)) = unit_at(c, j, l) {
        return (e, counted(n, u, l));
    }
    let next = lower(&after(c, i));
    if let Some(g) = l.nouns.and_then(|t| t.get(&next)).filter(|_| n.frac.is_none() && !next.is_empty()) {
        return (i, plain(n, l, gender(g), true));
    }
    if l.lang == "fr" && n.frac.is_none() {
        // « 1 à 2 gousses », « 1 ou 2 tranches »: the noun after the second number
        let k = [" à ", " ou ", " a "].iter().map(|s| s.chars().collect::<Vec<char>>()).find(|s| c.len() > i + s.len() && c[i..i + s.len()] == s[..] && digit(c, i + s.len())).map(|s| i + s.len());
        if let Some((e, _)) = k.and_then(|k| read_number(c, k, l)) {
            return (i, plain(n, l, gender_at(c, e, l), true));
        }
        // « les années 80 », « l'an 800 », « page 200 »: vingt and cent do not take an s
        if ["années", "an", "page", "pages", "numéro", "chambre", "article"].contains(&lower(prev).as_str()) {
            let w = plain(n, l, G::M, false);
            return (i, if w.ends_with("vingts") || w.ends_with("cents") { w[..w.len() - 1].to_string() } else { w });
        }
    }
    // Spanish and Catalan shorten one before a noun: veintiún años, un any
    let noun = matches!(l.lang, "es" | "ca") && c.get(i) == Some(&' ') && c.get(i + 1).is_some_and(|&x| is_letter(x));
    (i, plain(n, l, G::M, noun))
}

// a unit at j: the generic ones, their other spellings (« 1L », « 180° C »), and French's own (cl, m², Go)
fn unit_at(c: &[char], j: usize, l: L) -> Option<(usize, Unit)> {
    let at = |key: &str| {
        let k: Vec<char> = key.chars().collect();
        (c.len() >= j + k.len() && c[j..j + k.len()] == k[..]).then_some(j + k.len())
    };
    if l.lang == "fr" {
        for &(key, one, many, g) in FR_UNITS {
            if let Some(e) = at(key).filter(|&e| ends(c, e)) {
                return Some((e, (one, many, many, g)));
            }
        }
    }
    for (key, canon) in [("° C", "°C"), ("°c", "°C"), ("°C", "°C"), ("L", "l")] {
        // « 200°Cdurant »: a word glued to the degrees
        if let Some(e) = at(key).filter(|&e| ends(c, e) || (canon == "°C" && c.get(e).is_some_and(|x| x.is_lowercase()))) {
            return Some((e, unit(canon, l)));
        }
    }
    UNITS.iter().find_map(|&(key, _)| at(key).filter(|&e| ends(c, e)).map(|e| (e, unit(key, l))))
}

// the gender of what follows a number at k: a unit or a noun of the table
fn gender_at(c: &[char], k: usize, l: L) -> G {
    let j = k + usize::from(matches!(c.get(k), Some(' ' | '\u{a0}' | '\u{202f}')));
    if let Some((_, u)) = unit_at(c, j, l) {
        return u.3;
    }
    l.nouns.and_then(|t| t.get(&lower(&after(c, k)))).map_or(G::M, gender)
}

fn gender(g: char) -> G {
    match g {
        'f' => G::F,
        'n' => G::N,
        _ => G::M,
    }
}

const FR_UNITS: &[(&str, &str, &str, G)] = &[
    ("kcal", "kilocalorie", "kilocalories", G::F),
    ("cl", "centilitre", "centilitres", G::M),
    ("dl", "décilitre", "décilitres", G::M),
    ("mg", "milligramme", "milligrammes", G::M),
    ("km²", "kilomètre carré", "kilomètres carrés", G::M),
    ("cm²", "centimètre carré", "centimètres carrés", G::M),
    ("m²", "mètre carré", "mètres carrés", G::M),
    ("m2", "mètre carré", "mètres carrés", G::M),
    ("cm³", "centimètre cube", "centimètres cubes", G::M),
    ("cm3", "centimètre cube", "centimètres cubes", G::M),
    ("m³", "mètre cube", "mètres cubes", G::M),
    ("m3", "mètre cube", "mètres cubes", G::M),
    ("Ko", "kilooctet", "kilooctets", G::M),
    ("Mo", "mégaoctet", "mégaoctets", G::M),
    ("Go", "gigaoctet", "gigaoctets", G::M),
    ("To", "téraoctet", "téraoctets", G::M),
];

// French: « 1/2 » un demi, « 3/4 » trois quarts, « 15/20 » quinze sur vingt, « 24/7 », « le 12/03 » douze mars
fn fr_slash(c: &[char], i: usize, n: &Number, prev: &str, l: L) -> Option<(usize, String)> {
    let space = |k: usize| usize::from(c.get(k) == Some(&' '));
    let s = i + space(i);
    if c.get(s) != Some(&'/') || !digit(c, s + 1 + space(s + 1)) {
        return None;
    }
    let d = s + 1 + space(s + 1);
    let k = d + (d..).take_while(|&j| digit(c, j)).count();
    let b: u64 = c[d..k].iter().collect::<String>().parse().ok()?;
    let a = n.int;
    // a range before a unit: « 20/25 min »
    if a < b && b > 9 && unit_at(c, k + space(k), l).is_some() {
        let (e, second) = after_number(c, k, &Number { int: b, digits: c[d..k].iter().collect(), frac: None }, "", l);
        return Some((e, format!("{} à {second}", card(a, l, gender_at(c, k, l), true))));
    }
    if s != i || d != s + 1 {
        return None;
    }
    if (a, b) == (24, 7) {
        return Some((k, "vingt-quatre heures sur vingt-quatre, sept jours sur sept".into()));
    }
    if ["le", "du", "au"].contains(&lower(prev).as_str()) && (1..=31).contains(&a) && (1..=12).contains(&b) {
        return Some((k, format!("{} {}", day(a, l), months(l)[b as usize - 1])));
    }
    if a == b {
        return Some((k, format!("{0} {0}", card(a, l, G::M, false))));
    }
    if !(2..=9).contains(&b) || a == 0 || a > 99 {
        return Some((k, format!("{} sur {}", card(a, l, G::M, false), card(b, l, G::M, false))));
    }
    let gap = usize::from(matches!(c.get(k), Some(' ' | '\u{a0}' | '\u{202f}')));
    let unit = unit_at(c, k + gap, l);
    if (a, b) == (1, 2) {
        // « un demi litre », « une demi cuillère »
        let head = if gender_at(c, k, l) == G::F { "une demi" } else { "un demi" };
        return Some(match unit {
            Some((e, u)) => (e, format!("{head} {}", u.0)),
            None => (k, head.into()),
        });
    }
    let name = match b {
        2 => "demi".to_string(),
        3 => "tiers".to_string(),
        4 => "quart".to_string(),
        b => fr_ordinal(b),
    };
    let head = format!("{} {name}{}", card(a, l, G::M, false), if a > 1 && b != 3 { "s" } else { "" });
    Some(match unit {
        Some((e, u)) => (e, format!("{head} de {}", u.0)),
        None => (k, head),
    })
}

// French symbols: « & » et, « + » plus, « = » égale, « + ou - », « #paris », arrows dropped
fn fr_symbol(c: &[char], i: usize) -> Option<(usize, String)> {
    let at = |s: &str| s.chars().enumerate().all(|(k, x)| c.get(i + k) == Some(&x));
    for (s, w) in [("+/-", "plus ou moins"), ("+ ou -", "plus ou moins"), ("±", "plus ou moins"), ("=>", ""), ("->", ""), ("→", ""), ("⇒", "")] {
        if at(s) {
            return Some((i + s.chars().count(), w.into()));
        }
    }
    let open = |x: Option<&char>| x.is_none_or(|&x| is_space(x) || x.is_ascii_digit() || "()[],;:".contains(x));
    let prev = i.checked_sub(1).map(|k| &c[k]);
    match c[i] {
        '&' => Some((i + 1, "et".into())),
        '+' | '=' if open(prev) && open(c.get(i + 1)) => Some((i + 1, (if c[i] == '+' { "plus" } else { "égale" }).into())),
        '#' if open(prev) && c.get(i + 1).is_some_and(|&x| is_letter(x)) => Some((i + 1, "hashtag".into())),
        '#' if digit(c, i + 1) => Some((i + 1, "numéro".into())),
        '%' => Some((i + 1, "pour cent".into())),
        // « et/ou », « lait/cacao »
        '/' if prev.is_some_and(|&x| is_letter(x)) || c.get(i + 1).is_some_and(|&x| is_letter(x)) => Some((i + 1, String::new())),
        _ => None,
    }
}

// e-mail and web addresses: « arobase », « point », www and short endings spelled
fn address(c: &[char], i: usize, l: L) -> Option<(usize, String)> {
    let mut e = i;
    while e < c.len() && (c[e].is_ascii_alphanumeric() || "@._-/:%+~".contains(c[e])) {
        e += 1;
    }
    while e > i && "._-/:".contains(c[e - 1]) {
        e -= 1;
    }
    let s: String = c[i..e].iter().collect::<String>().to_ascii_lowercase();
    let web = s.starts_with("www.") || s.starts_with("http://") || s.starts_with("https://");
    let mail = s.matches('@').count() == 1 && s.split('@').nth(1).is_some_and(|d| d.contains('.')) && !s.starts_with('@');
    let ends_tld = |t: &str| s.rsplit_once('.').is_some_and(|(head, tld)| tld == t && head.chars().next().is_some_and(|x| x.is_ascii_alphabetic()));
    let domain = ["fr", "com", "org", "net", "ai", "io", "eu", "ch", "uk", "info", "app", "dev", "gouv"].iter().any(|t| ends_tld(t));
    if !(web || mail || domain) || !ends(c, e) {
        return None;
    }
    let s = s.trim_start_matches("https://").trim_start_matches("http://");
    let mut words: Vec<String> = Vec::new();
    let labels: Vec<&str> = s.split(['@', '.', '/', '-', '_', ':']).collect();
    let seps: Vec<char> = s.chars().filter(|x| "@./-_:".contains(*x)).collect();
    for (k, label) in labels.iter().enumerate() {
        let last = k == labels.len() - 1 && seps.last() == Some(&'.');
        if *label == "www" || (last && label.len() <= 3 && !["com", "net", "org"].contains(label)) {
            words.push(label.chars().map(String::from).collect::<Vec<_>>().join(" "));
        } else {
            let mut w = String::new();
            let mut num = String::new();
            for x in label.chars().chain(std::iter::once(' ')) {
                if x.is_ascii_digit() {
                    num.push(x);
                    continue;
                }
                if !num.is_empty() {
                    w.push_str(&format!(" {} ", num.parse::<u64>().map_or(num.clone(), |v| card(v, l, G::M, false))));
                    num.clear();
                }
                if x != ' ' {
                    w.push(x);
                }
            }
            words.push(w.trim().to_string());
        }
        if let Some(sep) = seps.get(k) {
            words.push(
                match sep {
                    '@' => "arobase",
                    '.' => "point",
                    '/' => "slash",
                    '-' => "tiret",
                    '_' => "tiret bas",
                    _ => "deux-points",
                }
                .into(),
            );
        }
    }
    Some((e, words.into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")))
}

// a number alone: digits read one by one after a leading zero, the decimals after the separator word
fn plain(n: &Number, l: L, g: G, noun: bool) -> String {
    let int = if n.digits.len() > 1 && n.digits.starts_with('0') {
        n.digits.chars().map(|d| card(d as u64 - '0' as u64, l, G::M, false)).collect::<Vec<_>>().join(" ")
    } else {
        card(n.int, l, g, noun && n.frac.is_none())
    };
    match &n.frac {
        None => int,
        Some(f) => format!("{int} {} {}", word(l, "comma"), fraction(f, l)),
    }
}

fn fraction(f: &str, l: L) -> String {
    let zeros = f.chars().take_while(|&d| d == '0').count();
    if l.lang == "en" || f.len() - zeros > 3 {
        return f.chars().map(|d| card(d as u64 - '0' as u64, l, G::M, false)).collect::<Vec<_>>().join(" ");
    }
    let mut w: Vec<String> = (0..zeros).map(|_| card(0, l, G::M, false)).collect();
    if zeros < f.len() {
        w.push(card(f[zeros..].parse().unwrap_or(0), l, G::M, false));
    }
    w.join(" ")
}

// a number and its noun, agreed in gender and number
fn counted(n: &Number, (one, few, many, g): (&str, &str, &str, G), l: L) -> String {
    if n.frac.is_some() {
        let noun = if l.lang == "fr" && n.int < 2 { one } else { many };
        return format!("{} {noun}", plain(n, l, G::M, false));
    }
    let k = n.int;
    let noun = match l.lang {
        "pl" if k == 1 => one,
        "pl" if (2..=4).contains(&(k % 10)) && !(12..=14).contains(&(k % 100)) => few,
        "pl" => many,
        "fr" if k < 2 => one,
        _ if k == 1 => one,
        _ => few,
    };
    let de = l.lang == "ro" && (k % 100 >= 20 || (k >= 100 && k.is_multiple_of(100)));
    let number = if n.digits.len() > 1 && n.digits.starts_with('0') { plain(n, l, g, false) } else { card(k, l, g, true) };
    format!("{number} {}{noun}", if de { "de " } else { "" })
}

fn money(n: &Number, sym: char, l: L) -> String {
    let key = match sym {
        '€' => "€",
        '$' => "$",
        _ => "£",
    };
    let u = unit(key, l);
    match &n.frac {
        Some(f) if f.len() == 2 => {
            let whole = Number { int: n.int, digits: n.digits.clone(), frac: None };
            let cents = f.parse::<u64>().unwrap_or(0);
            let head = counted(&whole, u, l);
            if cents == 0 {
                head
            } else if l.lang == "fr" && cents < 10 {
                // « 60,05 € »: not « soixante euros cinq », which is 60,50 €
                format!("{head} et {} centime{}", card(cents, l, G::M, true), if cents > 1 { "s" } else { "" })
            } else {
                format!("{head} {}", card(cents, l, G::M, false))
            }
        }
        _ => counted(n, u, l),
    }
}

// H:MM, and in French 14h30, 14 h 30, 14h
fn time(c: &[char], i: usize, l: L) -> Option<(usize, String)> {
    let mut j = i;
    while digit(c, j) && j - i < 2 {
        j += 1;
    }
    if digit(c, j) {
        return None;
    }
    let h: u64 = c[i..j].iter().collect::<String>().parse().ok()?;
    let (m, end) = if c.get(j) == Some(&':') && digit(c, j + 1) && digit(c, j + 2) && !digit(c, j + 3) {
        (Some(c[j + 1..j + 3].iter().collect::<String>()), j + 3)
    } else if l.lang == "fr" {
        let k = j + usize::from(c.get(j) == Some(&' '));
        if c.get(k) != Some(&'h') {
            return None;
        }
        let mut e = k + 1;
        let s = e + usize::from(c.get(e) == Some(&' ') && digit(c, e + 1));
        if digit(c, s) && digit(c, s + 1) && !digit(c, s + 2) {
            e = s + 2;
            (Some(c[s..s + 2].iter().collect::<String>()), e)
        } else {
            (None, e)
        }
    } else {
        return None;
    };
    if h > 24 || !ends(c, end) {
        return None;
    }
    let m: u64 = match &m {
        Some(m) => m.parse().ok().filter(|&m| m < 60)?,
        None => 0,
    };
    let mm = if m == 0 { String::new() } else { card(m, l, G::M, false) };
    let hours = |g: G| card(h, l, g, true);
    let words = match l.lang {
        "fr" => format!("{} {} {mm}", hours(G::F), if h > 1 { "heures" } else { "heure" }),
        "en" if m == 0 => format!("{} o'clock", hours(G::M)),
        "en" => format!("{} {}{mm}", hours(G::M), if m < 10 { "oh " } else { "" }),
        "de" => format!("{} Uhr {mm}", if h == 1 { "ein".to_string() } else { hours(G::M) }),
        "nl" => format!("{} uur {mm}", hours(G::M)),
        "pl" => format!("{} {mm}", PL_HOURS.get(h as usize).copied().unwrap_or("zero")),
        "sv" => format!("{} {mm}", card(h, l, G::M, false)),
        lang => {
            let and = match lang {
                "es" => "y",
                "ca" => "i",
                "ro" => "și",
                _ => "e",
            };
            if m == 0 {
                hours(G::F)
            } else {
                format!("{} {and} {mm}", hours(G::F))
            }
        }
    };
    Some((end, words))
}

const PL_HOURS: [&str; 25] = [
    "zero",
    "pierwsza",
    "druga",
    "trzecia",
    "czwarta",
    "piąta",
    "szósta",
    "siódma",
    "ósma",
    "dziewiąta",
    "dziesiąta",
    "jedenasta",
    "dwunasta",
    "trzynasta",
    "czternasta",
    "piętnasta",
    "szesnasta",
    "siedemnasta",
    "osiemnasta",
    "dziewiętnasta",
    "dwudziesta",
    "dwudziesta pierwsza",
    "dwudziesta druga",
    "dwudziesta trzecia",
    "dwudziesta czwarta",
];

fn ordinal(c: &[char], i: usize, n: u64, prev: &str, l: L) -> Option<(usize, String)> {
    let suffix = |s: &str| {
        let k: Vec<char> = s.chars().collect();
        c.len() >= i + k.len() && c[i..i + k.len()] == k[..] && ends(c, i + k.len())
    };
    let pick = |list: &[&str]| list.iter().find(|s| suffix(s)).map(|s| i + s.chars().count());
    match l.lang {
        "fr" => {
            if n == 2 {
                if let Some(end) = pick(&["ndes", "nds", "nde", "nd"]) {
                    return Some((end, ["second", "seconde", "seconds", "secondes"][usize::from(suffix("nde") || suffix("ndes")) + 2 * usize::from(suffix("nds") || suffix("ndes"))].into()));
                }
            }
            let end = pick(&["ères", "èmes", "emes", "ers", "res", "ère", "ème", "eme", "er", "re", "e"])?;
            let fem = suffix("re") || suffix("ère") || suffix("res") || suffix("ères");
            let plural = ["ères", "èmes", "emes", "ers", "res"].iter().any(|s| suffix(s));
            let w = if n == 1 { (if fem { "première" } else { "premier" }).to_string() } else { fr_ordinal(n) };
            Some((end, if plural { w + "s" } else { w }))
        }
        "en" => {
            let end = pick(&["st", "nd", "rd", "th"])?;
            Some((end, en_ordinal(&card(n, l, G::M, false))))
        }
        "es" | "pt" | "it" => {
            let end = pick(&[".º", ".ª", "º", "ª", "°"])?;
            let fem = suffix(".ª") || suffix("ª");
            Some((end, small_ordinal(n, l, fem).unwrap_or_else(|| if l.lang == "it" { it_ordinal(n, l) } else { card(n, l, G::M, false) })))
        }
        "ca" => {
            let end = pick(&["es", "ns", "rs", "ts", "r", "n", "t", "è", "a"])?;
            let fem = suffix("a") || suffix("es");
            Some((end, small_ordinal(n, l, fem).unwrap_or_else(|| card(n, l, G::M, false))))
        }
        "nl" => {
            let end = pick(&["ste", "de", "e"])?;
            Some((end, nl_ordinal(n, l)))
        }
        "sv" => {
            let end = pick(&[":a", ":e"])?;
            Some((end, sv_ordinal(n, l)))
        }
        // « am 3. Mai », « der 3. Platz »: a number and a dot is an ordinal only after an article or before a month
        "de" if c.get(i) == Some(&'.') && matches!(c.get(i + 1), Some(' ')) => {
            let dative = ["am", "im", "zum", "vom", "beim", "dem", "den", "des", "zur", "seit", "ab", "bis", "vor", "nach"];
            let ending = if dative.contains(&prev) {
                "en"
            } else if ["der", "die", "das"].contains(&prev) {
                "e"
            } else if month(&after(c, i + 1), l).is_some() {
                "er"
            } else {
                return None;
            };
            Some((i + 1, format!("{}{ending}", de_stem(n, l))))
        }
        // « 3. miejsce »: a dot then a word in lower case, not a new sentence
        "pl" if c.get(i) == Some(&'.') => {
            let next = after(c, i + 1);
            let lower_next = next.chars().next().is_some_and(|x| is_letter(x) && lower(&x.to_string()) == x.to_string());
            if !lower_next {
                return None;
            }
            Some((i + 1, pl_ordinal(n, month(&next, l).is_some())))
        }
        "ro" => {
            if suffix("-lea") {
                let w = if n == 1 { "întâiul".to_string() } else { ro_ordinal(&card(n, l, G::M, false)) };
                return Some((i + 4, w));
            }
            let t = ["prima", "doua", "treia", "patra", "cincea", "șasea", "șaptea", "opta", "noua", "zecea"];
            if suffix("-a") {
                return Some((i + 2, t.get(n.wrapping_sub(1) as usize).map_or_else(|| card(n, l, G::F, false), |s| s.to_string())));
            }
            None
        }
        _ => None,
    }
}

// es, pt, it, ca: 1st to 10th
fn small_ordinal(n: u64, l: L, fem: bool) -> Option<String> {
    let k = n.checked_sub(1).filter(|&k| k < 10)? as usize;
    let end = if fem { "a" } else { "o" };
    Some(match l.lang {
        "es" => format!("{}{end}", ["primer", "segund", "tercer", "cuart", "quint", "sext", "séptim", "octav", "noven", "décim"][k]),
        "pt" => format!("{}{end}", ["primeir", "segund", "terceir", "quart", "quint", "sext", "sétim", "oitav", "non", "décim"][k]),
        "it" => format!("{}{end}", ["prim", "second", "terz", "quart", "quint", "sest", "settim", "ottav", "non", "decim"][k]),
        _ if fem => ["primera", "segona", "tercera", "quarta", "cinquena", "sisena", "setena", "vuitena", "novena", "desena"][k].to_string(),
        _ => ["primer", "segon", "tercer", "quart", "cinquè", "sisè", "setè", "vuitè", "novè", "desè"][k].to_string(),
    })
}

// undicesimo, ventitreesimo, trentaseiesimo
fn it_ordinal(n: u64, l: L) -> String {
    if let Some(w) = small_ordinal(n, l, false) {
        return w;
    }
    let mut w = card(n, l, G::M, false).replace(' ', "");
    if let Some(stem) = w.strip_suffix("tré") {
        format!("{stem}treesimo")
    } else if w.ends_with("sei") {
        w + "esimo"
    } else {
        w.pop();
        w + "esimo"
    }
}

// German ordinal stem: erst, zweit, dritt, siebt, acht, zwanzigst
fn de_stem(n: u64, l: L) -> String {
    match n {
        1 => "erst".into(),
        3 => "dritt".into(),
        7 => "siebt".into(),
        8 => "acht".into(),
        n if n < 20 => format!("{}t", card(n, l, G::M, false)),
        n => format!("{}st", card(n, l, G::M, false)),
    }
}

// pierwszy, dwudziesty trzeci; `genitive`: pierwszego, as before a month
fn pl_ordinal(n: u64, genitive: bool) -> String {
    const U: [&str; 20] = [
        "",
        "pierwszy",
        "drugi",
        "trzeci",
        "czwarty",
        "piąty",
        "szósty",
        "siódmy",
        "ósmy",
        "dziewiąty",
        "dziesiąty",
        "jedenasty",
        "dwunasty",
        "trzynasty",
        "czternasty",
        "piętnasty",
        "szesnasty",
        "siedemnasty",
        "osiemnasty",
        "dziewiętnasty",
    ];
    const T: [&str; 10] = ["", "", "dwudziesty", "trzydziesty", "czterdziesty", "pięćdziesiąty", "sześćdziesiąty", "siedemdziesiąty", "osiemdziesiąty", "dziewięćdziesiąty"];
    let words: Vec<&str> = match n {
        1..=19 => vec![U[n as usize]],
        20..=99 if n.is_multiple_of(10) => vec![T[(n / 10) as usize]],
        20..=99 => vec![T[(n / 10) as usize], U[(n % 10) as usize]],
        _ => return pl(n, G::M),
    };
    let gen = |w: &str| if let Some(s) = w.strip_suffix('y') { format!("{s}ego") } else { format!("{w}ego") };
    words.iter().map(|w| if genitive { gen(w) } else { w.to_string() }).collect::<Vec<_>>().join(" ")
}

// första, tjugoförsta, trettionde
fn sv_ordinal(n: u64, l: L) -> String {
    const U: [&str; 20] = [
        "",
        "första",
        "andra",
        "tredje",
        "fjärde",
        "femte",
        "sjätte",
        "sjunde",
        "åttonde",
        "nionde",
        "tionde",
        "elfte",
        "tolfte",
        "trettonde",
        "fjortonde",
        "femtonde",
        "sextonde",
        "sjuttonde",
        "artonde",
        "nittonde",
    ];
    const T: [&str; 10] = ["", "", "tjugo", "trettio", "fyrtio", "femtio", "sextio", "sjuttio", "åttio", "nittio"];
    match n {
        1..=19 => U[n as usize].into(),
        20..=99 if n.is_multiple_of(10) => format!("{}nde", T[(n / 10) as usize]),
        20..=99 => format!("{}{}", T[(n / 10) as usize], U[(n % 10) as usize]),
        n => card(n, l, G::M, false),
    }
}

fn roman_value(s: &str) -> Option<u64> {
    let v = |c: char| match c {
        'I' => 1,
        'V' => 5,
        'X' => 10,
        'L' => 50,
        'C' => 100,
        'D' => 500,
        'M' => 1000,
        _ => 0,
    };
    let ds: Vec<i64> = s.chars().map(v).collect();
    let n: i64 = ds.iter().enumerate().map(|(k, &d)| if ds.get(k + 1).is_some_and(|&e| e > d) { -d } else { d }).sum();
    let n = u64::try_from(n).ok().filter(|&n| n > 0 && n < 4000)?;
    // the canonical spelling only: MIX, DID and the like stay words
    let mut back = String::new();
    let mut r = n;
    for (k, sym) in [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")] {
        while r >= k {
            back.push_str(sym);
            r -= k;
        }
    }
    (back == s).then_some(n)
}

// Roman numerals where they are sure: « XXIe siècle », « siglo XXI », « chapitre IV », « Louis XIV », « Henry VIII »
fn roman(c: &[char], i: usize, prev: &str, l: L) -> Option<(usize, String)> {
    let e = i + (i..).take_while(|&j| c.get(j).is_some_and(|x| "IVXLCDM".contains(*x))).count();
    if e == i {
        return None;
    }
    let s: String = c[i..e].iter().collect();
    let n = roman_value(&s)?;
    // « Le », « De », « Ce », « Me » are words before they are ordinals
    if (l.lang == "fr" || l.lang == "ro") && !(s.len() == 1 && "LCDM".contains(s.as_str())) {
        if let Some(found) = ordinal(c, e, n, prev, l) {
            return Some(found);
        }
    }
    if !ends(c, e) {
        return None;
    }
    let keyword = [
        "chapitre",
        "tome",
        "acte",
        "livre",
        "partie",
        "chapter",
        "volume",
        "act",
        "part",
        "book",
        "siglo",
        "capítulo",
        "tomo",
        "século",
        "capitolo",
        "atto",
        "parte",
        "segle",
        "capítol",
        "secolul",
        "capitolul",
        "kapitel",
        "teil",
        "band",
        "akt",
        "hoofdstuk",
        "deel",
        "rozdział",
        "tom",
        "część",
        "del",
        "war",
        "phase",
        "type",
        "level",
        "stage",
        "class",
        "grade",
        "round",
    ];
    if keyword.contains(&lower(prev).as_str()) && !(s.len() == 1 && "LCDM".contains(s.as_str())) {
        return Some((e, card(n, l, G::M, false)));
    }
    if ["siècle", "secolo", "wiek", "century"].contains(&lower(&after(c, e)).as_str()) {
        let w = match l.lang {
            "fr" if n == 1 => "premier".into(),
            "fr" => fr_ordinal(n),
            "it" => it_ordinal(n, l),
            "pl" => pl_ordinal(n, false),
            "en" => en_ordinal(&card(n, l, G::M, false)),
            _ => card(n, l, G::M, false),
        };
        return Some((e, w));
    }
    // a ruler: a capitalized name before; « I » alone never in English, where it is the pronoun
    let named = prev.chars().count() >= 2 && prev.chars().next().is_some_and(|x| lower(&x.to_string()) != x.to_string());
    if !named || n > 39 || (s.len() == 1 && (l.lang == "en" || (s != "I" && s != "V"))) {
        return None;
    }
    let w = match l.lang {
        "fr" if n == 1 => "premier".into(),
        "fr" => card(n, l, G::M, false),
        "en" => format!("the {}", en_ordinal(&card(n, l, G::M, false))),
        "es" | "pt" | "ca" => small_ordinal(n, l, false).unwrap_or_else(|| card(n, l, G::M, false)),
        "it" => it_ordinal(n, l),
        "ro" => format!("al {}", if n == 1 { "întâilea".into() } else { ro_ordinal(&card(n, l, G::M, false)) }),
        "de" => format!("der {}e", de_stem(n, l)),
        "nl" => format!("de {}", nl_ordinal(n, l)),
        "pl" => pl_ordinal(n, false),
        _ => format!("den {}", sv_ordinal(n, l)),
    };
    // German writes its rulers with a dot: « Ludwig XIV. »
    Some((e + usize::from(l.lang == "de" && c.get(e) == Some(&'.')), w))
}

fn fr_ordinal(n: u64) -> String {
    let mut w = card(n, L { lang: "fr", region: "", nouns: None }, G::M, false);
    if w.ends_with("vingts") || w.ends_with("cents") {
        w.pop();
    }
    if w.ends_with("cinq") {
        w.push('u');
    } else if w.ends_with("neuf") {
        w.pop();
        w.push('v');
    } else if w.ends_with('e') {
        w.pop();
    }
    w + "ième"
}

fn en_ordinal(card: &str) -> String {
    let cut = card.rfind([' ', '-']).map_or(0, |k| k + 1);
    let (head, last) = card.split_at(cut);
    let last = match last {
        "one" => "first".into(),
        "two" => "second".into(),
        "three" => "third".into(),
        "five" => "fifth".into(),
        "eight" => "eighth".into(),
        "nine" => "ninth".into(),
        "twelve" => "twelfth".into(),
        w if w.ends_with('y') => format!("{}ieth", &w[..w.len() - 1]),
        w => format!("{w}th"),
    };
    format!("{head}{last}")
}

fn nl_ordinal(n: u64, l: L) -> String {
    match n {
        1 => "eerste".into(),
        3 => "derde".into(),
        8 => "achtste".into(),
        _ => {
            let w = card(n, l, G::M, false);
            let ste = n >= 20 && (n.is_multiple_of(100) || n % 100 >= 20 || n % 100 == 1 || n % 100 == 8);
            format!("{w}{}", if ste { "ste" } else { "de" })
        }
    }
}

fn ro_ordinal(card: &str) -> String {
    if card.ends_with("opt") {
        format!("{card}ulea")
    } else {
        format!("{card}lea")
    }
}

fn word(l: L, key: &str) -> &'static str {
    let i = ["fr", "en", "es", "pt", "it", "ca", "ro", "de", "nl", "pl", "sv"].iter().position(|&x| x == l.lang).unwrap_or(1);
    let row: [&'static str; 11] = match key {
        "minus" => ["moins", "minus", "menos", "menos", "meno", "menys", "minus", "minus", "min", "minus", "minus"],
        "percent" => ["pour cent", "percent", "por ciento", "por cento", "per cento", "per cent", "la sută", "Prozent", "procent", "procent", "procent"],
        _ => ["virgule", "point", "coma", "vírgula", "virgola", "coma", "virgulă", "Komma", "komma", "przecinek", "komma"],
    };
    row[i]
}

// symbol or unit -> per language: one, few (2..4 in Polish), many, gender of the noun
const UNITS: &[(&str, ())] = &[("km/h", ()), ("km", ()), ("cm", ()), ("mm", ()), ("kg", ()), ("ml", ()), ("°C", ()), ("min", ()), ("m", ()), ("g", ()), ("l", ()), ("h", ()), ("s", ()), ("°", ())];

// one, few (2..4 in Polish), many, gender of the noun
type Unit = (&'static str, &'static str, &'static str, G);

fn unit(key: &str, l: L) -> Unit {
    use G::{F, M, N};
    let br = l.region == "BR";
    let us = l.region == "US" || l.region.is_empty();
    let two = |one: &'static str, many: &'static str, g: G| (one, many, many, g);
    match (key, l.lang) {
        ("km", "fr") => two("kilomètre", "kilomètres", M),
        ("km", "en") => {
            if us {
                two("kilometer", "kilometers", M)
            } else {
                two("kilometre", "kilometres", M)
            }
        }
        ("km", "es") => two("kilómetro", "kilómetros", M),
        ("km", "pt") => {
            if br {
                two("quilômetro", "quilômetros", M)
            } else {
                two("quilómetro", "quilómetros", M)
            }
        }
        ("km", "it") => two("chilometro", "chilometri", M),
        ("km", "ca") => two("quilòmetre", "quilòmetres", M),
        ("km", "ro") => two("kilometru", "kilometri", M),
        ("km", "de") => two("Kilometer", "Kilometer", M),
        ("km", "nl") => two("kilometer", "kilometer", M),
        ("km", "pl") => ("kilometr", "kilometry", "kilometrów", M),
        ("km", _) => two("kilometer", "kilometer", M),
        ("m", "fr") => two("mètre", "mètres", M),
        ("m", "en") => {
            if us {
                two("meter", "meters", M)
            } else {
                two("metre", "metres", M)
            }
        }
        ("m", "es") | ("m", "pt") => two("metro", "metros", M),
        ("m", "it") => two("metro", "metri", M),
        ("m", "ca") => two("metre", "metres", M),
        ("m", "ro") => two("metru", "metri", M),
        ("m", "de") => two("Meter", "Meter", M),
        ("m", "pl") => ("metr", "metry", "metrów", M),
        ("m", _) => two("meter", "meter", M),
        ("cm", "fr") => two("centimètre", "centimètres", M),
        ("cm", "en") => {
            if us {
                two("centimeter", "centimeters", M)
            } else {
                two("centimetre", "centimetres", M)
            }
        }
        ("cm", "es") | ("cm", "pt") => two("centímetro", "centímetros", M),
        ("cm", "it") => two("centimetro", "centimetri", M),
        ("cm", "ca") => two("centímetre", "centímetres", M),
        ("cm", "ro") => two("centimetru", "centimetri", M),
        ("cm", "de") => two("Zentimeter", "Zentimeter", M),
        ("cm", "pl") => ("centymetr", "centymetry", "centymetrów", M),
        ("cm", _) => two("centimeter", "centimeter", M),
        ("mm", "fr") => two("millimètre", "millimètres", M),
        ("mm", "en") => {
            if us {
                two("millimeter", "millimeters", M)
            } else {
                two("millimetre", "millimetres", M)
            }
        }
        ("mm", "es") | ("mm", "pt") => two("milímetro", "milímetros", M),
        ("mm", "it") => two("millimetro", "millimetri", M),
        ("mm", "ca") => two("mil·límetre", "mil·límetres", M),
        ("mm", "ro") => two("milimetru", "milimetri", M),
        ("mm", "de") => two("Millimeter", "Millimeter", M),
        ("mm", "pl") => ("milimetr", "milimetry", "milimetrów", M),
        ("mm", _) => two("millimeter", "millimeter", M),
        ("kg", "fr") => two("kilogramme", "kilogrammes", M),
        ("kg", "en") => two("kilogram", "kilograms", M),
        ("kg", "es") => two("kilogramo", "kilogramos", M),
        ("kg", "pt") => two("quilograma", "quilogramas", M),
        ("kg", "it") => two("chilogrammo", "chilogrammi", M),
        ("kg", "ca") => two("quilogram", "quilograms", M),
        ("kg", "ro") => two("kilogram", "kilograme", N),
        ("kg", "de") => two("Kilogramm", "Kilogramm", N),
        ("kg", "pl") => ("kilogram", "kilogramy", "kilogramów", M),
        ("kg", _) => two("kilogram", "kilogram", N),
        ("g", "fr") => two("gramme", "grammes", M),
        ("g", "en") => two("gram", "grams", M),
        ("g", "es") => two("gramo", "gramos", M),
        ("g", "pt") => two("grama", "gramas", M),
        ("g", "it") => two("grammo", "grammi", M),
        ("g", "ca") => two("gram", "grams", M),
        ("g", "ro") => two("gram", "grame", N),
        ("g", "de") => two("Gramm", "Gramm", N),
        ("g", "pl") => ("gram", "gramy", "gramów", M),
        ("g", _) => two("gram", "gram", N),
        ("l", "fr") => two("litre", "litres", M),
        ("l", "en") => {
            if us {
                two("liter", "liters", M)
            } else {
                two("litre", "litres", M)
            }
        }
        ("l", "es") | ("l", "pt") => two("litro", "litros", M),
        ("l", "it") => two("litro", "litri", M),
        ("l", "ca") => two("litre", "litres", M),
        ("l", "ro") => two("litru", "litri", M),
        ("l", "de") => two("Liter", "Liter", M),
        ("l", "pl") => ("litr", "litry", "litrów", M),
        ("l", _) => two("liter", "liter", M),
        ("ml", "fr") => two("millilitre", "millilitres", M),
        ("ml", "en") => {
            if us {
                two("milliliter", "milliliters", M)
            } else {
                two("millilitre", "millilitres", M)
            }
        }
        ("ml", "es") | ("ml", "pt") => two("mililitro", "mililitros", M),
        ("ml", "it") => two("millilitro", "millilitri", M),
        ("ml", "ca") => two("mil·lilitre", "mil·lilitres", M),
        ("ml", "ro") => two("mililitru", "mililitri", M),
        ("ml", "de") => two("Milliliter", "Milliliter", M),
        ("ml", "pl") => ("mililitr", "mililitry", "mililitrów", M),
        ("ml", _) => two("milliliter", "milliliter", M),
        ("km/h", "fr") => two("kilomètre heure", "kilomètres heure", M),
        ("km/h", "en") => {
            if us {
                two("kilometer per hour", "kilometers per hour", M)
            } else {
                two("kilometre per hour", "kilometres per hour", M)
            }
        }
        ("km/h", "es") => two("kilómetro por hora", "kilómetros por hora", M),
        ("km/h", "pt") => {
            if br {
                two("quilômetro por hora", "quilômetros por hora", M)
            } else {
                two("quilómetro por hora", "quilómetros por hora", M)
            }
        }
        ("km/h", "it") => two("chilometro orario", "chilometri orari", M),
        ("km/h", "ca") => two("quilòmetre per hora", "quilòmetres per hora", M),
        ("km/h", "ro") => two("kilometru pe oră", "kilometri pe oră", M),
        ("km/h", "de") => two("Kilometer pro Stunde", "Kilometer pro Stunde", M),
        ("km/h", "nl") => two("kilometer per uur", "kilometer per uur", M),
        ("km/h", "pl") => ("kilometr na godzinę", "kilometry na godzinę", "kilometrów na godzinę", M),
        ("km/h", _) => two("kilometer i timmen", "kilometer i timmen", M),
        ("°C", "fr") => two("degré", "degrés", M),
        ("°C", "en") => two("degree Celsius", "degrees Celsius", M),
        ("°C", "es") => two("grado Celsius", "grados Celsius", M),
        ("°C", "pt") => two("grau Celsius", "graus Celsius", M),
        ("°C", "it") => two("grado Celsius", "gradi Celsius", M),
        ("°C", "ca") => two("grau Celsius", "graus Celsius", M),
        ("°C", "ro") => two("grad Celsius", "grade Celsius", N),
        ("°C", "de") => two("Grad Celsius", "Grad Celsius", N),
        ("°C", "nl") => two("graad Celsius", "graden Celsius", M),
        ("°C", "pl") => ("stopień Celsjusza", "stopnie Celsjusza", "stopni Celsjusza", M),
        ("°C", _) => two("grad Celsius", "grader Celsius", M),
        ("°", "fr") => two("degré", "degrés", M),
        ("°", "en") => two("degree", "degrees", M),
        ("°", "es") => two("grado", "grados", M),
        ("°", "pt") | ("°", "ca") => two("grau", "graus", M),
        ("°", "it") => two("grado", "gradi", M),
        ("°", "ro") => two("grad", "grade", N),
        ("°", "de") => two("Grad", "Grad", N),
        ("°", "nl") => two("graad", "graden", M),
        ("°", "pl") => ("stopień", "stopnie", "stopni", M),
        ("°", _) => two("grad", "grader", M),
        ("min", "fr") => two("minute", "minutes", F),
        ("min", "en") => two("minute", "minutes", M),
        ("min", "es") | ("min", "pt") => two("minuto", "minutos", M),
        ("min", "it") => two("minuto", "minuti", M),
        ("min", "ca") => two("minut", "minuts", M),
        ("min", "ro") => two("minut", "minute", N),
        ("min", "de") => two("Minute", "Minuten", F),
        ("min", "nl") => two("minuut", "minuten", M),
        ("min", "pl") => ("minuta", "minuty", "minut", F),
        ("min", _) => two("minut", "minuter", M),
        ("h", "fr") => two("heure", "heures", F),
        ("h", "en") => two("hour", "hours", M),
        ("h", "es") | ("h", "pt") => two("hora", "horas", F),
        ("h", "it") => two("ora", "ore", F),
        ("h", "ca") => two("hora", "hores", F),
        ("h", "ro") => two("oră", "ore", F),
        ("h", "de") => two("Stunde", "Stunden", F),
        ("h", "nl") => two("uur", "uur", M),
        ("h", "pl") => ("godzina", "godziny", "godzin", F),
        ("h", _) => two("timme", "timmar", M),
        ("s", "fr") => two("seconde", "secondes", F),
        ("s", "en") => two("second", "seconds", M),
        ("s", "es") | ("s", "pt") => two("segundo", "segundos", M),
        ("s", "it") => two("secondo", "secondi", M),
        ("s", "ca") => two("segon", "segons", M),
        ("s", "ro") => two("secundă", "secunde", F),
        ("s", "de") => two("Sekunde", "Sekunden", F),
        ("s", "nl") => two("seconde", "seconden", M),
        ("s", "pl") => ("sekunda", "sekundy", "sekund", F),
        ("s", _) => two("sekund", "sekunder", M),
        ("€", "it") | ("€", "ro") | ("€", "de") | ("€", "nl") | ("€", "pl") | ("€", "sv") => two("euro", "euro", M),
        ("€", _) => two("euro", "euros", M),
        ("$", "fr") | ("$", "en") => two("dollar", "dollars", M),
        ("$", "es") | ("$", "pt") => two("dólar", "dólares", M),
        ("$", "it") => two("dollaro", "dollari", M),
        ("$", "ca") => two("dòlar", "dòlars", M),
        ("$", "ro") => two("dolar", "dolari", M),
        ("$", "pl") => ("dolar", "dolary", "dolarów", M),
        ("$", _) => two("dollar", "dollar", M),
        ("£", "fr") => two("livre", "livres", F),
        ("£", "en") => two("pound", "pounds", M),
        ("£", "es") | ("£", "pt") => two("libra", "libras", F),
        ("£", "it") => two("sterlina", "sterline", F),
        ("£", "ca") => two("lliura", "lliures", F),
        ("£", "ro") => two("liră", "lire", F),
        ("£", "de") => two("Pfund", "Pfund", N),
        ("£", "nl") => two("pond", "pond", M),
        ("£", "pl") => ("funt", "funty", "funtów", M),
        _ => two("pund", "pund", N),
    }
}

// the common abbreviations of each language, with what is said
fn abbreviation(c: &[char], l: L) -> Option<(usize, &'static str)> {
    let list: &[(&str, &str, bool)] = match l.lang {
        "fr" => &[
            ("M.", "monsieur", false),
            ("MM.", "messieurs", false),
            ("Mme", "madame", false),
            ("Mmes", "mesdames", false),
            ("Mlle", "mademoiselle", false),
            ("Dr", "docteur", false),
            ("Pr", "professeur", false),
            ("St", "saint", false),
            ("Ste", "sainte", false),
            ("etc.", "et cetera", false),
            ("n°", "numéro", false),
            ("N°", "numéro", false),
            ("p. ex.", "par exemple", false),
            ("c.-à-d.", "c'est-à-dire", false),
            ("env.", "environ", false),
            ("cf.", "confer", false),
            ("p.", "page", true),
            ("pp.", "pages", true),
            ("chap.", "chapitre", true),
            ("tél.", "téléphone", true),
            ("Tél.", "téléphone", true),
        ],
        "en" => &[
            ("Mr.", "mister", false),
            ("Mr", "mister", false),
            ("Mrs.", "missus", false),
            ("Mrs", "missus", false),
            ("Ms.", "miz", false),
            ("Dr.", "doctor", false),
            ("Dr", "doctor", false),
            ("Prof.", "professor", false),
            ("St.", "saint", false),
            ("etc.", "et cetera", false),
            ("e.g.", "for example", false),
            ("i.e.", "that is", false),
            ("vs.", "versus", false),
            ("vs", "versus", false),
            ("No.", "number", true),
            ("approx.", "approximately", false),
            ("Jr.", "junior", false),
        ],
        "es" => &[
            ("Sr.", "señor", false),
            ("Sra.", "señora", false),
            ("Srta.", "señorita", false),
            ("Dr.", "doctor", false),
            ("Dra.", "doctora", false),
            ("etc.", "etcétera", false),
            ("Ud.", "usted", false),
            ("Uds.", "ustedes", false),
            ("núm.", "número", false),
            ("nº", "número", false),
            ("pág.", "página", false),
            ("aprox.", "aproximadamente", false),
        ],
        "pt" => &[
            ("Sr.", "senhor", false),
            ("Sra.", "senhora", false),
            ("Dr.", "doutor", false),
            ("Dra.", "doutora", false),
            ("etc.", "et cetera", false),
            ("nº", "número", false),
            ("pág.", "página", false),
            ("aprox.", "aproximadamente", false),
        ],
        "it" => &[
            ("Sig.ra", "signora", false),
            ("Sig.na", "signorina", false),
            ("Sig.", "signor", false),
            ("Dott.ssa", "dottoressa", false),
            ("Dott.", "dottor", false),
            ("Prof.", "professor", false),
            ("ecc.", "eccetera", false),
            ("pag.", "pagina", false),
        ],
        "ca" => &[("Sr.", "senyor", false), ("Sra.", "senyora", false), ("Dr.", "doctor", false), ("Dra.", "doctora", false), ("etc.", "etcètera", false), ("núm.", "número", false)],
        "ro" => &[
            ("dl.", "domnul", false),
            ("dna.", "doamna", false),
            ("Dl.", "domnul", false),
            ("Dna.", "doamna", false),
            ("dr.", "doctor", false),
            ("Dr.", "doctor", false),
            ("etc.", "et cetera", false),
            ("nr.", "numărul", true),
            ("str.", "strada", false),
        ],
        "de" => &[
            ("Hr.", "Herr", false),
            ("Fr.", "Frau", false),
            ("Dr.", "Doktor", false),
            ("Prof.", "Professor", false),
            ("z.B.", "zum Beispiel", false),
            ("z. B.", "zum Beispiel", false),
            ("usw.", "und so weiter", false),
            ("bzw.", "beziehungsweise", false),
            ("d.h.", "das heißt", false),
            ("d. h.", "das heißt", false),
            ("ca.", "circa", false),
            ("Nr.", "Nummer", true),
            ("Str.", "Straße", false),
        ],
        "nl" => &[
            ("dhr.", "de heer", false),
            ("mevr.", "mevrouw", false),
            ("dr.", "dokter", false),
            ("bijv.", "bijvoorbeeld", false),
            ("enz.", "enzovoort", false),
            ("d.w.z.", "dat wil zeggen", false),
            ("nr.", "nummer", true),
            ("ca.", "circa", false),
        ],
        "pl" => &[
            ("dr", "doktor", false),
            ("prof.", "profesor", false),
            ("np.", "na przykład", false),
            ("itd.", "i tak dalej", false),
            ("itp.", "i tym podobne", false),
            ("tzn.", "to znaczy", false),
            ("ul.", "ulica", false),
            ("nr", "numer", true),
            ("ok.", "około", false),
            ("godz.", "godzina", false),
        ],
        _ => &[
            ("t.ex.", "till exempel", false),
            ("t. ex.", "till exempel", false),
            ("osv.", "och så vidare", false),
            ("bl.a.", "bland annat", false),
            ("dvs.", "det vill säga", false),
            ("nr", "nummer", true),
            ("ca", "cirka", true),
            ("kl.", "klockan", false),
        ],
    };
    // before a name only: « Me Dupont », « 3 bd Voltaire », « av. Foch »
    let named: &[(&str, &str)] = if l.lang == "fr" {
        &[("Me", "maître"), ("Mgr", "monseigneur"), ("bd", "boulevard"), ("Bd", "boulevard"), ("bd.", "boulevard"), ("Bd.", "boulevard"), ("av.", "avenue"), ("Av.", "avenue")]
    } else {
        &[]
    };
    for &(abbr, said) in named {
        let a: Vec<char> = abbr.chars().collect();
        if c.len() > a.len() + 1 && c[..a.len()] == a[..] && ends(c, a.len()) && c[a.len()] == ' ' && super::is_upper(c[a.len() + 1]) {
            return Some((a.len(), said));
        }
    }
    for &(abbr, said, before_digit) in list {
        let a: Vec<char> = abbr.chars().collect();
        if c.len() < a.len() || c[..a.len()] != a[..] || !ends(c, a.len()) {
            continue;
        }
        if before_digit && !(digit(c, a.len()) || (c.get(a.len()) == Some(&' ') && digit(c, a.len() + 1))) {
            continue;
        }
        return Some((a.len(), said));
    }
    None
}

// a cardinal number in words; `noun`: it counts a noun, so the gendered or short forms
fn card(n: u64, l: L, g: G, noun: bool) -> String {
    match l.lang {
        "fr" => fr(n, g),
        "en" => en(n, l.region == "GB"),
        "es" => es(n, g, noun),
        "pt" => pt(n, g, l.region == "PT"),
        "it" => it(n, g),
        "ca" => ca(n, g, noun),
        "ro" => ro(n, g, noun),
        "de" => de(n, g, noun),
        "nl" => nl(n),
        "pl" => pl(n, g),
        _ => sv(n, noun && g != G::N),
    }
}

// group by thousands: (scale, value of the group), highest first
fn groups(n: u64) -> Vec<(u64, u64)> {
    [1_000_000_000u64, 1_000_000, 1_000, 1].iter().map(|&s| (s, n / s % 1000)).filter(|&(_, q)| q > 0).collect()
}

fn fr_below_100(n: u64) -> String {
    const U: [&str; 20] =
        ["zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze", "douze", "treize", "quatorze", "quinze", "seize", "dix-sept", "dix-huit", "dix-neuf"];
    const T: [&str; 10] = ["", "", "vingt", "trente", "quarante", "cinquante", "soixante", "soixante", "quatre-vingt", "quatre-vingt"];
    if n < 20 {
        return U[n as usize].into();
    }
    let (t, u) = (n / 10, n % 10);
    let u = if t == 7 || t == 9 { u + 10 } else { u };
    match (t, u) {
        (8, 0) => "quatre-vingts".into(),
        (_, 0) => T[t as usize].into(),
        (7, 11) => "soixante et onze".into(),
        (_, 1) if t < 8 => format!("{} et un", T[t as usize]),
        _ => format!("{}-{}", T[t as usize], U[u as usize]),
    }
}

fn fr_below_1000(n: u64) -> String {
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "cent".into(),
        h if r == 0 => format!("{} cents", fr_below_100(h)),
        h => format!("{} cent", fr_below_100(h)),
    };
    match (head.is_empty(), r) {
        (true, r) => fr_below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} {}", fr_below_100(r)),
    }
}

fn fr(n: u64, g: G) -> String {
    if n == 0 {
        return "zéro".into();
    }
    let mut parts = Vec::new();
    for (s, q) in groups(n) {
        parts.push(match s {
            1 => fr_below_1000(q),
            1000 if q == 1 => "mille".into(),
            1000 => {
                let mut w = fr_below_1000(q);
                if w.ends_with("cents") || w.ends_with("vingts") {
                    w.pop();
                }
                format!("{w} mille")
            }
            s => {
                let name = if s == 1_000_000 { "million" } else { "milliard" };
                format!("{} {name}{}", fr_below_1000(q), if q > 1 { "s" } else { "" })
            }
        });
    }
    let mut w = parts.join(" ");
    if g == G::F && w.ends_with("un") {
        w.push('e');
    }
    w
}

fn en_below_1000(n: u64, gb: bool) -> String {
    const U: [&str; 20] =
        ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
    const T: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
    let below_100 = |n: u64| match n {
        n if n < 20 => U[n as usize].to_string(),
        n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
        n => format!("{}-{}", T[(n / 10) as usize], U[(n % 10) as usize]),
    };
    match (n / 100, n % 100) {
        (0, r) => below_100(r),
        (h, 0) => format!("{} hundred", U[h as usize]),
        (h, r) => format!("{} hundred {}{}", U[h as usize], if gb { "and " } else { "" }, below_100(r)),
    }
}

fn en(n: u64, gb: bool) -> String {
    if n == 0 {
        return "zero".into();
    }
    let gs = groups(n);
    let mut parts = Vec::new();
    for (k, &(s, q)) in gs.iter().enumerate() {
        let name = match s {
            1_000_000_000 => " billion",
            1_000_000 => " million",
            1000 => " thousand",
            _ => "",
        };
        let and = gb && s == 1 && k > 0 && q < 100;
        parts.push(format!("{}{}{name}", if and { "and " } else { "" }, en_below_1000(q, gb)));
    }
    parts.join(" ")
}

fn es_below_1000(n: u64, g: G, noun: bool) -> String {
    const U: [&str; 30] = [
        "cero",
        "uno",
        "dos",
        "tres",
        "cuatro",
        "cinco",
        "seis",
        "siete",
        "ocho",
        "nueve",
        "diez",
        "once",
        "doce",
        "trece",
        "catorce",
        "quince",
        "dieciséis",
        "diecisiete",
        "dieciocho",
        "diecinueve",
        "veinte",
        "veintiuno",
        "veintidós",
        "veintitrés",
        "veinticuatro",
        "veinticinco",
        "veintiséis",
        "veintisiete",
        "veintiocho",
        "veintinueve",
    ];
    const T: [&str; 10] = ["", "", "", "treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa"];
    const H: [&str; 10] = ["", "", "dos", "tres", "cuatro", "", "seis", "", "ocho", ""];
    let one = |w: &str| -> String {
        match (g, noun) {
            (G::F, _) => w.replace("uno", "una"),
            (_, true) if w == "uno" => "un".into(),
            (_, true) if w == "veintiuno" => "veintiún".into(),
            _ => w.into(),
        }
    };
    let below_100 = |n: u64| match n {
        n if n < 30 => one(U[n as usize]),
        n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
        n => format!("{} y {}", T[(n / 10) as usize], one(U[(n % 10) as usize])),
    };
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 if r == 0 => "cien".into(),
        1 => "ciento".into(),
        5 => (if g == G::F { "quinientas" } else { "quinientos" }).into(),
        7 => format!("setecient{}", if g == G::F { "as" } else { "os" }),
        9 => format!("novecient{}", if g == G::F { "as" } else { "os" }),
        h => format!("{}cient{}", H[h as usize], if g == G::F { "as" } else { "os" }),
    };
    match (head.is_empty(), r) {
        (true, r) => below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} {}", below_100(r)),
    }
}

fn es(n: u64, g: G, noun: bool) -> String {
    if n == 0 {
        return "cero".into();
    }
    let mut parts = Vec::new();
    let millions = n / 1_000_000;
    if millions > 0 {
        let m = if millions >= 1000 { format!("{} mil", es_below_1000(millions / 1000, G::M, true)) } else { String::new() };
        let m = format!("{m} {}", if !millions.is_multiple_of(1000) { es_below_1000(millions % 1000, G::M, true) } else { String::new() });
        let m = m.trim().to_string();
        parts.push(if millions == 1 { "un millón".into() } else { format!("{m} millones").replace("un mil ", "mil ") });
    }
    let thousands = n / 1000 % 1000;
    if thousands == 1 {
        parts.push("mil".into());
    } else if thousands > 1 {
        parts.push(format!("{} mil", es_below_1000(thousands, g, true)));
    }
    if !n.is_multiple_of(1000) {
        parts.push(es_below_1000(n % 1000, g, noun));
    }
    parts.join(" ")
}

fn pt_below_1000(n: u64, g: G, eu: bool) -> String {
    let u: [&str; 20] = [
        "zero",
        if g == G::F { "uma" } else { "um" },
        if g == G::F { "duas" } else { "dois" },
        "três",
        "quatro",
        "cinco",
        "seis",
        "sete",
        "oito",
        "nove",
        "dez",
        "onze",
        "doze",
        "treze",
        "catorze",
        "quinze",
        if eu { "dezasseis" } else { "dezesseis" },
        if eu { "dezassete" } else { "dezessete" },
        "dezoito",
        if eu { "dezanove" } else { "dezenove" },
    ];
    const T: [&str; 10] = ["", "", "vinte", "trinta", "quarenta", "cinquenta", "sessenta", "setenta", "oitenta", "noventa"];
    const H: [&str; 10] = ["", "cento", "duzent", "trezent", "quatrocent", "quinhent", "seiscent", "setecent", "oitocent", "novecent"];
    let below_100 = |n: u64| match n {
        n if n < 20 => u[n as usize].to_string(),
        n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
        n => format!("{} e {}", T[(n / 10) as usize], u[(n % 10) as usize]),
    };
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 if r == 0 => "cem".into(),
        1 => "cento".into(),
        h => format!("{}{}", H[h as usize], if g == G::F { "as" } else { "os" }),
    };
    match (head.is_empty(), r) {
        (true, r) => below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} e {}", below_100(r)),
    }
}

fn pt(n: u64, g: G, eu: bool) -> String {
    if n == 0 {
        return "zero".into();
    }
    let gs = groups(n);
    let mut parts: Vec<String> = Vec::new();
    for (k, &(s, q)) in gs.iter().enumerate() {
        let w = match s {
            1_000_000_000 if eu => format!("{} mil milhões", if q == 1 { String::new() } else { pt_below_1000(q, G::M, eu) }).trim().to_string(),
            1_000_000_000 => {
                if q == 1 {
                    "um bilhão".into()
                } else {
                    format!("{} bilhões", pt_below_1000(q, G::M, eu))
                }
            }
            1_000_000 => {
                if q == 1 {
                    "um milhão".into()
                } else {
                    format!("{} milhões", pt_below_1000(q, G::M, eu))
                }
            }
            1000 => {
                if q == 1 {
                    "mil".into()
                } else {
                    format!("{} mil", pt_below_1000(q, g, eu))
                }
            }
            _ => pt_below_1000(q, g, eu),
        };
        let and = k > 0 && k == gs.len() - 1 && (q < 100 || q % 100 == 0);
        parts.push(if and { format!("e {w}") } else { w });
    }
    parts.join(" ")
}

fn it_below_1000(n: u64, g: G) -> String {
    const U: [&str; 20] = [
        "zero",
        "uno",
        "due",
        "tre",
        "quattro",
        "cinque",
        "sei",
        "sette",
        "otto",
        "nove",
        "dieci",
        "undici",
        "dodici",
        "tredici",
        "quattordici",
        "quindici",
        "sedici",
        "diciassette",
        "diciotto",
        "diciannove",
    ];
    const T: [&str; 10] = ["", "", "venti", "trenta", "quaranta", "cinquanta", "sessanta", "settanta", "ottanta", "novanta"];
    let below_100 = |n: u64| -> String {
        let w = match n {
            n if n < 20 => U[n as usize].to_string(),
            n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
            n => {
                let (t, u) = (T[(n / 10) as usize], n % 10);
                let t = if u == 1 || u == 8 { &t[..t.len() - 1] } else { t };
                format!("{t}{}", if u == 3 { "tré" } else { U[u as usize] })
            }
        };
        if g == G::F && w.ends_with("uno") {
            format!("{}a", &w[..w.len() - 1])
        } else {
            w
        }
    };
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "cento".into(),
        h => format!("{}cento", U[h as usize]),
    };
    match (head.is_empty(), r) {
        (true, r) => below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} {}", below_100(r)),
    }
}

fn it(n: u64, g: G) -> String {
    if n == 0 {
        return "zero".into();
    }
    groups(n)
        .into_iter()
        .map(|(s, q)| match s {
            1_000_000_000 => {
                if q == 1 {
                    "un miliardo".into()
                } else {
                    format!("{} miliardi", it_below_1000(q, G::M))
                }
            }
            1_000_000 => {
                if q == 1 {
                    "un milione".into()
                } else {
                    format!("{} milioni", it_below_1000(q, G::M))
                }
            }
            1000 => {
                if q == 1 {
                    "mille".into()
                } else {
                    format!("{} mila", it_below_1000(q, G::M))
                }
            }
            _ => it_below_1000(q, g),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn ca_below_1000(n: u64, g: G, noun: bool) -> String {
    let u: [&str; 20] = [
        "zero",
        if g == G::F {
            "una"
        } else if noun {
            "un"
        } else {
            "u"
        },
        if g == G::F { "dues" } else { "dos" },
        "tres",
        "quatre",
        "cinc",
        "sis",
        "set",
        "vuit",
        "nou",
        "deu",
        "onze",
        "dotze",
        "tretze",
        "catorze",
        "quinze",
        "setze",
        "disset",
        "divuit",
        "dinou",
    ];
    const T: [&str; 10] = ["", "", "vint", "trenta", "quaranta", "cinquanta", "seixanta", "setanta", "vuitanta", "noranta"];
    let below_100 = |n: u64| match n {
        n if n < 20 => u[n as usize].to_string(),
        n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
        n if n < 30 => format!("vint-i-{}", u[(n % 10) as usize]),
        n => format!("{}-{}", T[(n / 10) as usize], u[(n % 10) as usize]),
    };
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "cent".into(),
        h => format!("{}-{}", if h == 2 && g == G::F { "dues" } else { u[h as usize] }, if g == G::F { "centes" } else { "cents" }),
    };
    match (head.is_empty(), r) {
        (true, r) => below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} {}", below_100(r)),
    }
}

fn ca(n: u64, g: G, noun: bool) -> String {
    if n == 0 {
        return "zero".into();
    }
    groups(n)
        .into_iter()
        .map(|(s, q)| match s {
            1_000_000_000 => {
                if q == 1 {
                    "mil milions".into()
                } else {
                    format!("{} mil milions", ca_below_1000(q, G::M, true))
                }
            }
            1_000_000 => {
                if q == 1 {
                    "un milió".into()
                } else {
                    format!("{} milions", ca_below_1000(q, G::M, true))
                }
            }
            1000 => {
                if q == 1 {
                    "mil".into()
                } else {
                    format!("{} mil", ca_below_1000(q, g, true))
                }
            }
            _ => ca_below_1000(q, g, noun),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// Romanian: `g` is the gender of what is counted; feminine and neuter take două, doisprezece becomes douăsprezece
fn ro_below_1000(n: u64, g: G, noun: bool) -> String {
    let two = if g == G::M { "doi" } else { "două" };
    let one = match (g, noun) {
        (G::F, true) => "o",
        (G::F, false) => "una",
        (_, true) => "un",
        _ => "unu",
    };
    let u: [&str; 20] = [
        "zero",
        one,
        two,
        "trei",
        "patru",
        "cinci",
        "șase",
        "șapte",
        "opt",
        "nouă",
        "zece",
        "unsprezece",
        if g == G::M { "doisprezece" } else { "douăsprezece" },
        "treisprezece",
        "paisprezece",
        "cincisprezece",
        "șaisprezece",
        "șaptesprezece",
        "optsprezece",
        "nouăsprezece",
    ];
    const T: [&str; 10] = ["", "", "douăzeci", "treizeci", "patruzeci", "cincizeci", "șaizeci", "șaptezeci", "optzeci", "nouăzeci"];
    let unit = |k: u64| match k {
        1 if g == G::F => "una",
        1 => "unu",
        k => u[k as usize],
    };
    let below_100 = |n: u64| match n {
        n if n < 20 => u[n as usize].to_string(),
        n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
        n => format!("{} și {}", T[(n / 10) as usize], unit(n % 10)),
    };
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "o sută".into(),
        2 => "două sute".into(),
        h => format!("{} sute", u[h as usize]),
    };
    match (head.is_empty(), r) {
        (true, r) => below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} {}", below_100(r)),
    }
}

fn ro(n: u64, g: G, noun: bool) -> String {
    if n == 0 {
        return "zero".into();
    }
    let de = |q: u64| q % 100 >= 20 || (q >= 100 && q.is_multiple_of(100));
    groups(n)
        .into_iter()
        .map(|(s, q)| {
            let scaled = |one: &str, many: &str, gg: G| {
                if q == 1 {
                    one.to_string()
                } else {
                    format!("{}{} {many}", ro_below_1000(q, gg, true), if de(q) { " de" } else { "" })
                }
            };
            match s {
                1_000_000_000 => scaled("un miliard", "miliarde", G::N),
                1_000_000 => scaled("un milion", "milioane", G::N),
                1000 => scaled("o mie", "mii", G::F),
                _ => ro_below_1000(q, g, noun),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn de_below_100(n: u64, one: &str) -> String {
    const U: [&str; 20] =
        ["null", "eins", "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun", "zehn", "elf", "zwölf", "dreizehn", "vierzehn", "fünfzehn", "sechzehn", "siebzehn", "achtzehn", "neunzehn"];
    const T: [&str; 10] = ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig"];
    match n {
        1 => one.into(),
        n if n < 20 => U[n as usize].into(),
        n if n % 10 == 0 => T[(n / 10) as usize].into(),
        n => format!("{}und{}", if n % 10 == 1 { "ein" } else { U[(n % 10) as usize] }, T[(n / 10) as usize]),
    }
}

// German compounds are split at the hundreds, so that no word grows past what Lex reads
fn de_below_1000(n: u64, one: &str) -> String {
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "hundert".into(),
        h => format!("{}hundert", de_below_100(h, "ein")),
    };
    match (head.is_empty(), r) {
        (true, r) => de_below_100(r, one),
        (false, 0) => head,
        (false, r) => format!("{head} {}", de_below_100(r, one)),
    }
}

fn de(n: u64, g: G, noun: bool) -> String {
    if n == 0 {
        return "null".into();
    }
    let one = match (noun, g) {
        (true, G::F) => "eine",
        (true, _) => "ein",
        _ => "eins",
    };
    groups(n)
        .into_iter()
        .map(|(s, q)| match s {
            1_000_000_000 => {
                if q == 1 {
                    "eine Milliarde".into()
                } else {
                    format!("{} Milliarden", de_below_1000(q, "eine"))
                }
            }
            1_000_000 => {
                if q == 1 {
                    "eine Million".into()
                } else {
                    format!("{} Millionen", de_below_1000(q, "eine"))
                }
            }
            1000 if q < 100 => format!("{}tausend", if q == 1 { String::new() } else { de_below_100(q, "ein") }),
            1000 => format!("{} tausend", de_below_1000(q, "ein")),
            _ => de_below_1000(q, one),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn nl_below_100(n: u64) -> String {
    const U: [&str; 20] =
        ["nul", "een", "twee", "drie", "vier", "vijf", "zes", "zeven", "acht", "negen", "tien", "elf", "twaalf", "dertien", "veertien", "vijftien", "zestien", "zeventien", "achttien", "negentien"];
    const T: [&str; 10] = ["", "", "twintig", "dertig", "veertig", "vijftig", "zestig", "zeventig", "tachtig", "negentig"];
    match n {
        n if n < 20 => U[n as usize].into(),
        n if n % 10 == 0 => T[(n / 10) as usize].into(),
        n => {
            let u = U[(n % 10) as usize];
            format!("{u}{}{}", if u.ends_with('e') { "ën" } else { "en" }, T[(n / 10) as usize])
        }
    }
}

fn nl_below_1000(n: u64) -> String {
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "honderd".into(),
        h => format!("{}honderd", nl_below_100(h)),
    };
    match (head.is_empty(), r) {
        (true, r) => nl_below_100(r),
        (false, 0) => head,
        (false, r) => format!("{head} {}", nl_below_100(r)),
    }
}

fn nl(n: u64) -> String {
    if n == 0 {
        return "nul".into();
    }
    groups(n)
        .into_iter()
        .map(|(s, q)| match s {
            1_000_000_000 => format!("{} miljard", nl_below_1000(q)),
            1_000_000 => format!("{} miljoen", nl_below_1000(q)),
            1000 if q == 1 => "duizend".into(),
            1000 if q < 100 => format!("{}duizend", nl_below_100(q)),
            1000 => format!("{} duizend", nl_below_1000(q)),
            _ => nl_below_1000(q),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn pl_below_1000(n: u64, g: G) -> String {
    let u: [&str; 20] = [
        "zero",
        match g {
            G::F => "jedna",
            G::N => "jedno",
            G::M => "jeden",
        },
        if g == G::F { "dwie" } else { "dwa" },
        "trzy",
        "cztery",
        "pięć",
        "sześć",
        "siedem",
        "osiem",
        "dziewięć",
        "dziesięć",
        "jedenaście",
        "dwanaście",
        "trzynaście",
        "czternaście",
        "piętnaście",
        "szesnaście",
        "siedemnaście",
        "osiemnaście",
        "dziewiętnaście",
    ];
    const T: [&str; 10] = ["", "", "dwadzieścia", "trzydzieści", "czterdzieści", "pięćdziesiąt", "sześćdziesiąt", "siedemdziesiąt", "osiemdziesiąt", "dziewięćdziesiąt"];
    const H: [&str; 10] = ["", "sto", "dwieście", "trzysta", "czterysta", "pięćset", "sześćset", "siedemset", "osiemset", "dziewięćset"];
    let below_100 = |n: u64| match n {
        n if n < 20 => u[n as usize].to_string(),
        n if n % 10 == 0 => T[(n / 10) as usize].to_string(),
        n => format!("{} {}", T[(n / 10) as usize], u[(n % 10) as usize]),
    };
    let (h, r) = (n / 100, n % 100);
    match (h, r) {
        (0, r) => below_100(r),
        (h, 0) => H[h as usize].into(),
        (h, r) => format!("{} {}", H[h as usize], below_100(r)),
    }
}

fn pl(n: u64, g: G) -> String {
    if n == 0 {
        return "zero".into();
    }
    let form = |q: u64, one: &str, few: &str, many: &str| -> String {
        let f = if q == 1 {
            one
        } else if (2..=4).contains(&(q % 10)) && !(12..=14).contains(&(q % 100)) {
            few
        } else {
            many
        };
        if q == 1 {
            f.to_string()
        } else {
            format!("{} {f}", pl_below_1000(q, G::M))
        }
    };
    groups(n)
        .into_iter()
        .map(|(s, q)| match s {
            1_000_000_000 => form(q, "miliard", "miliardy", "miliardów"),
            1_000_000 => form(q, "milion", "miliony", "milionów"),
            1000 => form(q, "tysiąc", "tysiące", "tysięcy"),
            _ => pl_below_1000(q, g),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn sv_below_100(n: u64, one: &str) -> String {
    const U: [&str; 20] = ["noll", "ett", "två", "tre", "fyra", "fem", "sex", "sju", "åtta", "nio", "tio", "elva", "tolv", "tretton", "fjorton", "femton", "sexton", "sjutton", "arton", "nitton"];
    const T: [&str; 10] = ["", "", "tjugo", "trettio", "fyrtio", "femtio", "sextio", "sjuttio", "åttio", "nittio"];
    match n {
        1 => one.into(),
        n if n < 20 => U[n as usize].into(),
        n if n % 10 == 0 => T[(n / 10) as usize].into(),
        n => format!("{}{}", T[(n / 10) as usize], if n % 10 == 1 { one } else { U[(n % 10) as usize] }),
    }
}

fn sv_below_1000(n: u64, one: &str) -> String {
    let (h, r) = (n / 100, n % 100);
    let head = match h {
        0 => String::new(),
        1 => "hundra".into(),
        h => format!("{}hundra", sv_below_100(h, "ett")),
    };
    match (head.is_empty(), r) {
        (true, r) => sv_below_100(r, one),
        (false, 0) => head,
        (false, r) => format!("{head} {}", sv_below_100(r, one)),
    }
}

fn sv(n: u64, noun: bool) -> String {
    if n == 0 {
        return "noll".into();
    }
    let one = if noun { "en" } else { "ett" };
    groups(n)
        .into_iter()
        .map(|(s, q)| match s {
            1_000_000_000 => {
                if q == 1 {
                    "en miljard".into()
                } else {
                    format!("{} miljarder", sv_below_1000(q, "en"))
                }
            }
            1_000_000 => {
                if q == 1 {
                    "en miljon".into()
                } else {
                    format!("{} miljoner", sv_below_1000(q, "en"))
                }
            }
            1000 if q < 100 => format!("{}tusen", if q == 1 { String::new() } else { sv_below_100(q, "ett") }),
            1000 => format!("{} tusen", sv_below_1000(q, "ett")),
            _ => sv_below_1000(q, one),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::spoken;

    #[track_caller]
    fn t(lang: &str, text: &str, want: &str) {
        assert_eq!(spoken(text, lang), want, "{lang}: {text}");
    }

    #[test]
    fn french() {
        t("fr", "Il est 14h30.", "Il est quatorze heures trente.");
        t("fr", "1 h et 2 h", "une heure et deux heures");
        t("fr", "71 ans et 80 jours", "soixante et onze ans et quatre-vingts jours");
        t("fr", "le 21e siècle", "le vingt et unième siècle");
        t("fr", "la 1re fois, le 1er mai", "la première fois, le premier mai");
        t("fr", "3,5 km", "trois virgule cinq kilomètres");
        t("fr", "1,5 kg", "un virgule cinq kilogramme");
        t("fr", "12 €", "douze euros");
        t("fr", "3,50 €", "trois euros cinquante");
        t("fr", "60,05 € et 1,01 €", "soixante euros et cinq centimes et un euro et un centime");
        t("fr", "10 %", "dix pour cent");
        t("fr", "2 000 000", "deux millions");
        t("fr", "200 000", "deux cent mille");
        t("fr", "M. Dupont et Mme Martin, etc.", "monsieur Dupont et madame Martin, et cetera");
        t("fr", "-5 °C", "moins cinq degrés");
        t("fr", "−5 °C et 200°Cdurant", "moins cinq degrés et deux cents degrés durant");
        t("fr", "1/2 sachet, 3/4 du temps, 15/20, 24/7", "un demi sachet, trois quarts du temps, quinze sur vingt, vingt-quatre heures sur vingt-quatre, sept jours sur sept");
        t("fr", "1/4 l, le 12/03", "un quart de litre, le douze mars");
        t("fr", "3-2, 10-15 ans, 1-2 h", "trois à deux, dix à quinze ans, une à deux heures");
        t("fr", "1L, 60 cl, 5 m², 2 Go", "un litre, soixante centilitres, cinq mètres carrés, deux gigaoctets");
        t("fr", "les années 80, l'an 800, il a 80 ans", "les années quatre-vingt, l'an huit cent, il a quatre-vingts ans");
        t("fr", "le 2nd tour, la 2nde fois, les 1ers", "le second tour, la seconde fois, les premiers");
        t("fr", "Me Dupont, 3 bd Voltaire, 3 av. Foch, p. 12, une BD", "maître Dupont, trois boulevard Voltaire, trois avenue Foch, page douze, une BD");
        t("fr", "A380, PS5, CO2, farine T150", "A trois cent quatre-vingts, PS cinq, CO deux, farine T cent cinquante");
        t("fr", "toi & moi, 3 + 2 = 5, (+ ou -), => ou, #paris", "toi et moi, trois plus deux égale cinq, ( plus ou moins), ou, hashtag paris");
        t("fr", "écris à eddy@exemple.fr ou va sur www.alkove.ai.", "écris à eddy arobase exemple point f r ou va sur w w w point alkove point a i.");
        t("fr", "20/25 min, 35 / 40min, 22/ 24cm, 2min30, et/ou", "vingt à vingt-cinq minutes, trente-cinq à quarante minutes, vingt-deux à vingt-quatre centimètres, deux minutes trente, et ou");
        t("fr", "007", "zéro zéro sept");
        t("fr", "Robot 3000", "Robot trois mille");
    }

    #[test]
    fn english() {
        t("en", "It's 2:05", "It's two oh five");
        t("en", "at 7:00", "at seven o'clock");
        t("en", "the 21st and 32nd", "the twenty-first and thirty-second");
        t("en", "1,234", "one thousand two hundred thirty-four");
        t("en-GB", "105", "one hundred and five");
        t("en-GB", "1005", "one thousand and five");
        t("en", "3.14", "three point one four");
        t("en", "$5", "five dollars");
        t("en", "$1", "one dollar");
        t("en", "5 km", "five kilometers");
        t("en-GB", "5 km", "five kilometres");
        t("en", "Dr. Smith vs. Mr Jones", "doctor Smith versus mister Jones");
        t("en", "No. 5", "number five");
        t("en", "12th", "twelfth");
    }

    #[test]
    fn spanish_portuguese() {
        t("es", "21 kilómetros", "veintiún kilómetros");
        t("es", "21 km", "veintiún kilómetros");
        t("es", "21", "veintiuno");
        t("es", "1 h", "una hora");
        t("es", "500 €", "quinientos euros");
        t("es", "1.000.000", "un millón");
        t("es", "2.500", "dos mil quinientos");
        t("es", "Sr. García", "señor García");
        t("es", "14:30", "catorce y treinta");
        t("es", "1.º y 2.ª", "primero y segunda");
        t("pt-BR", "16", "dezesseis");
        t("pt-PT", "16", "dezasseis");
        t("pt", "2 h", "duas horas");
        t("pt", "1 234", "mil duzentos e trinta e quatro");
        t("pt", "1100", "mil e cem");
        t("pt", "101", "cento e um");
    }

    #[test]
    fn italian_catalan_romanian() {
        t("it", "23", "ventitré");
        t("it", "28", "ventotto");
        t("it", "2000", "due mila");
        t("it", "1 h", "una ora");
        t("ca", "21", "vint-i-u");
        t("ca", "2 h", "dues hores");
        t("ca", "200", "dos-cents");
        t("ro", "2 h", "două ore");
        t("ro", "21", "douăzeci și unu");
        t("ro", "20 km", "douăzeci de kilometri");
        t("ro", "2000", "două mii");
        t("ro", "al 2-lea", "al doilea");
        t("ro", "12 €", "doisprezece euro");
    }

    #[test]
    fn german_dutch_polish_swedish() {
        t("de", "21", "einundzwanzig");
        t("de", "1 h", "eine Stunde");
        t("de", "1", "eins");
        t("de", "324", "dreihundert vierundzwanzig");
        t("de", "3.000", "dreitausend");
        t("de", "14:30", "vierzehn Uhr dreißig");
        t("de", "z.B. 5 %", "zum Beispiel fünf Prozent");
        t("nl", "22", "tweeëntwintig");
        t("nl", "21", "eenentwintig");
        t("nl", "1e", "eerste");
        t("pl", "2 h", "dwie godziny");
        t("pl", "5 km", "pięć kilometrów");
        t("pl", "22 km", "dwadzieścia dwa kilometry");
        t("pl", "12 km", "dwanaście kilometrów");
        t("pl", "2000", "dwa tysiące");
        t("pl", "5000", "pięć tysięcy");
        t("pl", "14:30", "czternasta trzydzieści");
        t("sv", "21", "tjugoett");
        t("sv", "2000", "tvåtusen");
        t("sv", "3:e", "tredje");
        t("sv", "t.ex. 5 kg", "till exempel fem kilogram");
    }

    #[test]
    fn dates() {
        t("fr", "le 12/03/2026", "le douze mars deux mille vingt-six");
        t("fr", "le 1 mai", "le premier mai");
        t("en", "03/12/2026", "March twelfth twenty twenty-six");
        t("en-GB", "12/03/2026", "twelfth of March twenty twenty-six");
        t("en", "March 3, 1999", "March third, nineteen ninety-nine");
        t("en", "in 2005", "in two thousand five");
        t("en-GB", "3 March", "third of March");
        t("es", "12/03/2026", "doce de marzo de dos mil veintiséis");
        t("pt", "2026-03-01", "primeiro de março de dois mil e vinte e seis");
        t("ca", "12/04/2026", "dotze d'abril de dos mil vint-i-sis");
        t("de", "12.03.1999", "zwölfter März neunzehnhundert neunundneunzig");
        t("de", "im Jahr 1999", "im Jahr neunzehnhundert neunundneunzig");
        t("pl", "3 marca", "trzeciego marca");
        t("sv", "3 mars", "tredje mars");
        t("ro", "1 mai", "întâi mai");
        t("fr", "version 1.2.3", "version un point deux point trois");
    }

    #[test]
    fn german_polish_ordinals() {
        t("de", "am 3. Mai", "am dritten Mai");
        t("de", "der 2. Platz", "der zweite Platz");
        t("de", "3. Mai", "dritter Mai");
        t("de", "Es sind 3. Dann", "Es sind drei. Dann");
        t("pl", "3. miejsce", "trzeci miejsce");
        t("pl", "Mam 3. Potem", "Mam trzy. Potem");
    }

    #[test]
    fn roman() {
        t("fr", "Louis XIV", "Louis quatorze");
        t("fr", "François Ier", "François premier");
        t("fr", "le XXIe siècle", "le vingt et unième siècle");
        t("fr", "chapitre IV", "chapitre quatre");
        t("fr", "le Type M et le Type L", "le Type M et le Type L");
        t("en", "Henry VIII", "Henry the eighth");
        t("en", "World War II", "World War two");
        t("en", "Then I went", "Then I went");
        t("es", "siglo XXI", "siglo veintiuno");
        t("es", "Felipe VI", "Felipe sexto");
        t("it", "Luigi XIV", "Luigi quattordicesimo");
        t("de", "Ludwig XIV. kam", "Ludwig der vierzehnte kam");
        t("pl", "XXI wiek", "dwudziesty pierwszy wiek");
        t("fr", "envoyez votre CV", "envoyez votre CV");
        t("fr", "Mon CV", "Mon CV");
        t("fr", "Le secteur", "Le secteur");
        t("fr", "De nombreux départs", "De nombreux départs");
        t("fr", "Ce soir", "Ce soir");
        t("fr", "la Ve République", "la cinquième République");
    }

    #[test]
    fn what_is_said_keeps_its_place_in_the_text() {
        let text = "Le A380 vole, 1/2 tour, 60 cl & alkove.ai";
        let c: Vec<char> = text.chars().collect();
        let mut words: Vec<(String, String)> = Vec::new();
        for (x, a, b) in super::spoken_from(text, "fr", None) {
            let from = c[..a].iter().rposition(|&y| y == ' ').map_or(0, |k| k + 1);
            let to = (b.max(a + 1)..c.len()).find(|&k| c[k] == ' ').unwrap_or(c.len());
            let source: String = c[from..to].iter().collect();
            match words.last_mut() {
                Some((s, said)) if *s == source => said.push(x),
                _ if x == ' ' => {}
                _ => words.push((source, x.into())),
            }
        }
        let said: Vec<(String, String)> = words.into_iter().map(|(s, w)| (s, w.split([' ', '\u{1}', ',']).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" "))).collect();
        let want = [
            ("Le", "Le"),
            ("A380", "A trois cent quatre-vingts"),
            ("vole,", "vole"),
            ("1/2", "un demi"),
            ("tour,", "tour"),
            ("60 cl", "soixante centilitres"),
            ("&", "et"),
            ("alkove.ai", "alkove point a i"),
        ];
        assert_eq!(said, want.map(|(s, w)| (s.to_string(), w.to_string())));
    }

    #[test]
    fn nouns() {
        use super::{spoken_with, Nouns};
        let n = |lang: &str, table: &str, text: &str| spoken_with(text, lang, Some(&Nouns::parse(table)));
        assert_eq!(n("fr", "f heure\nf fois", "1 heure, 21 fois, 1 jour"), "une heure, vingt et une fois, un jour");
        assert_eq!(n("fr", "f gousses\nf cuillère", "1 à 2 gousses, 1/2 cuillère, 1 ou 2 jours"), "une à deux gousses, une demi cuillère, un ou deux jours");
        assert_eq!(n("es", "f casa", "1 casa"), "una casa");
        assert_eq!(n("ro", "f casă\nn scaun\nn scaune", "1 casă, 2 scaune"), "o casă, două scaune");
        assert_eq!(n("de", "f Frau\nf frau", "1 Frau"), "eine Frau");
        assert_eq!(n("pl", "f kobiety\nn okno", "2 kobiety, 1 okno"), "dwie kobiety, jedno okno");
        assert_eq!(n("sv", "n barn", "1 barn"), "ett barn");
        assert_eq!(n("fr", "f -ette\nf -ées\nm musée", "1 courgette, 21 pincées, 1 musée, 1 et"), "une courgette, vingt et une pincées, un musée, un et");
    }

    #[test]
    fn untouched() {
        t("fr", "bonjour Alkove", "bonjour Alkove");
        t("ja", "3 km", "3 km");
        t("en", "mp3", "mp3");
    }
}
