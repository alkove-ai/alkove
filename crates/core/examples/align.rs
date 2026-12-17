//! cargo run --release --example align -- <models dir> <lang> <scenes.tsv> <gate: 0|1>: the aligner on recordings, for lab/tse/speech_align.py sdk. scenes.tsv: name, 16 kHz 16-bit WAV, text file. One JSON line per scene: reading [[index, told at]], live [[index, start, end, told at]], whole [[index, start, end]].

use std::sync::Arc;
use std::time::Instant;

use alkove_core::lex::Lex;
use alkove_core::spot::align::{Aligner, Transcript, Whole};
use alkove_core::spot::{Spot, SpotModels};
use alkove_engine::Model;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let load = |f: String| Arc::new(Model::load(&std::fs::read(format!("{}/{f}", a[1])).unwrap()).unwrap());
    let mut models = SpotModels::new(&load("alkove-cue-1.alk".into()), &load("alkove-spot-1.alk".into()));
    models.add(&load(format!("alkove-spot-1-{}.alk", a[2]))).unwrap();
    let mut lex = Lex::new(&load(format!("alkove-lex-1-{}.alk", a[2]))).unwrap();
    for line in std::fs::read_to_string(&a[3]).unwrap().lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let wav = std::fs::read(f[1]).unwrap();
        let pcm: Vec<f32> = wav[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
        let t0 = Instant::now();
        let text = Transcript::compile(&std::fs::read_to_string(f[2]).unwrap(), &a[2], &mut lex).unwrap();
        let lexed = t0.elapsed().as_secs_f64();
        let mut frames: Vec<Vec<f32>> = Vec::new();
        let t0 = Instant::now();
        let kept = format!("{}.logp{}", f[1], a[4]);
        if let Ok(b) = std::fs::read(&kept) {
            let x: Vec<f32> = b.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            frames.extend(x.chunks(66).map(<[f32]>::to_vec));
        } else {
            let mut spot = Spot::new(&models).unwrap();
            spot.set_gate(a[4] == "1");
            spot.warm();
            spot.push(&[pcm, vec![0.0; 480 * 5]].concat(), |_, f, _| frames.push(f[0].1.to_vec()));
            std::fs::write(&kept, frames.iter().flatten().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        let spotted = t0.elapsed().as_secs_f64();
        let t0 = Instant::now();
        let mut w = Whole::new(text.clone());
        frames.iter().for_each(|f| w.step(f));
        let whole: Vec<String> = w.end().iter().map(|x| format!("[{},{:.3},{:.3}]", x.index, x.start, x.end)).collect();
        let wholed = t0.elapsed().as_secs_f64();
        let mut al = Aligner::new(text.clone(), 0);
        let mut live = Vec::new();
        let (mut now, mut reading) = (None, Vec::new());
        let t0 = Instant::now();
        for (k, f) in frames.iter().enumerate() {
            al.step(f, |x| live.push(format!("[{},{:.3},{:.3},{:.3}]", x.index, x.start, x.end, (k + 1) as f64 * 0.03)));
            if let Some((i, _)) = al.reading().filter(|r| Some(r.0) != now) {
                now = Some(i);
                reading.push(format!("[{i},{:.3}]", (k + 1) as f64 * 0.03));
            }
        }
        let ms = t0.elapsed().as_secs_f64() * 1e3 / frames.len() as f64;
        println!(
            "{{\"name\":\"{}\",\"reading\":[{}],\"live\":[{}],\"whole\":[{}],\"step_ms\":{ms:.4},\"lex_s\":{lexed:.3},\"spot_s\":{spotted:.2},\"whole_s\":{wholed:.3},\"seconds\":{:.1}}}",
            f[0],
            reading.join(","),
            live.join(","),
            whole.join(","),
            frames.len() as f64 * 0.03
        );
    }
}
