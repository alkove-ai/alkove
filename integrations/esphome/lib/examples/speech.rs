// cargo run --release -p alkove-spot-esp --example speech -- spot.mcu audio.wav [stop_secs]: the speech events of a 16 kHz mono 16-bit WAV through the C API, as the component feeds it

use alkove_spot_esp::*;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let model: &'static [u8] = Box::leak(std::fs::read(&a[1]).unwrap().into_boxed_slice());
    let wav = std::fs::read(&a[2]).unwrap();
    let data = wav.windows(4).position(|w| w == b"data").expect("no data chunk") + 8;
    let pcm: Vec<i16> = wav[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let stop = a.get(3).map_or(0.6, |x| x.parse().unwrap());
    unsafe {
        let s = alk_spot_new(model.as_ptr(), model.len(), 8);
        assert!(!s.is_null());
        alk_spot_set_speech(s, 0.7, 0.4, 0.2, stop);
        let mut wake = [AlkWake::default(); 4];
        let mut out = [AlkSpeech::default(); 8];
        for block in pcm.chunks(512) {
            alk_spot_push(s, block.as_ptr(), block.len(), wake.as_mut_ptr(), wake.len());
            let n = alk_spot_take_speech(s, out.as_mut_ptr(), out.len());
            for e in &out[..n] {
                match e.kind {
                    1 => println!("speech start {:6.2} s", e.start),
                    _ => println!("speech end   {:6.2}-{:6.2} s", e.start, e.end),
                }
            }
        }
    }
}
