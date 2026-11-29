//! cargo run --release -p alkove-core --example spot_speed -- <dir of alkove-cue-1.alk, alkove-spot-1.alk and alkove-spot-1-<lang>.alk> speech.wav [lang]: Spot's cost per second of audio, the top always on and cut while the speech head hears nobody, on the clip between 3 s silences, 20 times

use std::sync::Arc;
use std::time::Instant;

use alkove_core::spot::{Spot, SpotModels};
use alkove_engine::Model;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let lang = a.get(3).map_or("fr", String::as_str);
    let load = |f: &str| Arc::new(Model::load(&std::fs::read(format!("{}/{f}", a[1])).unwrap()).unwrap());
    let mut models = SpotModels::new(&load("alkove-cue-1.alk"), &load("alkove-spot-1.alk"));
    models.add(&load(&format!("alkove-spot-1-{lang}.alk"))).unwrap();
    let wav = std::fs::read(&a[2]).unwrap();
    let pcm: Vec<f32> = wav[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
    let one: Vec<f32> = [vec![0.0; 48000], pcm, vec![0.0; 48000]].concat();
    let audio: Vec<f32> = (0..20).flat_map(|_| one.iter().copied()).collect();
    let seconds = audio.len() as f64 / 16000.0;
    for gate in [false, true] {
        let mut spot = Spot::new(&models).unwrap();
        spot.set_gate(gate);
        let mut on = 0usize;
        let mut frames = 0usize;
        let t0 = Instant::now();
        spot.push(&audio, |_, f, _| {
            frames += 1;
            on += (f[0].1[0] != 0.0 || f[0].1[1] != -30.0) as usize;
        });
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / seconds;
        println!(
            "top {}: {ms:.2} ms per second of audio, the top on {:.0} % of the frames ({seconds:.0} s of audio)",
            if gate { "cut by the speech head" } else { "always on" },
            100.0 * on as f64 / frames as f64
        );
    }
}
