"""Closed-list commands and the language of each utterance, on speech.wav (Common Voice, CC0: « Cet amendement porte sur la composition du Haut conseil. »)."""

import numpy as np
import pytest

import alkove
from test_digests import load, wav

SPEC = {
    "commands": [
        {"id": "amend", "phrases": {"fr": ["cet amendement porte sur la composition du haut conseil"], "en": ["this amendment is about the high council"]}},
        {"id": "timer", "phrases": {"fr": ["mets un minuteur de {number} minutes"], "en": ["set a timer for {number} minutes"]}},
        {"id": "light", "phrases": {"fr": ["allume la lumière du {room}"]}},
    ],
    "lists": {"room": {"fr": ["salon", "bureau"]}},
}


@pytest.fixture(scope="module")
def models():
    return load(["spot", "lex"], ["fr", "en"])


@pytest.fixture(scope="module")
def lex(models):
    return alkove.Lex(models)


def test_commands_compile_per_language_with_their_slots(lex):
    fr, en = alkove.commands(SPEC, ["fr", "en"], lex=lex)
    assert (fr["lang"], en["lang"]) == ("fr", "en")
    assert [c["id"] for c in fr["commands"]] == ["amend", "timer", "light"]
    assert [c["id"] for c in en["commands"]] == ["amend", "timer"]
    timer = fr["commands"][1]["phrases"]
    assert len(timer) == 99 and timer[5]["slots"] == [{"name": "number", "value": "6", "number": 6}]
    assert all(p["readings"] for c in fr["commands"] for p in c["phrases"])
    with pytest.raises(Exception):
        alkove.commands({"commands": [{"id": "x", "phrases": ["a"]}]}, ["fr", "en"], lex=lex)


def test_an_utterance_gives_its_language_and_its_command(models, lex):
    listener = alkove.Listener(models, commands=alkove.commands(SPEC, ["fr"], lex=lex))
    listener.push(np.concatenate([wav("speech.wav"), np.zeros(32000, np.float32)]))
    events = listener.events()
    assert [e["type"] for e in events] == ["language", "command"]
    assert events[0]["lang"] == "fr" and events[0]["p"] > 0.5
    assert events[1]["id"] == "amend" and events[1]["lang"] == "fr" and events[1]["slots"] == {}
    assert 0 <= events[1]["start"] < events[1]["end"] <= len(wav("speech.wav")) / 16000 + 2
    assert listener.events() == []


def test_the_language_head_alone_gives_each_utterances_language():
    assert alkove.models.expand(["focus", "spot-lang"], ["fr", "en"]) == ["focus", "cue", "spot", "spot-lang"]
    models = load(["focus", "spot-lang"], ["fr", "en"])
    audio = np.concatenate([wav("speech.wav"), np.zeros(32000, np.float32)])
    listener = alkove.Listener(models)
    listener.push(audio)
    live = alkove.Live(models, 16000)
    _, events = live.push(audio)
    for got in (listener.events(), [e for e in events if e.get("type") == "language"]):
        assert [(e["type"], e["lang"]) for e in got] == [("language", "fr")]
    one = load(["focus", "spot-lang"], ["fr"])
    assert [e for e in alkove.Live(one, 16000).push(audio)[1] if e.get("type") == "language"] == []
