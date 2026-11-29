//! cargo run --release -p alkove-core --example compile -- <dir of alkove-lex-<lang>.alk>: lines "lang<TAB>text" on stdin, each word as the SDK compiles it on stdout (one JSON line: its variants' ids and probabilities, its warnings)

use std::io::BufRead;
use std::sync::Arc;

use alkove_core::lex::Lex;
use alkove_core::spot::compile;
use alkove_core::value::Value;
use alkove_engine::Model;

fn main() {
    let dir = std::env::args().nth(1).expect("the directory of the Lex files");
    let mut lex: Option<Lex> = None;
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("stdin");
        let Some((lang, text)) = line.split_once('\t') else { continue };
        let load = || Arc::new(Model::load(&std::fs::read(format!("{dir}/alkove-lex-{lang}.alk")).expect("read the .alk")).expect("load"));
        match &mut lex {
            None => lex = Some(Lex::new(&load()).expect("lex")),
            Some(l) if !l.langs().contains(&lang) => l.add(&load()).expect("lex"),
            _ => {}
        }
        match compile(text, &[lang.to_string()], None, lex.as_mut()) {
            Ok(w) => {
                let variants: Vec<String> = w.phonemes.iter().map(|v| format!("{{\"ids\": {:?}, \"p\": {}, \"lang\": {:?}}}", v.ids, v.p, v.lang)).collect();
                let short = w.warnings.iter().any(|x| x.get("code").and_then(Value::str) == Some("word.too-short"));
                println!("{{\"lang\": {lang:?}, \"text\": {text:?}, \"variants\": [{}], \"short\": {short}}}", variants.join(", "));
            }
            Err(e) => println!("{{\"lang\": {lang:?}, \"text\": {text:?}, \"error\": {:?}}}", e.to_string()),
        }
    }
}
