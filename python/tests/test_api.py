"""What the Python API promises, beyond the digests: shapes, conversions, errors, threads."""

import threading
import wave

import numpy as np
import pytest

import alkove
from test_digests import FIXTURES, load, stream


@pytest.fixture(scope="module")
def models():
    return load(["focus", "cue"])


def mix():
    with wave.open(str(FIXTURES / "mix.wav")) as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype="<i2")


def test_process_gives_audio_as_long_as_the_input_and_speech(models):
    pcm = mix()
    r = alkove.process(models, pcm, focus=True, cue=True)
    assert r.audio.dtype == np.float32 and len(r.audio) == len(pcm)
    assert r.speech and all(0 <= s.start < s.end <= len(pcm) / 16000 for s in r.speech)
    r.audio[0] = 1  # writable


def test_int16_is_read_as_wav_samples(models):
    pcm = mix()
    a = alkove.process(models, pcm, focus=True)
    b = alkove.process(models, pcm.astype(np.float64) / 32768, focus=True)
    assert np.array_equal(a.audio, b.audio)


def user_print(models):
    with wave.open(str(FIXTURES / "enroll.wav")) as w:
        return alkove.Timbre(models).embed(np.frombuffer(w.readframes(w.getnframes()), dtype="<i2")[:48000])


def test_blocks_of_any_size_give_process_with_the_same_print(models):
    pcm = mix().astype(np.float32) / 32768
    vp = user_print(models)
    whole = alkove.process(models, pcm, voiceprint=vp, cue=True)
    p = alkove.Processor(models, voiceprint=vp, cue=True)
    parts = [p.push(pcm[i : i + 777]) for i in range(0, len(pcm), 777)] + [p.end()]
    assert np.array_equal(np.concatenate([x.audio for x in parts]), whole.audio)
    assert [s for x in parts for s in x.speech] == whole.speech
    assert parts[1].start == len(parts[0].audio) / 16000


def test_a_stream_at_48_khz_comes_out_at_16_khz_as_long_as_its_input(models):
    pcm = alkove.resample(mix().astype(np.float32) / 32768, 16000, 48000)
    p = alkove.Processor(models, focus=True, rate=48000)
    out = np.concatenate([p.push(pcm[i : i + 480]).audio for i in range(0, len(pcm), 480)] + [p.end().audio])
    assert len(out) == round(len(pcm) / 3)


def test_options_change_something(models):
    pcm = mix()
    plain = alkove.process(models, pcm, focus=True).audio
    assert np.abs(alkove.process(models, pcm, focus=True, strength=0).audio - plain).max() > 0.05
    with wave.open(str(FIXTURES / "enroll.wav")) as w:
        vp = alkove.Timbre(models).embed(np.frombuffer(w.readframes(w.getnframes()), dtype="<i2")[:48000])
    printed = alkove.process(models, pcm, focus=True, voiceprint=vp).audio
    assert np.abs(printed - plain).max() > 0.01
    assert np.array_equal(alkove.process(models, pcm, voiceprint=vp).audio, printed)
    quiet = pcm.astype(np.float32) / 32768 * 0.05
    rms = lambda x: float(np.sqrt(np.mean(x[32000:] ** 2)))
    assert rms(alkove.process(models, quiet, focus=True, normalize=True).audio) > 3 * rms(alkove.process(models, quiet, focus=True).audio)
    base = alkove.process(models, pcm, cue=True).speech
    strict = alkove.process(models, pcm, cue=True, speech=alkove.SpeechParams(confidence=0.99)).speech
    assert sum(s.end - s.start for s in strict) < sum(s.end - s.start for s in base)
    t = alkove.process(models, pcm, focus=True, trace=True).trace
    assert len(t["focus"]) >= len(pcm) // 256 and len(t["cue"]) >= len(pcm) // 480 - 4
    assert alkove.process(models, pcm, focus=True, cue=False).speech == []


def test_a_recording_as_the_voiceprint_is_its_print_and_the_sample(models):
    with wave.open(str(FIXTURES / "enroll.wav")) as w:
        voice = (np.frombuffer(w.readframes(w.getnframes()), dtype="<i2")[:48000] / 32768).astype(np.float32)
    x = mix()
    vp = alkove.Timbre(models).embed(voice)
    given = np.asarray(alkove.process(models, x, focus=True, voiceprint=vp, _sample=voice).audio)
    assert np.array_equal(np.asarray(alkove.process(models, x, voiceprint=voice).audio), given)
    with pytest.raises(TypeError):
        alkove.process(models, x, voiceprint=vp.to_json())
    a, b = alkove.Chain(models, voiceprint=voice), alkove.Chain(models)
    b.set_voiceprint(voice)
    hops = [x[i : i + 256] for i in range(0, len(x) - 255, 256)]
    assert np.array_equal(np.concatenate([a.step(h)[0] for h in hops]), np.concatenate([b.step(h)[0] for h in hops]))


def test_chain_hop_by_hop(models):
    c = alkove.Chain(models, gate=True)
    assert c.delay == 256 + 1600
    pcm = mix().astype(np.float32) / 32768
    events = []
    for i in range(0, len(pcm) - 255, 256):
        out, e = c.step(pcm[i : i + 256])
        assert out.shape == (256,)
        events += e
    assert {e["type"] for e in events} >= {"speechstart", "speechend"}
    with pytest.raises(ValueError):
        c.step(pcm[:100])
    with pytest.raises(ValueError, match="audio.too-short"):
        c.set_voiceprint(np.zeros(192, np.float32))


def test_levels_and_near_give_the_webs_events(models):
    # speech.wav loud twice, 20 dB under, then loud: test/near.test.ts in the web SDK, the same numbers
    with wave.open(str(FIXTURES / "speech.wav")) as w:
        x = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768
    gap = np.zeros(int(1.5 * 16000), np.float32)
    pcm = np.concatenate([np.zeros(16000, np.float32), x, gap, x, gap, x * np.float32(0.1), gap, x, gap])

    def run(**kw):
        c = alkove.Chain(models, **kw)
        events = []
        for i in range(0, len(pcm) - 255, 256):
            events += c.step(pcm[i : i + 256])[1]
        return events

    ends = [e for e in run() if e["type"] == "speechend"]
    assert [e["voiceDb"] for e in ends] == [-18.5, -18.1, -38.9, -18]
    assert [e["refDb"] for e in ends] == [None, None, -18.1, -18.1]
    near = run(near=True)
    far = [e["data"] for e in near if e.get("code") == "speech.far"]
    assert [(f["start"], f["voiceDb"], f["refDb"]) for f in far] == [(16.814, -38.9, -18.1)]
    assert [e["start"] for e in near if e["type"] == "speechstart"] == [2.264, 9.524, 24.074]
    with pytest.raises(TypeError):
        alkove.Chain(models, near=12)


def test_listen_and_hold_make_the_phrases(models):
    # off drops the phrase under way; a hold makes one in a silence, its end once the output holds it
    pcm = mix().astype(np.float32) / 32768
    pcm = np.concatenate([np.zeros(8000, np.float32), pcm, np.zeros(16000, np.float32)])
    c = alkove.Chain(models)
    events = []
    for k, i in enumerate(range(0, len(pcm) - 255, 256)):
        if k == 10:
            c.hold()
        if k == 20:
            c.release()
        if k == 160:
            c.set_listen(False)
        events += [e for e in c.step(pcm[i : i + 256])[1] if e["type"].startswith("speech")]
    assert events[0] == {"type": "speechstart", "start": 10 * 256 / 16000}
    assert events[1] == {"type": "speechend", "start": 10 * 256 / 16000, "end": 20 * 256 / 16000, "voiceDb": None, "noiseDb": -120.0, "refDb": None}
    assert [e["type"] for e in events[2:]] == ["speechstart", "speechcancel"]


def test_speech_over_the_far_end_interrupts_it_or_is_a_backchannel(models):
    # long phrases while the agent speaks cut it; a short one gives its volume back; nothing without interrupt or without the far end
    with wave.open(str(FIXTURES / "speech.wav")) as w:
        x = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768
    gap = np.zeros(int(1.5 * 16000), np.float32)
    pcm = np.concatenate([gap, x, gap, x[int(1.2 * 16000) : int(1.6 * 16000)], gap])

    def run(far, **kw):
        for k in (alkove.Chain(models, **kw), alkove.Live(models, 16000, **kw), alkove.Turns(models, 16000, **kw)):
            k.far_end_active(far)
            events = []
            for i in range(0, len(pcm) - 255, 256):
                if isinstance(k, alkove.Turns):
                    events += k.push(pcm[i : i + 256])
                else:
                    events += (k.step if isinstance(k, alkove.Chain) else k.push)(pcm[i : i + 256])[1]
            yield [e["type"] for e in events if e["type"].startswith("interrupt")]

    for kinds in run(True, interrupt=True):
        assert kinds[:2] == ["interruptstart", "interrupt"] and kinds[2:] == ["interruptstart", "interruptcancel"], kinds
    assert all(k == [] for k in run(False, interrupt=True))
    assert all(k == [] for k in run(True))
    with pytest.raises(ValueError):
        alkove.Chain(models, turn=alkove.TurnParams(min_pause=2.0))


def test_the_far_end_reaches_cues_end_of_turn_head_and_not_its_phrases(models):
    with wave.open(str(FIXTURES / "speech.wav")) as w:
        x = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768
    gap = np.zeros(int(1.5 * 16000), np.float32)
    pcm = np.concatenate([gap, x, gap])

    def run(far):
        for k in (alkove.Chain(models, turn=True), alkove.Live(models, 16000, turn=True), alkove.Turns(models, 16000)):
            k.far_end_active(far)
            events = []
            for i in range(0, len(pcm) - 255, 256):
                if isinstance(k, alkove.Turns):
                    events += k.push(pcm[i : i + 256])
                else:
                    events += (k.step if isinstance(k, alkove.Chain) else k.push)(pcm[i : i + 256])[1]
            yield [e for e in events if e["type"].startswith("speech")], [e["probability"] for e in events if e["type"] == "turn"]

    for (s0, t0), (s1, t1) in zip(run(False), run(True)):
        assert s0 == s1 and len(t0) == len(t1) > 0 and t0 != t1


def test_a_hold_in_a_silence_has_no_voice_level(models):
    c = alkove.Chain(models)
    silence = np.zeros(256, np.float32)
    events = []
    for k in range(60):
        if k == 5:
            c.hold()
        if k == 20:
            c.release()
        events += [e for e in c.step(silence)[1] if e["type"] == "speechend"]
    assert len(events) == 1 and events[0]["voiceDb"] is None and events[0]["refDb"] is None


def test_a_quiet_mic_gets_an_input_gain_and_a_normal_one_none(models):
    pcm = mix().astype(np.float32) / 32768
    pcm = np.concatenate([pcm] * 4)
    for gain, expect in ((1.0, False), (10 ** (-40 / 20), True)):
        live = alkove.Live(models, 16000)
        live.push((pcm * gain).astype(np.float32))
        assert (live.input_gain_db > 0) == expect
        assert 0 <= live.input_gain_db <= 24


def test_a_whisper_passes_and_is_told(models):
    with wave.open(str(FIXTURES / "whisper.wav")) as w:
        x = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768
    x = np.concatenate([x, np.zeros(32000, np.float32)])
    assert not [e for e in alkove.Live(models, 16000).push(x)[1] if e.get("code") == "speech.whisper"]
    events = alkove.Live(models, 16000, whispers=True).push(x)[1]
    assert [e["data"] for e in events if e.get("code") == "speech.whisper"] == [{"on": True, "start": 0.134, "at": 0.644}]
    assert [e["start"] for e in events if e["type"] == "speechstart"] == [0.134]


def test_streams_in_threads_give_what_they_give_alone(models):
    pcm = [stream(s, 8) for s in (21, 22, 23, 24)]
    alone = [alkove.process(models, x, focus=True, cue=True).audio for x in pcm]
    got = [None] * 4

    def run(k):
        got[k] = alkove.process(models, pcm[k], focus=True, cue=True).audio

    threads = [threading.Thread(target=run, args=(k,)) for k in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert all(np.array_equal(a, b) for a, b in zip(alone, got))


def test_without_models(tmp_path):
    langs = ("fr", "en", "es", "pt", "it", "ca", "ro", "de", "nl", "pl", "sv")
    assert set(alkove.MANIFEST["models"]) == {"focus", "cue", "spot", "spot-lang", "timbre", *(f"spot-{l}" for l in langs), *(f"lex-{l}" for l in langs)}
    assert alkove.models.expand(["spot", "lex", "cue"], ["fr", "de"]) == ["cue", "spot", "spot-fr", "spot-de", "spot-lang", "lex-fr", "lex-de"]
    assert alkove.models.expand(["spot"], ["fr"]) == ["cue", "spot", "spot-fr"]
    assert alkove.models.expand(["spot"]) == ["cue", "spot"]
    with pytest.raises(ValueError):
        alkove.Models.load(["lex"], dir=tmp_path)
    with pytest.raises(alkove.AlkoveError):
        alkove.Models.load(["lex"], langs=["ja"], dir=tmp_path)
    with pytest.raises(alkove.AlkoveError) as e:
        alkove.Models.load(["cue"], files={"cue": b"not a model"})
    assert e.value.code == "models.hash"
    with pytest.raises(ValueError):
        alkove.Models.load(["nope"], dir=tmp_path)
    if not alkove.MANIFEST["models"]["cue"].get("revision"):
        with pytest.raises(alkove.AlkoveError) as e:
            alkove.fetch(["cue"], cache=tmp_path)
        assert e.value.code == "models.fetch"
    with pytest.raises(ValueError, match="not loaded"):
        alkove.Processor(alkove.Models({}), focus=True)
    x = np.sin(np.arange(4800) / 7).astype(np.float32)
    assert np.array_equal(alkove.resample(x, 16000, 16000), x)
    assert len(alkove.resample(x, 48000, 16000)) == 1600


def test_end_is_the_end(models):
    p = alkove.Processor(models, cue=True)
    p.end()
    with pytest.raises(RuntimeError, match="after end"):
        p.push(np.zeros(10, np.float32))


def test_live_at_16_khz_is_the_chain_hop_by_hop(models):
    pcm = stream(31, 6)
    vp = user_print(models)
    live = alkove.Live(models, 16000, normalize=True, voiceprint=vp, low_power=False)
    chain = alkove.Chain(models, normalize=True, voiceprint=vp)
    a = np.concatenate([live.push(pcm[i : i + 333])[0] for i in range(0, len(pcm), 333)])
    b = np.concatenate([chain.step(pcm[i : i + 256])[0] for i in range(0, len(pcm) - 255, 256)])
    assert np.array_equal(a, b[: len(a)]) and len(b) - len(a) < 256


def test_live_at_48_khz_gives_out_what_comes_in(models):
    pcm = alkove.resample(stream(32, 4), 16000, 48000)
    live = alkove.Live(models, 48000)
    out = [live.push(pcm[i : i + 1440])[0] for i in range(0, len(pcm), 1440)]
    assert len(pcm) - 1600 < sum(map(len, out)) <= len(pcm)


def test_cue_false_runs_focus_alone(models):
    # a print given: none is learned without Cue; never cut, or a slow machine drops the separator in one of the two
    pcm = mix().astype(np.float32) / 32768
    alone, vp = load(["focus"]), user_print(models)
    a, b = alkove.Live(models, 16000, voiceprint=vp, low_power=False), alkove.Live(alone, 16000, cue=False, voiceprint=vp, low_power=False)
    pushed = [(a.push(pcm[i : i + 1600]), b.push(pcm[i : i + 1600])) for i in range(0, len(pcm), 1600)]
    assert np.array_equal(np.concatenate([x[0] for x, _ in pushed]), np.concatenate([y[0] for _, y in pushed]))
    assert any(e["type"] == "speechstart" for x, _ in pushed for e in x[1])
    assert not any(e["type"].startswith("speech") for _, y in pushed for e in y[1])
    r = alkove.process(alone, pcm, voiceprint=vp, cue=False)
    assert r.speech == [] and np.array_equal(r.audio, alkove.process(models, pcm, voiceprint=vp).audio)
    for kw in ({"gate": True}, {"near": True}, {"turn": True}):
        with pytest.raises(Exception, match="cue"):
            alkove.Chain(alone, cue=False, **kw)
    with pytest.raises(Exception, match="cue"):
        alkove.Live(alone, 16000)


def test_live_learns_the_users_print_from_the_stream(models):
    with wave.open(str(FIXTURES / "enroll.wav")) as w:
        voice = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768
    pcm = np.tile(voice, 20 * 16000 // len(voice) + 1)[: 20 * 16000]
    live = alkove.Live(models, 16000)
    events = [e for i in range(0, len(pcm), 1600) for e in live.push(pcm[i : i + 1600])[1]]
    prints = [e["voiceprint"] for e in events if e["type"] == "voiceprint"]
    assert prints and isinstance(prints[-1], alkove.Voiceprint)
    assert alkove.Timbre.verify(alkove.Timbre(models).embed(voice), prints[-1])[0]


def test_speech_tracker_decides_as_the_processor(models):
    pcm = stream(33, 20)
    p = alkove.Processor(models, cue=True, trace=True)
    t = alkove.SpeechTracker()
    parts = [p.push(pcm[i : i + 4000]) for i in range(0, len(pcm), 4000)]
    ends = [e for x in parts for r in x.trace["cue"] if (e := t.push(r["speech"], round(r["t"] / 0.03))) and e["type"] == "speechend"]
    assert [(e["start"], e["end"]) for e in ends] == [(s.start, s.end) for x in parts for s in x.speech]


def test_to_int16_as_the_web_writes_wav():
    x = np.array([-1.5, -1, -0.5, -1e-9, 0, 1e-9, 0.5, 1, 1.5])
    assert alkove.to_int16(x).tolist() == [-32768, -32768, -16384, 0, 0, 0, 16383, 32767, 32767]


def test_rates_the_resampler_cannot_follow_raise(models):
    # 0, a negative rate or NaN once looped forever or aborted the interpreter
    for bad in (0, -16000, float("nan"), float("inf")):
        with pytest.raises(ValueError, match="audio.rate"):
            alkove.Resampler(bad, 16000)
        with pytest.raises(ValueError, match="audio.rate"):
            alkove.resample(np.zeros(10, np.float32), 16000, bad)
        with pytest.raises(ValueError, match="audio.rate"):
            alkove.Live(models, bad)
        with pytest.raises(ValueError, match="audio.rate"):
            alkove.Processor(models, focus=True, rate=bad)


def test_focus_mode_says_what_was_cut():
    full, light, raw = (e["data"] for e in alkove._events([(10, 1, 1, 2), (10, 1, 0, 2), (10, 0, 0, 2)]))
    assert "message" not in full
    assert "without its separator" in light["message"]
    assert "raw microphone" in raw["message"]
