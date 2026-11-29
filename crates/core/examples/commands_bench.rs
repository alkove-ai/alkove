//! cargo run --release --example commands_bench -- <dir of alkove-lex-1-<lang>.alk> <dir of index.tsv + frames.f32> <lang> [limit] [threads]: the closed-list commands bench of lab/tse/cmd_bench.py with the SDK's readings, each intent a command, each distinct text a phrase.

use std::sync::Arc;
use std::time::Instant;

use alkove_core::lex::Lex;
use alkove_core::spot::commands::{Command, Commands};
use alkove_core::spot::CLASSES;
use alkove_engine::Model;

fn quantile(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        f64::NAN
    } else {
        v[((v.len() - 1) as f64 * q).round() as usize]
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (lex_dir, data, lang) = (&args[1], &args[2], &args[3]);
    let limit: usize = args.get(4).map_or(usize::MAX, |n| n.parse().unwrap());
    let threads: usize = args.get(5).map_or(2, |n| n.parse().unwrap());
    let index = std::fs::read_to_string(format!("{data}/index.tsv")).unwrap();
    let raw = std::fs::read(format!("{data}/frames.f32")).unwrap();
    let floats: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let mut clips = Vec::new();
    let mut at = 0;
    for line in index.lines() {
        let mut f = line.splitn(3, '\t');
        let t: usize = f.next().unwrap().parse().unwrap();
        let (intent, text) = (f.next().unwrap().to_string(), f.next().unwrap_or("").to_string());
        let logp: Vec<Vec<f32>> = (0..t).map(|i| floats[at + i * CLASSES..at + (i + 1) * CLASSES].to_vec()).collect();
        let speech = floats[at + t * CLASSES..at + t * CLASSES + t].to_vec();
        at += t * CLASSES + t;
        clips.push((intent, text, logp, speech));
    }
    let mut by: Vec<Command> = Vec::new();
    for (intent, text, _, _) in &clips {
        let k = by.iter().position(|c| c.id == *intent).unwrap_or_else(|| {
            by.push(Command { id: intent.clone(), phrases: vec![] });
            by.len() - 1
        });
        if !by[k].phrases.contains(text) {
            by[k].phrases.push(text.clone());
        }
    }
    let model = Arc::new(Model::load(&std::fs::read(format!("{lex_dir}/alkove-lex-1-{lang}.alk")).unwrap()).unwrap());
    let mut lex = Lex::new(&model).unwrap();
    let t0 = Instant::now();
    let cmds = Commands::compile(&by, &[], lang, &mut lex).unwrap();
    println!("{} commands, {} phrases, {} readings, compiled in {:.1} s", by.len(), cmds.len(), cmds.readings(), t0.elapsed().as_secs_f64());
    let names: Vec<(String, String)> = (0..cmds.len())
        .map(|i| {
            let (t, c) = cmds.phrase(i);
            (t.to_string(), c.to_string())
        })
        .collect();
    let clips = &clips[..clips.len().min(limit)];
    let t1 = Instant::now();
    let rows: Vec<(usize, Vec<f64>, usize)> = std::thread::scope(|sc| {
        let chunks: Vec<_> = clips
            .chunks(clips.len().div_ceil(threads))
            .enumerate()
            .map(|(c, part)| {
                let (cmds, names) = (&cmds, &names);
                sc.spawn(move || {
                    part.iter()
                        .enumerate()
                        .map(|(i, (_, text, logp, speech))| {
                            let own = names.iter().position(|(t, _)| t == text.trim()).unwrap_or(usize::MAX);
                            let _ = c;
                            (own, cmds.scores(logp, speech), i)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        chunks.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let secs = t1.elapsed().as_secs_f64();
    let best_other = |s: &[f64], skip: usize, cmd: &str| (0..s.len()).filter(|&i| i != skip && names[i].1 != cmd).fold(f64::NEG_INFINITY, |a, i| a.max(s[i]));
    let (mut exact, mut intent, mut n) = (0, 0, 0);
    let mut gap_right = Vec::new();
    let mut out_gap = Vec::new();
    let mut out_same = Vec::new();
    for (k, (own, s, _)) in rows.iter().enumerate() {
        if *own == usize::MAX {
            continue;
        }
        let t = clips[k].2.len() as f64;
        n += 1;
        let b = (0..s.len()).fold(0, |a, i| if s[i] > s[a] { i } else { a });
        exact += (b == *own) as usize;
        intent += (names[b].1 == names[*own].1) as usize;
        if names[b].1 == names[*own].1 {
            gap_right.push((s[b] - best_other(s, usize::MAX, &names[b].1)) / t);
        }
        // its own phrase taken away: the best other phrase, its command's lead over another command
        let b2 = (0..s.len()).filter(|&i| i != *own).fold(usize::MAX, |a, i| if a == usize::MAX || s[i] > s[a] { i } else { a });
        let g2 = (s[b2] - best_other(s, *own, &names[b2].1)) / t;
        out_gap.push(g2);
        out_same.push(names[b2].1 == names[*own].1);
    }
    let mut g = gap_right.clone();
    let th90 = quantile(&mut g, 0.10);
    let th95 = quantile(&mut g, 0.05);
    let acc = |th: f64, same: bool| out_gap.iter().zip(&out_same).filter(|(x, s)| **x >= th && **s == same).count() as f64 / out_gap.len() as f64;
    for th in [0.1, 0.15, 0.2, 0.25, 0.3] {
        let kept = gap_right.iter().filter(|&&g| g >= th).count() as f64 / n as f64;
        println!(
            "{lang} gap {th}: right kept {:.1} % of all clips, out of list accepted, another command {:.1} %, its own command {:.1} %",
            100.0 * kept,
            100.0 * acc(th, false),
            100.0 * acc(th, true)
        );
    }
    println!(
        "{lang}: {n} clips, exact {:.2} %, intent {:.2} %, decode {:.1} ms per clip ({threads} threads); gap keeping 90 % {th90:.3}, 95 % {th95:.3}; out of list accepted, another command {:.1} % / {:.1} %, its own command {:.1} % / {:.1} % (90 % / 95 % kept)",
        100.0 * exact as f64 / n as f64, 100.0 * intent as f64 / n as f64, 1000.0 * secs * threads as f64 / clips.len() as f64,
        100.0 * acc(th90, false), 100.0 * acc(th95, false), 100.0 * acc(th90, true), 100.0 * acc(th95, true)
    );
}
