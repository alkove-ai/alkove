"""A given text aligned on the voice that says it, on speech.wav (Common Voice, CC0)."""

import numpy as np
import pytest

import alkove
from test_digests import load, wav

TEXT = "Cet amendement porte sur la composition du Haut conseil."


@pytest.fixture(scope="module")
def models():
    return load(["spot", "lex"], ["fr"])


def test_a_recording_gives_every_word_with_its_times(models):
    pcm = wav("speech.wav")
    words = alkove.align(models, pcm, TEXT, "fr")
    assert [w.text for w in words] == TEXT.split() and [w.index for w in words] == list(range(9))
    assert all(w.start < w.end <= len(pcm) / 16000 for w in words)
    assert all(a.start <= b.start for a, b in zip(words, words[1:]))
    # int16 and another rate: the same words within a few frames
    again = alkove.align(models, alkove.to_int16(alkove.resample(pcm, 16000, 48000)), TEXT, "fr", rate=48000)
    assert all(abs(a.start - b.start) < 0.1 for a, b in zip(words, again)) and len(again) == 9


def test_the_voice_aligned_live_then_another_text(models):
    aligner = alkove.Aligner(models, TEXT, "fr")
    audio = np.concatenate([np.zeros(16000, np.float32), wav("speech.wav"), np.zeros(32000, np.float32)])
    hear = lambda: [w for i in range(0, len(audio), 320) for w in aligner.push(audio[i : i + 320])]
    assert [w.text for w in hear()] == TEXT.split()
    aligner.set_text("Les enfants jouent dans le jardin avec un ballon rouge et bleu.")
    assert len(hear()) < 3
    aligner.set_text(TEXT)
    again = hear()
    assert [w.text for w in again] == TEXT.split() and again[0].start > 2 * len(audio) / 16000


def test_the_word_being_said_before_it_is_told(models):
    aligner = alkove.Aligner(models, TEXT, "fr")
    audio = np.concatenate([np.zeros(16000, np.float32), wav("speech.wav"), np.zeros(32000, np.float32)])
    assert aligner.reading is None
    seen = []
    for i in range(0, len(audio), 320):
        told = aligner.push(audio[i : i + 320])
        if aligner.reading and (not seen or aligner.reading != seen[-1]):
            seen.append(aligner.reading)
        assert all(w.index <= seen[-1].index for w in told)
    assert [r.index for r in seen] == sorted({r.index for r in seen})
    assert seen[-1] == alkove.Reading(8, "conseil.")


def test_what_an_alignment_refuses(models):
    with pytest.raises(alkove.AlkoveError, match="xx"):
        alkove.align(models, np.zeros(16000, np.float32), TEXT, "xx")
    with pytest.raises(ValueError, match="en not loaded"):
        alkove.Aligner(models, TEXT, "en")
    with pytest.raises(ValueError, match="align.text"):
        alkove.Aligner(models, " … ", "fr")
