//! cargo run --release --example commands_live -- <engine dir: alkove-cue-1.alk, alkove-spot-1*.alk, alkove-lex-1-<lang>.alk> <language head .alk> <dir: index.tsv + audio.f32> <lang> <other lang>: clips streamed through Spot as an app runs it (gated tops, two languages, the language head), each utterance's language and command, and with its own phrase taken away, as one JSON line.

use std::sync::Arc;
use std::time::Instant;

use alkove_core::lex::Lex;
use alkove_core::spot::commands::{Command, Commands, GAP};
use alkove_core::spot::{Spot, SpotModels};
use alkove_engine::Model;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dir, head, data, lang, other) = (&a[1], &a[2], &a[3], &a[4], &a[5]);
    let load = |p: String| Arc::new(Model::load(&std::fs::read(&p).unwrap_or_else(|_| panic!("{p}"))).unwrap());
    let mut models = SpotModels::new(&load(format!("{dir}/alkove-cue-1.alk")), &load(format!("{dir}/alkove-spot-1.alk")));
    for l in [lang, other] {
        models.add(&load(format!("{dir}/alkove-spot-1-{l}.alk"))).unwrap();
    }
    models.set_lang(&load(head.clone())).unwrap();
    let index = std::fs::read_to_string(format!("{data}/index.tsv")).unwrap();
    let raw = std::fs::read(format!("{data}/audio.f32")).unwrap();
    let pcm: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let mut clips = Vec::new();
    let mut at = 0;
    for line in index.lines() {
        let mut f = line.splitn(3, '\t');
        let n: usize = f.next().unwrap().parse().unwrap();
        let (intent, text) = (f.next().unwrap().to_string(), f.next().unwrap_or("").to_string());
        clips.push((intent, text, pcm[at..at + n].to_vec()));
        at += n;
    }
    let mut by: Vec<Command> = Vec::new();
    for (intent, text, _) in &clips {
        let k = by.iter().position(|c| c.id == *intent).unwrap_or_else(|| {
            by.push(Command { id: intent.clone(), phrases: vec![] });
            by.len() - 1
        });
        if !by[k].phrases.contains(text) {
            by[k].phrases.push(text.clone());
        }
    }
    let mut lex = Lex::new(&load(format!("{dir}/alkove-lex-1-{lang}.alk"))).unwrap();
    let cmds = Commands::compile(&by, &[], lang, &mut lex).unwrap();
    let (mut n, mut one, mut lang_ok, mut exact, mut intent, mut kept, mut decode_ms) = (0, 0, 0, 0, 0, 0, 0.0);
    let (mut out_same, mut out_other) = (0, 0);
    let mut gaps = Vec::new();
    for (want, text, x) in &clips {
        let mut spot = Spot::new(&models).unwrap();
        spot.set_keep(true);
        let mut audio = vec![0.0f32; 8000];
        audio.extend_from_slice(x);
        audio.extend(std::iter::repeat_n(0.0, 24000));
        for c in audio.chunks(1600) {
            spot.push(c, |_, _, _| {});
        }
        let us = spot.take_utterances();
        n += 1;
        one += (us.len() == 1) as usize;
        let Some(u) = us.iter().max_by_key(|u| u.to - u.from) else { continue };
        lang_ok += (u.lang().map(|(l, _)| l) == Some(lang.as_str())) as usize;
        let frames = &u.frames.iter().find(|(l, _)| l == lang).unwrap().1;
        let t0 = Instant::now();
        let h = cmds.decode(frames, &u.speech);
        decode_ms += t0.elapsed().as_secs_f64() * 1000.0;
        if let Some(h) = h {
            exact += (h.phrase == text.trim()) as usize;
            intent += (h.id == *want) as usize;
            kept += (h.id == *want && h.gap >= GAP) as usize;
            if h.id == *want {
                gaps.push(h.gap);
            }
        }
        // its own phrase taken away: the best other phrase, given when it leads another command's by GAP
        let s = cmds.scores(frames, &u.speech);
        let t_len = frames.len().min(u.speech.len()) as f64;
        let others: Vec<usize> = (0..s.len()).filter(|&i| cmds.phrase(i).0 != text.trim()).collect();
        if let Some(&b) = others.iter().max_by(|&&a, &&c| s[a].partial_cmp(&s[c]).unwrap()) {
            let next = others.iter().filter(|&&i| cmds.phrase(i).1 != cmds.phrase(b).1).fold(f64::NEG_INFINITY, |a, &i| a.max(s[i]));
            if (s[b] - next) / t_len >= GAP {
                if cmds.phrase(b).1 == want {
                    out_same += 1
                } else {
                    out_other += 1
                }
            }
        }
    }
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pc = |k: usize| (1000.0 * k as f64 / n as f64).round() / 10.0;
    println!(
        "{{\"lang\": \"{lang}\", \"other\": \"{other}\", \"clips\": {n}, \"phrases\": {}, \"one_utterance\": {}, \"language\": {}, \"exact\": {}, \"intent\": {}, \"given_right\": {}, \"out_of_list_given_same\": {}, \"out_of_list_given_other\": {}, \"decode_ms\": {:.1}, \"gap_p10\": {:.3}}}",
        cmds.len(),
        pc(one),
        pc(lang_ok),
        pc(exact),
        pc(intent),
        pc(kept),
        pc(out_same),
        pc(out_other),
        decode_ms / n as f64,
        gaps.get(gaps.len() / 10).copied().unwrap_or(f64::NAN)
    );
}
