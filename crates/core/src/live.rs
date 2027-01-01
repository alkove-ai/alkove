use std::sync::Arc;

use alkove_engine::Model;

use crate::chain::{Chain, ChainEvent, ChainOptions};
use crate::level::Chunker;
use crate::pipeline::PrintThread;
use crate::resample::Resampler;
use crate::spot::{commands, Context, Listener, SpotModels};
use crate::turn::{FarClock, Turns};
use crate::value::Value;
use crate::{Error, FOCUS, RATE};

// the chain on a live stream at any rate, as the web's worklet and worker run it: down to 16 kHz, hop by hop, back up; out comes what is ready
pub struct Live {
    chain: Chain,
    down: Resampler,
    up: Resampler,
    hops: Chunker,
    hop: Vec<f32>,
    in16: Vec<f32>,
    out16: Vec<f32>,
    turns: Option<Turns>,
    turned: Vec<Value>,
    far: FarClock,
    timbre: Option<Arc<Model>>,
    // without a print from the host, one learned from the stream, Timbre off the pushing thread
    auto: Option<PrintThread>,
    // the language of each utterance on the cleaned stream, and Focus's lag in seconds
    spot: Option<(Listener, f64)>,
}

impl Live {
    pub fn new(focus: &Arc<Model>, cue: Option<&Arc<Model>>, rate: f64, opts: ChainOptions) -> Result<Live, Error> {
        Ok(Live {
            chain: Chain::new(focus, cue, opts)?,
            down: Resampler::new(rate, RATE, false)?,
            up: Resampler::new(RATE, rate, false)?,
            hops: Chunker::new(FOCUS.chunk),
            hop: vec![0.0; FOCUS.chunk],
            in16: Vec::new(),
            out16: Vec::new(),
            turns: None,
            turned: Vec::new(),
            far: FarClock::default(),
            timbre: None,
            auto: None,
            spot: None,
        })
    }

    // the language head on Focus's output when these models run it (two languages or more); nothing otherwise
    pub fn attach_spot(&mut self, models: &SpotModels) -> Result<(), Error> {
        self.spot = if models.hears_langs() { Some((Listener::new(models, Vec::new(), Context::Anywhere)?, self.chain.focus_lag() as f64 / RATE)) } else { None };
        Ok(())
    }

    // Timbre for the far pass, the sample Focus takes from the stream, and the print it learns there when the host gave none
    pub fn attach_timbre(&mut self, timbre: &Arc<Model>) -> Result<(), Error> {
        self.chain.attach_timbre(timbre)?;
        self.timbre = Some(timbre.clone());
        // a PrintThread learns only from Cue's phrases: without Cue it would wait forever
        if !self.chain.has_print() && self.chain.has_cue() {
            self.auto = Some(PrintThread::new(timbre)?);
        }
        Ok(())
    }

    // the host's print, kept as it is; None learns one from the stream again
    pub fn set_print(&mut self, print: Option<&[f32]>) -> Result<(), Error> {
        self.chain.set_print(print)?;
        self.auto = match (print, &self.timbre) {
            (None, Some(t)) if self.chain.has_cue() => Some(PrintThread::new(t)?),
            _ => None,
        };
        Ok(())
    }

    // `learn`, `voiceprint` and the `print.*` diags of the print learned from the stream, since the last call
    pub fn take_learned(&mut self) -> Vec<Value> {
        self.auto.as_mut().map_or_else(Vec::new, PrintThread::take)
    }

    // the user's turns and the far end's interruptions, as an agent input gives them
    pub fn set_turns(&mut self, turns: Option<Turns>) {
        self.turns = turns;
    }

    // the far end (the agent's voice) speaks or stops
    pub fn far_end_active(&mut self, on: bool) {
        self.far.set(on);
    }

    // the turns', interruptions' and languages' events since the last call
    pub fn take_turned(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.turned)
    }

    pub fn chain(&self) -> &Chain {
        &self.chain
    }

    pub fn chain_mut(&mut self) -> &mut Chain {
        &mut self.chain
    }

    // samples at the stream's rate in, the processed ones that are ready appended to `out`; event times on the 16 kHz clock of the stream
    pub fn push(&mut self, pcm: &[f32], out: &mut Vec<f32>, events: &mut Vec<ChainEvent>) {
        self.in16.clear();
        self.out16.clear();
        self.down.push(pcm, &mut self.in16);
        let mut at = 0;
        while let Some(h) = self.hops.next(&self.in16, &mut at) {
            self.hop.copy_from_slice(h);
            #[cfg(not(target_arch = "wasm32"))]
            let t0 = std::time::Instant::now();
            let from = events.len();
            let far_quiet_ms = self.far.tick(1000.0 * FOCUS.chunk as f64 / RATE);
            self.chain.far_end(far_quiet_ms <= 0.0);
            self.out16.extend_from_slice(self.chain.step(&self.hop, events));
            if let Some(t) = &mut self.turns {
                if t.hop(&events[from..], far_quiet_ms, &mut self.turned) {
                    self.chain.reset_turn();
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.chain.spent(t0.elapsed().as_secs_f64() * 1e3);
            if let Some(a) = &mut self.auto {
                for e in &events[from..] {
                    if let ChainEvent::Focus { t } = *e {
                        if !a.hop(&mut self.chain, &self.hop, far_quiet_ms, t) {
                            self.auto = None;
                            break;
                        }
                    }
                }
            }
        }
        if let Some((l, shift)) = &mut self.spot {
            l.push(&self.out16, |_| {});
            for u in l.take_utterances() {
                self.turned.extend(commands::utterance_events(&u, &[], *shift));
            }
        }
        self.up.push(&self.out16, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // the SDK's own models and fixtures (packages/alkove): skipped where they are not fetched
    fn models() -> Option<[Arc<Model>; 3]> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove/.cache/models");
        let load = |n: &str| std::fs::read(root.join(n)).ok().map(|b| Arc::new(Model::load(&b).unwrap()));
        Some([load("alkove-focus-1.alk")?, load("alkove-cue-1.alk")?, load("alkove-timbre-1.alk")?])
    }

    fn voice() -> Vec<f32> {
        let b = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove/test/fixtures/enroll.wav")).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
        b[at..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect()
    }

    fn run(live: &mut Live, pcm: &[f32], seconds: usize) -> Vec<Value> {
        let (mut out, mut events, mut learned) = (Vec::new(), Vec::new(), Vec::new());
        for block in pcm.chunks(1600).cycle().take(seconds * 10) {
            live.push(block, &mut out, &mut events);
            learned.extend(live.take_learned());
        }
        learned
    }

    fn kinds(v: &[Value]) -> Vec<&str> {
        v.iter().filter_map(|e| e.get("type").and_then(Value::str)).collect()
    }

    #[test]
    fn the_language_head_alone_tells_each_utterances_language() {
        let Some([f, c, _]) = models() else { return };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove/.cache/models");
        let load = |n: &str| Arc::new(Model::load(&std::fs::read(root.join(n)).unwrap()).unwrap());
        let mut spot = SpotModels::new(&c, &load("alkove-spot-1.alk"));
        spot.set_lang(&load("alkove-spot-1-lang.alk")).unwrap();
        spot.add_langs(&["fr".into(), "en".into()]).unwrap();
        assert!(spot.only(&[]).unwrap().tops.is_empty());
        let b = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/alkove/test/fixtures/speech.wav")).unwrap();
        let pcm: Vec<f32> = b[44..].as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as f32 / 32768.0).collect();
        let audio = [pcm, vec![0.0; 2 * RATE as usize]].concat();
        let mut listener = Listener::new(&spot, Vec::new(), Context::Anywhere).unwrap();
        listener.push(&audio, |_| {});
        let raw = listener.events();
        let mut live = Live::new(&f, Some(&c), RATE, ChainOptions::default()).unwrap();
        live.attach_spot(&spot).unwrap();
        let (mut out, mut events) = (Vec::new(), Vec::new());
        live.push(&audio, &mut out, &mut events);
        let focus = live.take_turned();
        for e in [&raw, &focus] {
            let langs: Vec<&str> = e.iter().filter(|v| v.get("type").and_then(Value::str) == Some("language")).filter_map(|v| v.get("lang").and_then(Value::str)).collect();
            assert_eq!(langs, ["fr"], "{e:?}");
        }
        spot.lang = None;
        live.attach_spot(&spot).unwrap();
        live.push(&audio, &mut out, &mut events);
        assert!(live.take_turned().is_empty(), "no head, no language");
    }

    #[test]
    fn without_a_print_the_stream_gives_one() {
        let Some([f, c, t]) = models() else { return };
        let mut live = Live::new(&f, Some(&c), RATE, ChainOptions::default()).unwrap();
        live.attach_timbre(&t).unwrap();
        let learned = run(&mut live, &voice(), 20);
        assert!(live.chain().has_print(), "{:?}", kinds(&learned));
        assert!(kinds(&learned).contains(&"voiceprint"), "{:?}", kinds(&learned));
    }

    #[test]
    fn without_cue_no_print_is_learned() {
        let Some([f, _, t]) = models() else { return };
        let mut live = Live::new(&f, None, RATE, ChainOptions::default()).unwrap();
        live.attach_timbre(&t).unwrap();
        assert!(live.auto.is_none());
        live.set_print(None).unwrap();
        assert!(live.auto.is_none());
        assert!(run(&mut live, &voice(), 5).is_empty());
        assert!(!live.chain().has_print());
    }

    #[test]
    fn the_learned_print_lands_on_the_same_hop_however_fast_the_stream_comes() {
        let Some([f, c, t]) = models() else { return };
        let pcm: Vec<f32> = voice().iter().cycle().take(12 * RATE as usize).copied().collect();
        // never cut: a busy machine would drop the separator in one of the two
        let run = |pause: u64| {
            let mut live = Live::new(&f, Some(&c), RATE, ChainOptions { low_power: Some(false), ..ChainOptions::default() }).unwrap();
            live.attach_timbre(&t).unwrap();
            let (mut out, mut events, mut at) = (Vec::new(), Vec::new(), Vec::new());
            for (k, b) in pcm.chunks(FOCUS.chunk).enumerate() {
                live.push(b, &mut out, &mut events);
                at.extend(live.take_learned().iter().map(|_| k));
                std::thread::sleep(std::time::Duration::from_millis(pause));
            }
            (out, at)
        };
        let (out, at) = run(0);
        assert!(!at.is_empty());
        assert!((out, at) == run(2));
    }

    #[test]
    fn nothing_is_learned_while_the_far_end_speaks_or_over_the_hosts_print() {
        let Some([f, c, t]) = models() else { return };
        let mut live = Live::new(&f, Some(&c), RATE, ChainOptions::default()).unwrap();
        live.attach_timbre(&t).unwrap();
        live.far_end_active(true);
        assert!(run(&mut live, &voice(), 20).is_empty());
        assert!(!live.chain().has_print());
        live.far_end_active(false);
        live.set_print(Some(&[0.1; 192])).unwrap();
        assert!(run(&mut live, &voice(), 20).is_empty());
    }
}
