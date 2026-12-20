use alkove_core::tts::{Part, Phone, Tts};
use alkove_core::value::{obj, Value};
use alkove_engine::Model;

use crate::core::{answer, input, made};
use crate::shared;

// Safety: `m` and `lex` are live models: the voice's and Lex's French one
#[no_mangle]
pub unsafe extern "C" fn alk_tts(m: *const Model, lex: *const Model) -> *mut Tts {
    made(Tts::new(&shared(m), &shared(lex)))
}

// Safety: `t` comes from `alk_tts`, freed once.
#[no_mangle]
pub unsafe extern "C" fn alk_tts_free(t: *mut Tts) {
    drop(Box::from_raw(t));
}

// Safety: `t` is live; out { voices, sampleRate }
#[no_mangle]
pub unsafe extern "C" fn alk_tts_info(t: *mut Tts) -> i32 {
    answer(Ok(obj([("voices", (*t).voices().into()), ("sampleRate", ((*t).sample_rate() as f64).into())])))
}

fn phone(p: Phone) -> Value {
    Value::Arr(vec![p.name.into(), p.start.into(), p.end.into()])
}

// Safety: `t` is live; in { text, voice, speed, timed }, out [audio or a sound's name]; timed, audio is { audio, phones: [[name, start, end]] }, in seconds
#[no_mangle]
pub unsafe extern "C" fn alk_tts_speak(t: *mut Tts) -> i32 {
    answer((|| {
        let v = input()?;
        let speed = v.get("speed").and_then(Value::num).unwrap_or(1.0) as f32;
        let timed = v.get("timed").and_then(Value::bool).unwrap_or(false);
        let parts = (*t).speak_timed(v.get("text").and_then(Value::str).unwrap_or(""), v.get("voice").and_then(Value::str).unwrap_or(""), speed)?;
        Ok(Value::Arr(
            parts
                .into_iter()
                .map(|part| match part {
                    (Part::Audio(a), phones) if timed => obj([("audio", Value::Floats(a)), ("phones", Value::Arr(phones.into_iter().map(phone).collect()))]),
                    (Part::Audio(a), _) => Value::Floats(a),
                    (Part::Sound(s), _) => Value::Str(s),
                })
                .collect(),
        ))
    })())
}
