const CLOSING: &str = "\"'”’)]»";

fn space(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

fn alnum(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

fn ends(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

fn capital(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || ('À'..='Ö').contains(&c) || ('Ø'..='Ý').contains(&c) || c == 'Œ'
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The text with a full stop added when it ends without a mark.
pub(super) fn finished(text: &str) -> String {
    let body = text.trim_end_matches(space);
    if body.is_empty() {
        return text.to_string();
    }
    let last = body.rsplit(space).next().unwrap_or("");
    let marked =
        if alnum(last) { last.trim_end_matches(|c| CLOSING.contains(c)).chars().last().is_some_and(|c| ".!?…,;:".contains(c)) } else { last.chars().any(ends) || matches!(last, "," | ";" | ":") };
    if marked {
        text.to_string()
    } else {
        format!("{body}.")
    }
}

/// Paragraphs: split at a blank line.
pub(super) fn paragraphs(text: &str) -> Vec<String> {
    let cs: Vec<char> = text.chars().collect();
    let (mut out, mut cur, mut i) = (Vec::new(), String::new(), 0);
    while i < cs.len() {
        if cs[i] == '\n' {
            let mut j = i + 1;
            while j < cs.len() && (cs[j] == ' ' || cs[j] == '\t') {
                j += 1;
            }
            if j < cs.len() && cs[j] == '\n' {
                j += 1;
                while j < cs.len() && cs[j].is_whitespace() {
                    j += 1;
                }
                out.push(std::mem::take(&mut cur));
                i = j;
                continue;
            }
        }
        cur.push(cs[i]);
        i += 1;
    }
    out.push(cur);
    out
}

// an abbreviation or an initial before the final full stop
fn not_an_end(s: &str) -> bool {
    let Some(before) = s.strip_suffix('.') else { return false };
    let low = before.to_ascii_lowercase();
    let at_word = |n: usize| low.len() >= n && low.is_char_boundary(low.len() - n) && !low[..low.len() - n].chars().last().is_some_and(word_char);
    let abbreviation = ["mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "no", "inc", "ltd", "co", "e.g", "i.e", "a.m", "p.m"].iter().any(|a| low.ends_with(a) && at_word(a.len()));
    abbreviation || low.chars().last().is_some_and(|c| c.is_ascii_alphabetic()) && at_word(1)
}

/// The sentences of a paragraph, without a break after a title, an initial or inside a number.
pub(super) fn sentences(text: &str) -> Vec<String> {
    let mut norm = String::new();
    for c in text.chars() {
        if space(c) {
            if !norm.ends_with(' ') {
                norm.push(' ');
            }
        } else {
            norm.push(c);
        }
    }
    let cs: Vec<char> = norm.trim_matches(' ').chars().collect();
    let mut pieces: Vec<String> = Vec::new();
    let mut cur = String::new();
    for i in 0..cs.len() {
        if cs[i] == ' ' && i > 0 {
            let behind = ends(cs[i - 1]) || i > 1 && "\"')]".contains(cs[i - 1]) && ends(cs[i - 2]);
            let mut j = i + 1;
            if j < cs.len() && "\"'([".contains(cs[j]) {
                j += 1;
            } else if j < cs.len() && cs[j] == '«' {
                j += 1;
                if j < cs.len() && cs[j] == ' ' {
                    j += 1;
                }
            }
            let ahead = j < cs.len() && capital(cs[j]);
            if behind && ahead {
                pieces.push(std::mem::take(&mut cur));
                continue;
            }
        }
        cur.push(cs[i]);
    }
    pieces.push(cur);
    let (mut parts, mut current) = (Vec::new(), String::new());
    for piece in pieces {
        current = if current.is_empty() { piece } else { format!("{current} {piece}") };
        if !not_an_end(&current) {
            parts.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts.into_iter().filter(|p| alnum(p)).collect()
}

/// Smaller pieces: cut after commas and the like, else in two between words; none for a single word.
pub(super) fn shorter(text: &str) -> Vec<String> {
    let cs: Vec<char> = text.chars().collect();
    let (mut pieces, mut cur, mut i) = (Vec::new(), String::new(), 0);
    while i < cs.len() {
        if cs[i].is_whitespace() && i > 0 && ",;:—".contains(cs[i - 1]) {
            while i < cs.len() && cs[i].is_whitespace() {
                i += 1;
            }
            pieces.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(cs[i]);
        i += 1;
    }
    pieces.push(cur);
    if pieces.len() > 1 {
        return pieces;
    }
    let words: Vec<&str> = text.split(' ').collect();
    if words.len() < 2 {
        return Vec::new();
    }
    let half = words.len().div_ceil(2);
    vec![words[..half].join(" "), words[half..].join(" ")]
}

pub(super) fn question(sentence: &str) -> bool {
    sentence.trim_end_matches(|c| CLOSING.contains(c) || c == ' ').ends_with('?')
}

/// The text cut at the sounds it names between brackets ([rire]): Ok the text to say, Err a sound's name.
pub(super) fn sounds(text: &str) -> Vec<Result<&str, String>> {
    let mut out = Vec::new();
    let (mut from, mut i) = (0, 0);
    while let Some(open) = text[i..].find('[').map(|k| i + k) {
        let name = text[open + 1..].find(']').map(|k| &text[open + 1..open + 1 + k]);
        match name.filter(|n| (1..=24).contains(&n.chars().count()) && n.chars().all(|c| c.is_alphabetic() || c == '-' || c == '_')) {
            Some(n) => {
                if alnum(&text[from..open]) {
                    out.push(Ok(&text[from..open]));
                }
                out.push(Err(n.to_lowercase()));
                i = open + n.len() + 2;
                from = i;
            }
            None => i = open + 1,
        }
    }
    if alnum(&text[from..]) {
        out.push(Ok(&text[from..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_as_the_reference_cuts_them() {
        assert_eq!(
            sentences("M. Dupont arrive. Il est là ! « Vraiment ? » Oui. Le plan A. Puis 3 h. Ensuite rien... Fin"),
            ["M. Dupont arrive.", "Il est là !", "« Vraiment ? » Oui.", "Le plan A. Puis 3 h. Ensuite rien...", "Fin"]
        );
        assert_eq!(sentences("Il dit « Non. » Puis partit.  Elle (triste.) Reste."), ["Il dit « Non. » Puis partit.", "Elle (triste.)", "Reste."]);
    }

    #[test]
    fn a_final_mark_added_when_missing() {
        let got: Vec<String> = ["Bonjour", "Bonjour :)", "Bonjour.  ", "Tu viens ?»", "Bon,", "Ah ..."].iter().map(|t| finished(t)).collect();
        assert_eq!(got, ["Bonjour.", "Bonjour :).", "Bonjour.  ", "Tu viens ?»", "Bon,", "Ah ..."]);
    }

    #[test]
    fn shorter_pieces_and_paragraphs() {
        assert_eq!(shorter("Un, deux; trois: quatre"), ["Un,", "deux;", "trois:", "quatre"]);
        assert_eq!(shorter("un deux trois"), ["un deux", "trois"]);
        assert!(shorter("mot").is_empty());
        assert_eq!(paragraphs("A.\n\nB.\n \n\n C.\nD."), ["A.", "B.", "C.\nD."]);
        assert!(question("Tu viens ?» "));
    }

    #[test]
    fn sounds_between_brackets() {
        let got = sounds("[rire] Ah oui ! [Soupir] Bon. [pas un bruit 1] fin");
        assert_eq!(got, [Err("rire".to_string()), Ok(" Ah oui ! "), Err("soupir".to_string()), Ok(" Bon. [pas un bruit 1] fin")]);
        assert_eq!(sounds("..."), []);
    }
}
