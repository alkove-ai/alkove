"""The plugin against the LiveKit classes it plugs into, on the SDK's test files."""

import asyncio
import os
import time
import wave
from pathlib import Path

import numpy as np
import pytest
from livekit import rtc
from livekit.agents import vad as agents_vad
from livekit.agents.voice import room_io

import alkove
from livekit.plugins import alkove as plugin

ROOT = Path(__file__).resolve().parents[3]
FIXTURES = ROOT / "packages/alkove/test/fixtures"
MODELS = ROOT / "packages/alkove/.cache/models"

# CI sets ALKOVE_MODELS_REQUIRED: a missing model there fails the tests instead of skipping them
pytestmark = pytest.mark.skipif(not (MODELS / "alkove-focus-1.alk").exists() and not os.environ.get("ALKOVE_MODELS_REQUIRED"), reason="the models are not in packages/alkove/.cache/models")


@pytest.fixture(scope="module")
def models():
    return alkove.Models.load(["focus", "cue"], dir=MODELS)


def wav(name, rate):
    with wave.open(str(FIXTURES / name)) as w:
        pcm = np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768
    return alkove.to_int16(alkove.resample(pcm, 16000, rate))


def frames(pcm, rate, ms=50):
    n = rate * ms // 1000
    return [rtc.AudioFrame(data=pcm[i : i + n].tobytes(), sample_rate=rate, num_channels=1, samples_per_channel=len(pcm[i : i + n])) for i in range(0, len(pcm), n)]


def test_focus_gives_each_frame_back_at_its_size_20_ms_behind_live(models):
    pcm = wav("mix.wav", 24000)
    focus = plugin.Focus(models=models)
    room_io.AudioInputOptions(noise_cancellation=focus)
    ins = frames(pcm, 24000)
    out = [focus._process(f) for f in ins]
    assert [f.samples_per_channel for f in out] == [f.samples_per_channel for f in ins]
    assert all(f.sample_rate == 24000 and f.num_channels == 1 for f in out)
    # the gain control a session runs behind a selector takes them: whole 10 ms
    apm = rtc.AudioProcessingModule(auto_gain_control=True)
    for f in out[:-1]:
        apm.process_stream(rtc.AudioFrame(data=bytearray(f.data), sample_rate=f.sample_rate, num_channels=1, samples_per_channel=f.samples_per_channel))
    got = np.concatenate([np.frombuffer(f.data, dtype=np.int16) for f in out])
    live = alkove.Live(models, 24000)
    want = np.concatenate([np.zeros(480, np.int16)] + [alkove.to_int16(live.push(pcm[i : i + 1200])[0]) for i in range(0, len(pcm), 1200)])
    assert np.array_equal(got, want[: len(got)])
    assert np.abs(got[480:].astype(np.int32) - pcm[: len(got) - 480]).max() > 1000


def test_focus_starts_over_on_a_new_rate_track_or_after_a_pause(models):
    focus = plugin.Focus(models=models)
    f48 = frames(wav("mix.wav", 48000), 48000)
    first = [focus._process(f).data.tobytes() for f in f48[:3]]
    assert focus._process(f48[0]).sample_rate == 48000
    focus._close()
    assert [focus._process(f).data.tobytes() for f in f48[:3]] == first
    focus._on_stream_info_updated(room_name="r", participant_identity="p", publication_sid="TR_2")
    assert [focus._process(f).data.tobytes() for f in f48[:3]] == first
    focus.enabled = False
    focus.enabled = True
    assert [focus._process(f).data.tobytes() for f in f48[:3]] == first
    assert focus._process(frames(wav("mix.wav", 16000), 16000)[0]).sample_rate == 16000


def run_vad(vad, fs, flush_after=None):
    async def go():
        stream = vad.stream()
        for i, f in enumerate(fs):
            stream.push_frame(f)
            if flush_after is not None and i == flush_after:
                stream.flush()
        stream.end_input()
        return [e async for e in stream]

    return asyncio.run(go())


def test_vad_says_what_the_processor_says(models):
    pcm = np.concatenate([wav("speech.wav", 24000), np.zeros(24000, np.int16), wav("mix.wav", 24000), np.zeros(24000, np.int16)])
    events = run_vad(plugin.VAD.load(models=models), frames(pcm, 24000))
    starts = [e for e in events if e.type == agents_vad.VADEventType.START_OF_SPEECH]
    ends = [e for e in events if e.type == agents_vad.VADEventType.END_OF_SPEECH]
    p = alkove.Processor(models, cue=True, rate=24000)
    want = [s for i in range(0, len(pcm), 1200) for s in p.push(pcm[i : i + 1200]).speech]
    assert [(round(e.timestamp - e.silence_duration - e.speech_duration, 9)) for e in ends] == [round(s.start, 9) for s in want]
    assert len(starts) == len(ends) == len(want) >= 2
    inference = [e for e in events if e.type == agents_vad.VADEventType.INFERENCE_DONE]
    assert abs(len(inference) * 0.03 - len(pcm) / 24000) < 0.1
    assert all(0 <= e.probability <= 1 and e.frames[0].sample_rate == 24000 for e in inference)
    assert sum(e.frames[0].samples_per_channel for e in inference) == round(len(inference) * 0.03 * 24000)
    assert all(e.frames[0].samples_per_channel >= 0.5 * 24000 for e in starts)
    assert max(e.raw_accumulated_silence for e in inference) >= 0.9
    assert plugin.VAD.load(models=models).min_silence_duration == 0.6


def test_vad_flush_starts_a_fresh_segment(models):
    fs = frames(wav("speech.wav", 16000), 16000)
    events = run_vad(plugin.VAD.load(models=models), fs, flush_after=len(fs) // 2)
    stamps = [e.timestamp for e in events if e.type == agents_vad.VADEventType.INFERENCE_DONE]
    assert any(b < a for a, b in zip(stamps, stamps[1:]))


def test_focus_keeps_the_live_track_whole_when_pre_connect_audio_comes_at_another_rate(models):
    live24, pre48 = frames(wav("mix.wav", 24000), 24000), frames(wav("mix.wav", 48000), 48000)
    alone = plugin.Focus(models=models)
    want = [alone._process(f).data.tobytes() for f in live24]
    focus = plugin.Focus(models=models)
    got = []
    for a, b in zip(live24, pre48, strict=True):
        got.append(focus._process(a).data.tobytes())
        assert focus._process(b).sample_rate == 48000
    assert got == want


def test_focus_leaves_cue_out_when_the_print_is_given(models):
    pcm, user = wav("mix.wav", 16000), wav("enroll.wav", 16000).astype(np.float32) / 32768
    focus = plugin.Focus(models=models, voiceprint=user)
    out = [np.frombuffer(focus._process(f).data, np.int16) for f in frames(pcm, 16000, 20)]
    events = [e for c in np.split(pcm[: len(pcm) // 320 * 320], len(pcm) // 320) for e in focus._streams[16000][0].push(c)[1]]
    assert not any(e["type"] == "speechstart" for e in events)
    live = alkove.Live(models, 16000, voiceprint=user)
    want = np.concatenate([np.zeros(320, np.int16)] + [alkove.to_int16(live.push(pcm[i : i + 320])[0]) for i in range(0, len(pcm), 320)])
    got = np.concatenate(out)
    assert np.array_equal(got, want[: len(got)])
    # the level follows Cue's speech, and so does a print to learn
    assert plugin.Focus(models=models, voiceprint=user, normalize=True)._cue
    without = focus._streams[16000][0]
    focus.set_voiceprint(user[:32000])
    assert focus._streams[16000][0] is without
    focus.set_voiceprint(None)
    focus._process(frames(pcm, 16000, 20)[0])
    assert focus._cue and focus._streams[16000][0] is not without


def test_focus_follows_the_jobs_agent(models, monkeypatch):
    from types import SimpleNamespace

    from livekit.agents import AgentSession
    from livekit.agents.job import _JobContextVar

    told = []

    class Live(alkove.Live):
        def far_end_active(self, on):
            told.append(on)
            super().far_end_active(on)

    monkeypatch.setattr(alkove, "Live", Live)
    fs = frames(wav("speech.wav", 16000), 16000)[:4] + frames(wav("speech.wav", 48000), 48000)[:1]

    async def go():
        focus = plugin.Focus(models=models)
        # before the session starts, and outside a job, nothing tells it
        focus._process(fs[0])
        assert told == [False]
        session = AgentSession()
        token = _JobContextVar.set(SimpleNamespace(primary_session=session, job=SimpleNamespace(id="", room=SimpleNamespace(sid="", name=""))))
        try:
            session._update_agent_state("speaking")
            focus._process(fs[1])
            assert told == [False, True]
            # another rate opens a stream while the agent speaks
            focus._process(fs[4])
            assert told == [False, True, True]
            session._update_agent_state("listening")
            assert told[3:] == [False, False]
            focus._close()
            session._update_agent_state("speaking")
            assert len(told) == 5
            focus._process(fs[2])
            assert told[5:] == [True]
            # told by hand, for another session: the job's no longer counts
            focus.far_end_active(False)
            session._update_agent_state("listening")
            session._update_agent_state("speaking")
            focus._process(fs[3])
            assert told[6:] == [False]
        finally:
            _JobContextVar.reset(token)

    asyncio.run(go())


def test_focus_wants_focus_and_cue():
    with pytest.raises(ValueError, match="focus"):
        plugin.Focus(models=alkove.Models.load(["cue"], dir=MODELS))


def test_vad_start_of_speech_keeps_its_prefix_whatever_start_secs(models):
    pcm = np.concatenate([np.zeros(48000, np.int16), wav("speech.wav", 24000)])
    vad = plugin.VAD.load(models=models, speech=alkove.SpeechParams(start_secs=1.2))
    starts = [e for e in run_vad(vad, frames(pcm, 24000)) if e.type == agents_vad.VADEventType.START_OF_SPEECH]
    assert starts
    for e in starts:
        assert abs(e.frames[0].samples_per_channel - round((e.speech_duration + vad.prefix_padding_duration) * 24000)) <= 1


def test_vad_long_speech_keeps_its_start_up_to_max_buffered_speech(models, caplog):
    pcm = np.concatenate([np.zeros(24000, np.int16), wav("speech.wav", 24000), np.zeros(24000, np.int16)])
    vad = plugin.VAD.load(models=models, max_buffered_speech=1.0)
    long = [e for e in run_vad(vad, frames(pcm, 24000)) if e.type == agents_vad.VADEventType.END_OF_SPEECH and e.speech_duration > 1.5]
    assert long
    for e in long:
        first = round((e.timestamp - e.silence_duration - e.speech_duration - vad.prefix_padding_duration) * 24000)
        got = np.frombuffer(e.frames[0].data, dtype=np.int16)
        assert len(got) == round(1.5 * 24000)
        assert np.array_equal(got, pcm[first : first + len(got)])
    assert "max_buffered_speech reached" in caplog.text


def test_vad_short_acknowledgement_stays_under_the_interruption_minimum(models):
    pcm = wav("speech.wav", 16000)
    # the loudest half second of the file: an acknowledgement Cue confirms as speech
    on = int(np.argmax(np.convolve(pcm.astype(np.float64) ** 2, np.ones(8000), "valid")))
    for burst in (0.35, 0.5):
        clip = np.concatenate([np.zeros(16000, np.int16), pcm[on : on + int(burst * 16000)], np.zeros(32000, np.int16)])
        events = run_vad(plugin.VAD.load(models=models), frames(clip, 16000))
        inference = [e for e in events if e.type == agents_vad.VADEventType.INFERENCE_DONE]
        assert any(e.speaking for e in inference)
        # the session's interruption minimum (0.7 s): the pause before the end of speech does not count
        assert max(e.speech_duration for e in inference) < 0.7
    long = run_vad(plugin.VAD.load(models=models), frames(np.concatenate([pcm, np.zeros(32000, np.int16)]), 16000))
    assert max(e.speech_duration for e in long if e.type == agents_vad.VADEventType.INFERENCE_DONE) > 2


def test_vad_min_silence_duration_follows_its_speech_params(models):
    vad = plugin.VAD.load(models=models)
    assert vad.min_silence_duration == 0.6
    vad.speech = alkove.SpeechParams(stop_secs=0.3)
    assert vad.min_silence_duration == 0.3


def test_vad_refuses_a_frame_at_another_rate(models, caplog):
    fs, other = frames(wav("speech.wav", 16000), 16000), frames(wav("speech.wav", 24000)[:12000], 24000)
    events = run_vad(plugin.VAD.load(models=models), fs[:20] + other + fs[20:])
    inference = [e for e in events if e.type == agents_vad.VADEventType.INFERENCE_DONE]
    assert all(e.frames[0].sample_rate == 16000 for e in inference)
    assert abs(len(inference) * 0.03 - len(wav("speech.wav", 16000)) / 16000) < 0.1
    assert "another sample rate" in caplog.text


def test_turn_detector_is_a_streaming_one_and_answers_at_the_end(models):
    from livekit.agents.voice.turn import _StreamingTurnDetector, _StreamingTurnDetectorStream

    async def go():
        det = plugin.TurnDetector(models=models)
        assert isinstance(det, _StreamingTurnDetector)
        s = det.stream()
        assert isinstance(s, _StreamingTurnDetectorStream)
        assert await s.unlikely_threshold(None) == 0.6 and s.prediction_timeout == 2.0
        pcm = np.concatenate([wav("speech.wav", 24000), np.zeros(3 * 24000, np.int16)])
        fs = frames(pcm, 24000, 20)
        # the session asks once the user has been quiet 0.2 s: Cue hears the sentence end at 3.94 s
        ask = int(4.15 / 0.02)
        for f in fs[:ask]:
            s.push_audio(f)
        fut = s.predict()
        assert not fut.done()
        for f in fs[ask:]:
            s.push_audio(f)
        ev = fut.result()
        # the speech ended 0.3 s before the head decided, the rest of the file pushed since
        assert ev.end_of_turn_probability >= 0.6 and 0.29 < time.time() - ev.last_speaking_time < 2
        # the same pause asked again: the answer is already there; once the session cancels (new speech), no more
        assert s.predict().result() is ev
        s.cancel_inference()
        assert not s.predict().done()
        s.cancel_inference()
        s.push_audio(fs[0])
        await s.aclose()

    asyncio.run(go())


def test_turn_detector_hears_that_the_agent_speaks(models, monkeypatch):
    told = []

    class Live(alkove.Live):
        def far_end_active(self, on):
            told.append(on)
            super().far_end_active(on)

    monkeypatch.setattr(alkove, "Live", Live)

    async def go():
        s = plugin.TurnDetector(models=models).stream()
        # before the first frame, then while the audio comes
        s.on_start_of_agent_speech(0.0)
        s.push_audio(frames(wav("speech.wav", 16000), 16000)[0])
        s.on_end_of_agent_speech(1.0)
        s.on_start_of_user_speech(1.0, new_turn=True)
        s.on_end_of_user_speech(2.0)
        await s.aclose()

    asyncio.run(go())
    assert told == [True, False]


def test_turn_detector_cancel_gives_zero(models):
    async def go():
        s = plugin.TurnDetector(models=models).stream()
        fut = s.predict()
        s.cancel_inference()
        assert fut.result().end_of_turn_probability == 0.0

    asyncio.run(go())
