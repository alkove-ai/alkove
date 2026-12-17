//! cargo run --release --example whisper -- head|told|listener|chain <models dir> <list.tsv>, for lab/tse/whisper_sdk.py. list.tsv: name, 16 kHz 16-bit WAV. One JSON line per recording.
//! head: the whisper head's scores on the recording itself, 30 ms each. told: [start, at, over] in seconds of each whisper a live input tells on it, over null when it lasts to the end. listener: the same from the whisper listener, Cue alone, each whisper's end for over. chain: an agent input's events on it, with whispers let through and without, the two outputs' and the mic's power every 30 ms in dB, and the phrases' times and power.

use std::sync::Arc;

use alkove_core::pipeline::{Out, Pipeline, PipelineOptions};
use alkove_core::{js, Value, Whisper};
use alkove_engine::Model;

fn obj(f: &[(&str, Value)]) -> Value {
    Value::Obj(f.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
}

fn json(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(x) if x.is_finite() => x.to_string(),
        Value::Str(s) => format!("{s:?}"),
        Value::Arr(a) => format!("[{}]", a.iter().map(json).collect::<Vec<_>>().join(",")),
        Value::Obj(f) => format!("{{{}}}", f.iter().map(|(k, v)| format!("{k:?}:{}", json(v))).collect::<Vec<_>>().join(",")),
        _ => "null".into(),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let load = |f: &str| Arc::new(Model::load(&std::fs::read(format!("{}/{f}", a[2])).unwrap()).unwrap());
    let cue = load("alkove-cue-1.alk");
    let focus = load("alkove-focus-1.alk");
    let timbre = load("alkove-timbre-1.alk");
    let db = |x: &[f32]| js::to_fixed(10.0 * (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64 + 1e-12).log10(), 1);
    let levels = |x: &[f32]| x.as_chunks::<480>().0.iter().map(|c| format!("{}", db(c))).collect::<Vec<_>>().join(",");
    for line in std::fs::read_to_string(&a[3]).unwrap().lines() {
        let (name, path) = line.split_once('\t').unwrap();
        let wav = std::fs::read(path).unwrap();
        let pcm: Vec<f32> = wav[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
        if a[1] == "head" {
            let mut w = Whisper::new(&cue).unwrap();
            let scores: Vec<String> = pcm
                .as_chunks::<480>()
                .0
                .iter()
                .map(|c| {
                    w.step(c);
                    format!("{:.3}", w.score())
                })
                .collect();
            println!("{{\"name\":\"{name}\",\"scores\":[{}]}}", scores.join(","));
            continue;
        }
        if a[1] == "told" {
            let o = PipelineOptions::from_value(&obj(&[("chain", obj(&[("lowPower", true.into())]))])).unwrap();
            let mut p = Pipeline::new(Some(&focus), Some(&cue), None, o).unwrap();
            let mut told: Vec<(f64, f64, Option<f64>)> = Vec::new();
            for hop in pcm.as_chunks::<256>().0 {
                p.step(hop, f64::INFINITY);
                for o in p.drain() {
                    if let Out::Event(e) = o {
                        let time = |k: &str| e.get("data").and_then(|d| d.get(k)).and_then(Value::num);
                        match (e.get("code").and_then(Value::str), time("start"), time("at")) {
                            (Some("speech.whisper"), Some(start), Some(at)) => told.push((start, at, None)),
                            (Some("speech.whisper"), None, over) => told.last_mut().unwrap().2 = over,
                            _ => {}
                        }
                    }
                }
            }
            println!(
                "{{\"name\":\"{name}\",\"seconds\":{:.1},\"told\":[{}]}}",
                pcm.len() as f64 / 16000.0,
                told.iter().map(|(start, at, over)| format!("[{start:.3},{at:.3},{}]", over.map_or("null".into(), |t| format!("{t:.3}")))).collect::<Vec<_>>().join(",")
            );
            continue;
        }
        if a[1] == "listener" {
            let mut p = Pipeline::new(None, Some(&cue), None, PipelineOptions::from_value(&obj(&[("whispers", true.into())])).unwrap()).unwrap();
            let mut told: Vec<[Option<f64>; 3]> = Vec::new();
            for hop in pcm.as_chunks::<256>().0 {
                p.step(hop, f64::INFINITY);
                for o in p.drain() {
                    if let Out::Event(e) = o {
                        let time = |k: &str| e.get(k).and_then(Value::num);
                        match e.get("type").and_then(Value::str) {
                            Some("whisperstart") => told.push([time("start"), time("at"), None]),
                            _ => told.last_mut().unwrap()[2] = time("end"),
                        }
                    }
                }
            }
            let t = |x: &Option<f64>| x.map_or("null".into(), |t| format!("{t:.3}"));
            println!(
                "{{\"name\":\"{name}\",\"seconds\":{:.1},\"told\":[{}]}}",
                pcm.len() as f64 / 16000.0,
                told.iter().map(|r| format!("[{}]", r.iter().map(t).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(",")
            );
            continue;
        }
        let run = |whisper: bool| {
            let chain = obj(&[("levels", true.into()), ("near", true.into()), ("whispers", whisper.into())]);
            let o = PipelineOptions::from_value(&obj(&[("chain", chain), ("turn", true.into()), ("output", obj(&[("utterance", true.into())]))])).unwrap();
            let mut p = Pipeline::new(Some(&focus), Some(&cue), None, o).unwrap();
            p.attach_timbre(&timbre).unwrap();
            let (mut out, mut events) = (Vec::new(), Vec::new());
            for hop in [&pcm[..], &[0.0; 32000]].concat().as_chunks::<256>().0 {
                out.extend_from_slice(p.step(hop, f64::INFINITY));
                for o in p.drain() {
                    match o {
                        Out::Event(v) => events.push(v),
                        Out::Utterance { pcm, start, end, .. } => {
                            let x: Vec<f32> = pcm.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
                            events.push(obj(&[
                                ("type", "utterance".into()),
                                ("start", start.into()),
                                ("end", end.into()),
                                ("seconds", (x.len() as f64 / 16000.0).into()),
                                ("db", Value::Str(levels(&x))),
                            ]));
                        }
                        _ => {}
                    }
                }
            }
            (out, events)
        };
        let ((on, events), (off, before)) = (run(true), run(false));
        let same = on.iter().zip(&off).all(|(a, b)| a.to_bits() == b.to_bits());
        let list = |v: &[Value]| v.iter().map(json).collect::<Vec<_>>().join(",");
        println!(
            "{{\"name\":\"{name}\",\"same\":{same},\"events\":[{}],\"before\":[{}],\"on\":[{}],\"off\":[{}],\"mic\":[{}]}}",
            list(&events),
            list(&before),
            levels(&on),
            levels(&off),
            levels(&pcm)
        );
    }
}
