"""Alkove on device: keep the user's voice (Focus), find speech (Cue), hear words (Spot, Lex), know a voice (Timbre), the same to the bit as the web SDK."""

from __future__ import annotations

from dataclasses import dataclass, field
import json
import math
from typing import Any, Iterable, List, Mapping, Optional, Sequence, Tuple, Union

import numpy as np

from . import _alkove
from .errors import AlkoveError
from . import models
from .models import MANIFEST, Models, cache_dir, fetch

__version__ = _alkove.VERSION
__all__ = ["AlignedWord", "Aligner", "AlkoveError", "Chain", "Enroller", "Heard", "InterruptParams", "Lex", "Listener", "Live", "MANIFEST", "Models", "Part", "Processor", "RATE", "Reading", "Resampler", "Speech", "SpeechParams", "SpeechTracker", "Timbre", "TurnParams", "Turns", "Voiceprint", "VoiceprintLearner", "Word", "align", "cache_dir", "commands", "compile", "fetch", "process", "resample", "to_int16"]

RATE = 16000
"""The models' rate, and the rate of every output, in Hz."""
WHY = ("silence", "forced", "wake")


@dataclass(frozen=True)
class SpeechParams:
    """Cue's state machine: speech opens on one frame over `confidence`, counts after `start_secs`, closes after `stop_secs` under `exit_confidence`."""

    confidence: float = 0.7
    exit_confidence: float = 0.4
    start_secs: float = 0.2
    stop_secs: float = 0.6

    def _tuple(self) -> Tuple[float, float, float, float]:
        return (self.confidence, self.exit_confidence, self.start_secs, self.stop_secs)

    def _dict(self) -> dict:
        return {"confidence": self.confidence, "exitConfidence": self.exit_confidence, "startSecs": self.start_secs, "stopSecs": self.stop_secs}


@dataclass(frozen=True)
class TurnParams:
    """The end of the user's turn: Cue's head read every 0.1 s of each pause, `turnend` on the first read over `threshold` past `min_pause` seconds, or at `max_pause`."""

    threshold: float = 0.6
    min_pause: float = 0.3
    max_pause: float = 1.5

    def _dict(self) -> dict:
        return {"threshold": self.threshold, "minPause": self.min_pause, "maxPause": self.max_pause}


@dataclass(frozen=True)
class InterruptParams:
    """Speech that starts while the far end speaks (`far_end_active`): `interruptstart`, then `interrupt` once it spans `min_duration` seconds, short gaps included, or `interruptcancel` if it stops before."""

    min_duration: float = 0.7

    def _dict(self) -> dict:
        return {"minDuration": self.min_duration}


def _opt(v: Union[bool, TurnParams, InterruptParams, None]) -> Any:
    return v._dict() if isinstance(v, (TurnParams, InterruptParams)) else bool(v)


@dataclass(frozen=True)
class Speech:
    """A stretch of speech, in seconds from the stream's start."""

    start: float
    end: float


@dataclass
class Part:
    """One block of a stream: its audio at 16 kHz, and what was found while it went through, in seconds from the stream's start."""

    start: float
    audio: np.ndarray
    speech: List[Speech]
    diag: List[dict]
    trace: Optional[dict] = None
    wakes: List[dict] = field(default_factory=list)


class Word:
    """A word Spot listens for: its text, pronunciations and thresholds, bound to this version's Spot. Store `to_json()`, read it back with `Word.from_json`."""

    def __init__(self, data: dict, warnings: Sequence[dict] = ()):
        self._data = data
        self.warnings = list(warnings)
        """What to fix in the text or the takes, [{code, message, …}] (`word.too-short`…); empty for a word read from JSON."""

    @staticmethod
    def from_json(j: Union[dict, str]) -> Optional["Word"]:
        """None for a word compiled for another Spot: its thresholds no longer hold, compile its text again."""
        w = _alkove.word(json.loads(j) if isinstance(j, str) else j)
        return None if w is None else Word(w)

    @staticmethod
    def of(w: Union["Word", dict, str]) -> "Word":
        """A word, its JSON or the JSON string, as a `Word`; AlkoveError (`word.outdated`) for one compiled for another Spot."""
        if isinstance(w, Word):
            return w
        word = Word.from_json(w)
        if word is None:
            text = (json.loads(w) if isinstance(w, str) else w).get("text", "")
            raise AlkoveError("word.outdated", f'Compiled for another Spot: compile "{text}" again.')
        return word

    def to_json(self) -> dict:
        """The word as plain JSON, to store and read back with `Word.from_json`."""
        return json.loads(json.dumps(self._data))

    @property
    def text(self) -> str:
        """The word as it was typed."""
        return self._data["text"]

    @property
    def lang(self) -> List[str]:
        """The languages it was compiled in; empty for phonemes written between slashes."""
        return list(self._data["lang"])

    @property
    def phonemes(self) -> List[dict]:
        """Its pronunciations, [{ipa, lang, p}], each with its probability."""
        return [dict(p) for p in self._data["phonemes"]]

    @property
    def thresholds(self) -> dict:
        """The score that wakes in each context, {anywhere, pause}: log-probabilities, a word said clearly scores near 0."""
        return dict(self._data["thresholds"])

    @property
    def calibrated(self) -> bool:
        """True once enrolled on the user's voice, False for a typed word (its language's default thresholds)."""
        return self._data["calibrated"]

    @property
    def chain(self) -> str:
        """The audio its thresholds suit: "raw" (the microphone) or "focus" (Focus's output)."""
        return self._data["chain"]

    def __repr__(self) -> str:
        return f"Word({self.text!r}, {[p['ipa'] for p in self._data['phonemes']]})"


class Voiceprint:
    """A voice, bound to this version's Timbre: give it to Focus (`voiceprint=`), compare it (`Timbre.verify`), store `to_json()`."""

    def __init__(self, data: dict):
        self._data = data

    @staticmethod
    def from_json(j: Union[dict, str]) -> Optional["Voiceprint"]:
        """None for a print of another Timbre: it no longer means anything, learn it again."""
        p = _alkove.voiceprint({"op": "read", "print": json.loads(j) if isinstance(j, str) else j})
        return None if p is None else Voiceprint(p)

    @staticmethod
    def merge(prints: Sequence["Voiceprint"]) -> "Voiceprint":
        """One print with the centers of several (near and far, phone and headset): a voice is as close as its closest center."""
        return Voiceprint(_alkove.voiceprint({"op": "merge", "prints": [p._data for p in prints]}))

    def to_json(self) -> dict:
        """The print as plain JSON, to store and read back with `Voiceprint.from_json`."""
        return json.loads(json.dumps(self._data))

    @property
    def embedding(self) -> np.ndarray:
        """What Focus takes: 192 numbers."""
        return np.asarray(self._data["centers"][0]["embedding"], dtype=np.float32)

    def similarity(self, other: "Voiceprint") -> float:
        """The cosine of the closest pair of centers."""
        return _alkove.voiceprint({"op": "verify", "a": self._data, "b": other._data})["score"]

    def __repr__(self) -> str:
        return f"Voiceprint({self._data['source']}, {[c['seconds'] for c in self._data['centers']]} s)"


def _samples(pcm: Any) -> bytes:
    a = np.asarray(pcm)
    if a.dtype == np.int16:
        a = a.astype(np.float64) / 32768
    return np.ascontiguousarray(a, dtype="<f4").tobytes()


def _audio(b: bytearray) -> np.ndarray:
    return np.frombuffer(b, dtype="<f4")


def _event(kind: int, a: float, b: float, c: float) -> dict:
    if kind == 0:
        return {"type": "speechstart", "start": a}
    if kind == 1:
        return {"type": "speechend", "start": a, "end": b}
    if kind == 2:
        return {"type": "idle", "asleep": a == 1, "at": b}
    return {"type": "diag", "code": "focus.print", "level": "info", "data": {"print": a == 1, "after": b, "why": WHY[int(c)]}}


def _events(records: Iterable[tuple]) -> List[dict]:
    # a level goes with the speechend or the far voice that follows it, as on the web
    out: List[dict] = []
    level: Optional[dict] = None
    for kind, a, b, c in records:
        if kind == 7:
            level = {"voiceDb": None if math.isnan(a) else a, "noiseDb": b, "refDb": None if math.isnan(c) else c}
        elif kind == 8:
            out.append({"type": "diag", "code": "speech.far", "level": "info", "data": {"start": a, "end": b, **(level or {})}})
            level = None
        elif kind == 9:
            out.append({"type": "speechcancel", "start": a})
        elif kind == 10:
            whole = a == 1 and b == 1
            data = {"focus": a == 1, "separator": b == 1, "threads": int(c)}
            if not whole:
                data["message"] = "Focus runs without its separator: the device is too slow for it, or low_power is on." if a == 1 else "The device is too slow for Focus: raw microphone for a while."
            out.append({"type": "diag", "code": "focus.mode", "level": "info" if whole else "warn", "data": data})
        elif kind == 11:
            out.append({"type": "diag", "code": "speech.whisper", "level": "info", "data": {"on": True, "start": b, "at": c} if a == 1 else {"on": False, "at": c}})
        elif kind < 5:
            e = _event(kind, a, b, c)
            if kind == 1 and level:
                e.update(level)
                level = None
            out.append(e)
    return out


def _near(near: bool) -> Optional[float]:
    if not isinstance(near, (bool, np.bool_)):
        raise TypeError("near is True or False")
    return _alkove.NEAR_GAP_DB if near else None


def _part(raw: tuple) -> Part:
    audio, p = raw
    return Part(p["start"], _audio(audio), [Speech(x["start"], x["end"]) for x in p["speech"]], p["diag"], p.get("trace"), p["wakes"])


def _voice(models: Models, voiceprint: Any) -> Tuple[Optional["Voiceprint"], Any]:
    """A `Voiceprint` as it is; a recording of the user at 16 kHz gives the print Timbre makes of it, and itself as Focus's sample."""
    if voiceprint is None or isinstance(voiceprint, Voiceprint):
        return voiceprint, None
    if isinstance(voiceprint, (str, dict)):
        raise TypeError("voiceprint: a Voiceprint (Voiceprint.from_json reads a stored one) or a recording of the user at 16 kHz")
    _needs(models, "timbre")
    return Timbre(models).embed(voiceprint), voiceprint


def _options(focus: bool, voiceprint: Optional["Voiceprint"], strength: float, cue: Optional[bool], speech: Optional[SpeechParams], normalize: bool, trace: bool, rate: float, words: Optional[Iterable], context: str, sample: Any = None, low_power: bool = False, whispers: bool = False) -> dict:
    ws = [Word.of(w).to_json() for w in words or ()]
    return {
        "focus": {"print": voiceprint.embedding.tolist() if voiceprint is not None else None, "strength": strength, "sample": np.asarray(sample, dtype=np.float32).reshape(-1).tolist() if sample is not None else None, "lowPower": low_power, "whispers": whispers} if focus or voiceprint is not None else None,
        "cue": cue,
        "speech": (speech or SpeechParams())._dict(),
        "normalize": normalize,
        "trace": trace,
        "rate": float(rate),
        "spot": {"words": ws, "context": context} if ws else None,
    }


def _needs(models: Models, *names: str) -> None:
    missing = [n for n in names if n not in models]
    if missing:
        raise ValueError(f"{', '.join(missing)} not loaded: Models.load([{', '.join(repr(n) for n in names)}])")


class Processor:
    """Focus, Cue and Spot over audio pushed in blocks of any size, as real time feeds them: the output comes back aligned with the input, at 16 kHz. The options are those of `process`."""

    def __init__(
        self,
        models: Models,
        *,
        focus: bool = False,
        voiceprint: Any = None,
        strength: float = 1.0,
        cue: Optional[bool] = None,
        speech: Optional[SpeechParams] = None,
        normalize: bool = False,
        trace: bool = False,
        rate: int = RATE,
        words: Optional[Iterable] = None,
        context: str = "anywhere",
        low_power: bool = False,
        whispers: bool = False,
        _sample: Any = None,
    ):
        voiceprint, sample = _voice(models, voiceprint)
        opts = _options(focus, voiceprint, strength, cue, speech, normalize, trace, rate, words, context, sample if _sample is None else _sample, low_power, whispers)
        _check(models, opts)
        self._p = _alkove.Processor(models.get("focus"), models.get("cue"), models.spot(), opts, models.get("timbre"))

    def push(self, pcm: Any) -> Part:
        """Float32 samples (or int16) at the rate given, any length."""
        return _part(self._p.push(_samples(pcm)))

    def end(self) -> Part:
        """The samples still inside the models, and the speech still open, closed at the end."""
        return _part(self._p.end())


def _check(models: Models, opts: dict) -> None:
    if opts["focus"]:
        # kept in step with the core's `alone` (process.rs)
        alone = opts["cue"] is False and not opts["normalize"] and (opts["focus"]["print"] is not None or opts["focus"].get("sample") is not None)
        _needs(models, "focus", *([] if alone else ["cue"]))
    elif opts["cue"]:
        _needs(models, "cue")
    if opts["spot"]:
        _needs(models, "spot")


def process(
    models: Models,
    pcm: Any,
    *,
    rate: int = RATE,
    focus: bool = False,
    voiceprint: Any = None,
    strength: float = 1.0,
    cue: Optional[bool] = None,
    speech: Optional[SpeechParams] = None,
    normalize: bool = False,
    trace: bool = False,
    words: Optional[Iterable] = None,
    context: str = "anywhere",
    low_power: bool = False,
    whispers: bool = False,
    _sample: Any = None,  # the lab's benches: a sample apart from the print
) -> Part:
    """A whole recording, as real time would go through it: the audio as long as the input at 16 kHz, the speech, the wakes, the diag. `voiceprint`, a `Voiceprint` or a few seconds of the user alone at 16 kHz (its print, and Focus's sample from the first word), runs Focus without `focus=True`. `cue`: None, speech found behind Focus when it runs; False, no speech, and with a `voiceprint` and no `normalize`, Cue neither needed nor run. `low_power`: Focus without its separator, as a device too slow for it runs. `whispers`: True, a whisper of half a second or more passes as the mic gives it, Focus removing whispers, and a diag `speech.whisper` tells it."""
    voiceprint, sample = _voice(models, voiceprint)
    opts = _options(focus, voiceprint, strength, cue, speech, normalize, trace, RATE, words, context, sample if _sample is None else _sample, low_power, whispers)
    _check(models, opts)
    x = _samples(pcm)
    if rate != RATE:
        x = bytes(_alkove.resample(x, float(rate), float(RATE)))
    return _part(_alkove.process(models.get("focus"), models.get("cue"), models.spot(), x, opts, models.get("timbre")))


class Lex:
    """Text to phonemes in fr, en, es, pt, it, ca, ro, de, nl, pl, sv: Lex's beam search, word by word, in the languages loaded."""

    langs = tuple(_alkove.LANGS)
    """The languages Lex reads."""
    inventory = tuple(_alkove.inventory())
    """Spot's 65 phonemes in IPA: the symbols a word between slashes may use (stress and length marks are ignored)."""

    def __init__(self, models: Models):
        names = [n for n in models.names() if n.startswith("lex-")]
        if not names:
            raise ValueError("lex not loaded: Models.load(['lex'], langs=[...])")
        self._l = _alkove.Lex(models.get(names[0]))
        for n in names[1:]:
            self._l.add(models.get(n))

    def phonemize(self, text: Union[str, Sequence[str]], lang: str) -> list:
        """The likeliest pronunciations first, [{ipa, p}]; a list of them for a list of texts."""
        if lang not in self.langs:
            raise AlkoveError("lang.unsupported", f"No {lang}: {', '.join(self.langs)} only.")
        texts = [text] if isinstance(text, str) else list(text)
        out = [[{"ipa": p["ipa"], "p": p["p"]} for p in ps] for ps in self._l.phonemize(texts, lang)]
        return out[0] if isinstance(text, str) else out

    def compile(self, text: str, lang: Union[str, Sequence[str]]) -> Word:
        """`compile` with this Lex: a typed word in one or more of its languages."""
        return compile(text, lang, lex=self)

    @staticmethod
    def distance(a: str, b: str) -> float:
        """0 = the same sound; a substitution between interchangeable phonemes costs half."""
        return _alkove.distance(a, b)


def compile(text: str, lang: Union[str, Sequence[str]] = (), *, lex: Optional[Lex] = None) -> Word:
    """A typed word in one or more languages (needs `lex`), or phonemes between slashes like "/kamij/" (does not)."""
    langs = [lang] if isinstance(lang, str) else list(lang)
    for l in langs:
        if l not in Lex.langs:
            raise AlkoveError("lang.unsupported", f"No {l}: {', '.join(Lex.langs)} only.")
    r = _alkove.compile(None if lex is None else lex._l, text, langs)
    return Word(r["word"], r["warnings"])


def commands(spec: Mapping[str, Any], lang: Union[str, Sequence[str]], *, lex: Lex) -> List[dict]:
    """An app's commands compiled per language, for `Listener`: {"commands": [{"id", "phrases"}], "lists"?: {name: [...]}}; phrases hold {number} (1 to 99) and {list} slots, and come per language ({"fr": [...], "en": [...]}) when there are several."""
    langs = [lang] if isinstance(lang, str) else list(lang)
    for l in langs:
        if l not in Lex.langs:
            raise AlkoveError("lang.unsupported", f"No {l}: {', '.join(Lex.langs)} only.")
    return _alkove.commands(lex._l, dict(spec), langs)


@dataclass
class Heard:
    """One of Spot's frames, every 30 ms: its step, the speech probability (None for the first), each word's score, the wakes."""

    step: int
    speech: Optional[float]
    scores: List[Tuple[str, float]]
    wakes: List[dict]


class Listener:
    """Spot and the words it listens for, on 16 kHz audio of any block size: a wake word on a raw microphone."""

    def __init__(self, models: Models, words: Iterable = (), context: str = "pause", commands: Optional[List[dict]] = None):
        _needs(models, "spot")
        self._names: List[str] = []
        self._l = _alkove.Listener(models.spot(), {**self._words(words, context), "commands": list(commands or [])})

    def _words(self, words: Iterable, context: str) -> dict:
        ws = [Word.of(w) for w in words]
        self._names = [w.text for w in ws]
        return {"words": [w.to_json() for w in ws], "context": context}

    def set_words(self, words: Iterable, context: str = "pause") -> None:
        """Listen for other words from the next frame on, on the same clock."""
        self._l.set_words(self._words(words, context))

    def set_commands(self, commands: Optional[List[dict]]) -> None:
        """Commands compiled by `commands()`, decoded at the end of each utterance from the next frame on; None for none."""
        self._l.set_commands({"commands": list(commands or [])})

    def push(self, pcm: Any) -> List[Heard]:
        """16 kHz audio, any length; one `Heard` per 30 ms frame it completes."""
        return [Heard(int(step), speech, list(zip(self._names, scores)), wakes) for step, speech, scores, wakes in self._l.push(_samples(pcm))]

    def events(self) -> List[dict]:
        """What the utterances that ended since the last call gave: {"type": "language", "lang", "p", ...} when two languages or more run, {"type": "command", "id", "phrase", "slots", ...}; times in seconds of audio pushed."""
        return self._l.events()


@dataclass(frozen=True)
class AlignedWord:
    """A word of a given text and when it was said, in seconds; `index` counts the text's pieces between spaces, `text.split()[index]`."""

    index: int
    text: str
    start: float
    end: float


@dataclass(frozen=True)
class Reading:
    """The word of a given text being said; `index` counts the text's pieces between spaces."""

    index: int
    text: str


def _transcript(models: Models, text: str, lang: str) -> dict:
    if lang not in Lex.langs:
        raise AlkoveError("lang.unsupported", f"No {lang}: {', '.join(Lex.langs)} only.")
    if f"spot-{lang}" not in models or f"lex-{lang}" not in models:
        raise ValueError(f"{lang} not loaded: Models.load(['spot', 'lex'], langs=[{lang!r}])")
    return _alkove.transcript(Lex(models)._l, text, lang)


def _aligned(words: Iterable[dict]) -> List[AlignedWord]:
    return [AlignedWord(int(w["index"]), w["text"], w["start"], w["end"]) for w in words]


def align(models: Models, pcm: Any, text: str, lang: str, *, rate: int = RATE) -> List[AlignedWord]:
    """A whole recording and the text said in it, in its order: when each word was said. Needs `Models.load(["spot", "lex"], langs=[lang])`."""
    t = _transcript(models, text, lang)
    x = _samples(pcm)
    if rate != RATE:
        x = bytes(_alkove.resample(x, float(rate), float(RATE)))
    return _aligned(_alkove.align(models.spot(), x, t))


class Aligner:
    """The voice aligned as it comes on the text it reads: each word told once it was said. It follows a reader who skips, repeats or starts again, and says nothing on other speech. Needs `Models.load(["spot", "lex"], langs=[lang])`."""

    def __init__(self, models: Models, text: str, lang: str):
        self._models = models
        self._lang = lang
        self._a = _alkove.Aligner(models.spot(), _transcript(models, text, lang))

    def push(self, pcm: Any) -> List[AlignedWord]:
        """16 kHz audio, any length; the words it completes, in seconds of audio pushed."""
        return _aligned(self._a.push(_samples(pcm)))

    @property
    def reading(self) -> Optional[Reading]:
        """The word being said, as soon as its first sounds are heard: the one to show. It stays there when the reader stops; None before the first one."""
        r = self._a.reading
        return Reading(*r) if r else None

    def set_text(self, text: str) -> None:
        """Another text in the same language, or the same from its beginning, from the next frame on."""
        self._a.set_transcript(_transcript(self._models, text, self._lang))


class Enroller:
    """The user says the word `takes` times: thresholds set from these takes and from what is heard between them."""

    def __init__(self, models: Models, word: Union[Word, dict, str], *, takes: int = 3, chain: str = "raw"):
        _needs(models, "spot")
        self._e = _alkove.Enroller(models.spot(), Word.of(word).to_json(), takes, chain)
        self.done = False
        """True once `takes` takes with the word were heard."""

    def push(self, pcm: Any) -> List[dict]:
        """16 kHz audio; the takes heard in it ({score, ok, start, end, pronunciation})."""
        r = self._e.push(_samples(pcm))
        self.done = r["done"]
        return r["takes"]

    def result(self) -> Tuple[Word, List[dict], List[dict]]:
        """The word set on the takes, the takes, and what to warn about; ValueError (word.no-take) when no take was heard."""
        r = self._e.result()
        return Word(r["word"], r["warnings"]), r["takes"], r["warnings"]


class Chain:
    """The real-time chain, one hop of 256 samples at 16 kHz at a time: Focus, Cue, the mix with the raw mic, the level, the gate. Its output is `delay` samples late."""

    HOP = 256
    """The samples of one `step`, at 16 kHz: 16 ms."""

    def __init__(
        self,
        models: Models,
        *,
        gate: bool = False,
        normalize: bool = False,
        strength: float = 1.0,
        voiceprint: Any = None,
        speech: Optional[SpeechParams] = None,
        near: bool = False,
        turn: Union[bool, TurnParams] = False,
        interrupt: Union[bool, InterruptParams] = False,
        low_power: Optional[bool] = None,
        cue: bool = True,
        whispers: bool = False,
    ):
        """`cue`: False, Focus alone, Cue neither needed nor run: no speech events, so no `gate`, `near`, `turn` or `interrupt`, no leveling with `normalize`, and no print learned from the stream (give a `voiceprint`). `low_power`: True, Focus without its separator (a step-by-step chain never adapts to the machine by itself; `Live` does). `voiceprint`: a `Voiceprint`, or a recording of the user at 16 kHz (its print and Focus's sample). Each speechend carries its level (`voiceDb`, Focus's output before the leveling; `noiseDb`, the mic's floor; `refDb`, the session's main voice, None until heard twice). `near`: a voice 10 dB under the session's main one is no speech, but a diag `speech.far`.
        `turn` (True or `TurnParams`): `turn` every 0.1 s of a pause (`pause`, `probability` of the turn's end, `hesitation`, `at`), then `turnend` (`start`, `end`, `probability`, `hesitation`, `at`). `interrupt` (True or `InterruptParams`): `interruptstart`, `interrupt`, `interruptcancel` for speech that starts while `far_end_active`. `whispers`: True, a whisper of half a second or more passes as the mic gives it, Focus removing whispers, and a diag `speech.whisper` tells it; Cue then runs a second time, on the mic."""
        _needs(models, "focus", *(["cue"] if cue else []))
        self._models = models
        voiceprint, sample = _voice(models, voiceprint)
        print_ = _samples(voiceprint.embedding) if voiceprint is not None else None
        self._c = _alkove.Chain(models.get("focus"), models.get("cue") if cue else None, gate, normalize, strength, sleep=True, speech_params=(speech or SpeechParams())._tuple(), print=print_, levels=True, near=_near(near), turn=_opt(turn), interrupt=_opt(interrupt), timbre=models.get("timbre"), low_power=low_power, whispers=whispers)
        if sample is not None:
            self._c.set_sample(_samples(sample))

    def step(self, hop: Any) -> Tuple[np.ndarray, List[dict]]:
        """One hop in, one hop out, and the events it gave (speech, idle, diag, then turns and interruptions)."""
        out, events, _, turned = self._c.step(_samples(hop))
        return _audio(out), _events(events) + turned

    def far_end_active(self, on: bool) -> None:
        """The far end (the agent's voice) starts or stops: speech that starts while it speaks may interrupt it, and Cue's end of turn reads it."""
        self._c.far_end_active(on)

    def set_voiceprint(self, voiceprint: Any) -> None:
        """A `Voiceprint`, or a recording of the user at 16 kHz (its print and Focus's sample), applied at the next hop; None: no print, Focus keeps every voice."""
        voiceprint, sample = _voice(self._models, voiceprint)
        self._c.set_print(_samples(voiceprint.embedding) if voiceprint is not None else None)
        if sample is not None:
            self._c.set_sample(_samples(sample))

    def set_strength(self, s: float) -> None:
        """How much of Focus goes out, 0 to 1, the rest being the raw mic: 0.8 is 80 % Focus."""
        self._c.set_strength(s)

    def set_enabled(self, on: bool) -> None:
        """Off: the raw mic, at the same delay, with a short fade."""
        self._c.set_enabled(on)

    def set_listen(self, on: bool) -> None:
        """Off: no speech until it is on again, the phrase under way dropped (`speechcancel`); back on, the speech under way is no phrase."""
        self._c.set_listen(on)

    def hold(self) -> None:
        """A phrase from now until `release`, whatever Cue hears (hold to talk); one Cue had opened goes on as the held one."""
        self._c.hold()

    def release(self) -> None:
        """Its speechend comes once the output holds the whole phrase, `delay` samples later."""
        self._c.release()

    @property
    def delay(self) -> int:
        """Samples between a sample going in and coming out: Focus's lag, plus the gate's look-ahead with `gate`."""
        return self._c.delay

    @property
    def speaking(self) -> bool:
        """Cue hears speech now."""
        return self._c.speaking

    @property
    def sleeping(self) -> bool:
        """Focus and Cue paused in a silence: after 2 s of quiet, until the mic rises 9 dB over its noise floor."""
        return self._c.sleeping

    @property
    def gain_db(self) -> float:
        """The gain `normalize` applies now, in dB."""
        return self._c.gain_db

    @property
    def input_gain_db(self) -> float:
        """The gain a quiet mic gets before Focus, which takes a voice under -45 dBFS for noise: 0 dB at a normal level, up to 24 dB, set on loud moments only."""
        return self._c.input_gain_db


class Turns:
    """Cue alone on the raw microphone, without Focus, for a microphone across the room: its phrases, the user's turns (`turn`, `turnend`) and, with `interrupt`, the far end's interruptions, as `Chain` gives them."""

    def __init__(
        self,
        models: Models,
        rate: int = 16000,
        *,
        speech: Optional[SpeechParams] = None,
        turn: Union[bool, TurnParams] = True,
        interrupt: Union[bool, InterruptParams] = False,
    ):
        _needs(models, "cue")
        self.rate = rate
        """The stream's rate, in Hz."""
        self._t = _alkove.CueTurns(models.get("cue"), float(rate), (speech or SpeechParams())._tuple(), _opt(turn), _opt(interrupt))

    def push(self, pcm: Any) -> List[dict]:
        """Samples in (float32, or int16), the events they gave (speechstart, speechend, turn, turnend, interruptions), in seconds from the stream's start."""
        return self._t.push(_samples(pcm))

    def far_end_active(self, on: bool) -> None:
        """The far end (the agent's voice) starts or stops: speech that starts while it speaks may interrupt it, and Cue's end of turn reads it."""
        self._t.far_end_active(on)


class Live:
    """The chain on a live stream at any rate, as the web SDK runs it in real time: frames in, the processed samples that are ready out, at the same rate."""

    def __init__(
        self,
        models: Models,
        rate: int,
        *,
        gate: bool = False,
        normalize: bool = False,
        strength: float = 1.0,
        voiceprint: Any = None,
        speech: Optional[SpeechParams] = None,
        near: bool = False,
        turn: Union[bool, TurnParams] = False,
        interrupt: Union[bool, InterruptParams] = False,
        low_power: Optional[bool] = None,
        cue: bool = True,
        whispers: bool = False,
    ):
        """`voiceprint`, `near`, `turn`, `interrupt`, `cue` and `whispers` as for `Chain`; without a voiceprint and with Timbre loaded, the user's print is learned from the stream as the web SDK's inputs learn it, never while the far end speaks (`learn` events with its `progress`, then `voiceprint` with the `Voiceprint`). `low_power`: True, Focus without its separator; False, never cut; None, adapts to the machine in real time: more threads first, then without the separator, then the raw mic when Focus alone does not keep up, each tried again later (a diag `focus.mode` with `focus`, `separator`, `threads`); each speechend carries its level."""
        _needs(models, "focus", *(["cue"] if cue else []))
        self._models = models
        voiceprint, sample = _voice(models, voiceprint)
        print_ = _samples(voiceprint.embedding) if voiceprint is not None else None
        self.rate = rate
        """The stream's rate, in and out, in Hz."""
        self._l = _alkove.Live(models.get("focus"), models.get("cue") if cue else None, float(rate), gate, normalize, strength, sleep=True, speech_params=(speech or SpeechParams())._tuple(), print=print_, levels=True, near=_near(near), turn=_opt(turn), interrupt=_opt(interrupt), timbre=models.get("timbre"), low_power=low_power, spot=models.spot(), whispers=whispers)
        if sample is not None:
            self._l.set_sample(_samples(sample))

    def push(self, pcm: Any) -> Tuple[np.ndarray, List[dict]]:
        """Samples in (float32, or int16), the ones ready out, and the events (speech, idle, diag, then turns, interruptions and, with `spot-lang` and two languages loaded, `language` per utterance), in seconds from the stream's start."""
        out, events, turned = self._l.push(_samples(pcm))
        for e in turned:
            if e.get("type") == "voiceprint":
                e["voiceprint"] = Voiceprint(e.pop("json"))
        return _audio(out), _events(events) + turned

    def far_end_active(self, on: bool) -> None:
        """The far end (the agent's voice) starts or stops: speech that starts while it speaks may interrupt it, and Cue's end of turn reads it."""
        self._l.far_end_active(on)

    def set_voiceprint(self, voiceprint: Any) -> None:
        """As `Chain.set_voiceprint`; None learns the print from the stream again."""
        voiceprint, sample = _voice(self._models, voiceprint)
        self._l.set_print(_samples(voiceprint.embedding) if voiceprint is not None else None)
        if sample is not None:
            self._l.set_sample(_samples(sample))

    def set_strength(self, s: float) -> None:
        """How much of Focus goes out, 0 to 1, the rest being the raw mic: 0.8 is 80 % Focus."""
        self._l.set_strength(s)

    def set_enabled(self, on: bool) -> None:
        """Off: the raw mic, at the same delay, with a short fade."""
        self._l.set_enabled(on)

    def set_listen(self, on: bool) -> None:
        """As `Chain.set_listen`."""
        self._l.set_listen(on)

    def hold(self) -> None:
        """As `Chain.hold`."""
        self._l.hold()

    def release(self) -> None:
        """As `Chain.release`."""
        self._l.release()

    @property
    def input_gain_db(self) -> float:
        """The gain a quiet mic gets before Focus, which takes a voice under -45 dBFS for noise: 0 dB at a normal level, up to 24 dB, set on loud moments only."""
        return self._l.input_gain_db

    @property
    def speaking(self) -> bool:
        """Cue hears speech now."""
        return self._l.speaking


class SpeechTracker:
    """Cue's state machine on its probabilities, frame by frame: what `Processor` and the web SDK decide, for frameworks that want each step."""

    def __init__(self, speech: Optional[SpeechParams] = None, frame_secs: float = 0.03):
        self._t = _alkove.SpeechTracker((speech or SpeechParams())._tuple(), frame_secs)

    def push(self, p: float, k: int) -> Optional[dict]:
        """Frame k's probability; a `speechstart` or `speechend` event when speech starts or ends."""
        e = self._t.push(p, k)
        return None if e is None else _event(e[0], e[1], e[2], 0.0)

    def reset(self) -> None:
        """Back to silence, with no `speechend` for the speech it was in."""
        self._t.reset()

    @property
    def active(self) -> bool:
        """Speech is open: a frame went over `confidence`, and `stop_secs` under `exit_confidence` have not passed yet."""
        return self._t.active

    @property
    def confirmed(self) -> bool:
        """The open speech lasted `start_secs`: its `speechstart` was given."""
        return self._t.confirmed


def to_int16(pcm: Any) -> np.ndarray:
    """Float samples to int16 as the web SDK writes them: clipped, scaled by 32768 below zero and 32767 above, truncated."""
    x = np.clip(np.asarray(pcm, dtype=np.float64), -1, 1)
    return np.where(x < 0, x * 32768, x * 32767).astype(np.int16)


class Timbre:
    """Who is speaking: a print from 16 kHz audio (1.5 s or more), compared with others."""

    def __init__(self, models: Models):
        _needs(models, "timbre")
        self._t = _alkove.Timbre(models.get("timbre"))

    def embed(self, pcm: Any) -> Voiceprint:
        """Windows of 1.5 s, half overlapping, their mean without the 10 % least alike."""
        return Voiceprint(self._t.embed(_samples(pcm), "raw"))

    @staticmethod
    def verify(a: Voiceprint, b: Voiceprint, *, level: str = "balanced") -> Tuple[bool, float]:
        """a: the known print, b: the voice heard; `level` lenient, balanced or strict, thresholds set for how much voice each holds."""
        r = _alkove.voiceprint({"op": "verify", "a": a._data, "b": b._data, "level": level})
        return r["same"], r["score"]

    @staticmethod
    def identify(voice: Voiceprint, known: dict, *, level: str = "balanced") -> Optional[Tuple[str, float]]:
        """The known voice that matches best, if any matches."""
        r = _alkove.voiceprint({"op": "identify", "voice": voice._data, "known": [[k, p._data] for k, p in known.items()], "level": level})
        return None if r is None else (r["who"], r["score"])


class VoiceprintLearner:
    """A print learned from the user's speech, as the inputs of the web SDK learn it: a window joins only if it sounds like the others."""

    def __init__(self, models: Models, *, voiceprint: Optional[Voiceprint] = None):
        _needs(models, "timbre")
        self._t = _alkove.Timbre(models.get("timbre"))
        self._l = _alkove.Learner("raw", voiceprint._data if voiceprint is not None else None)

    def offer(self, pcm: Any) -> dict:
        """Speech of any length, cut into 1.5 s windows, quiet ones skipped: {accepted, rejected, restarted, progress, ready}."""
        return self._l.offer(self._t, _samples(pcm))

    @property
    def progress(self) -> float:
        """0 to 1: the windows accepted so far, out of the 4 (6 s of voice) a print needs."""
        return self._l.progress

    @property
    def ready(self) -> bool:
        """The print has its 4 windows: Focus can use it."""
        return self._l.ready

    @property
    def voiceprint(self) -> Optional[Voiceprint]:
        """The print learned so far once `ready`, else None."""
        p = self._l.voiceprint()
        return None if p is None else Voiceprint(p)

    def forget(self) -> None:
        """Drops every window: learning starts again from nothing."""
        self._l.forget()


class Resampler:
    """Windowed sinc between any two rates, across chunks; `aligned` puts output k exactly on input k × ratio (files), else half a window late (real time)."""

    def __init__(self, in_rate: int, out_rate: int, *, aligned: bool = False):
        self._r = _alkove.Resampler(float(in_rate), float(out_rate), aligned)

    def push(self, pcm: Any) -> np.ndarray:
        """Samples at `in_rate`, any length; the ones ready at `out_rate`."""
        return _audio(self._r.push(_samples(pcm)))


def resample(pcm: Any, in_rate: int, out_rate: int) -> np.ndarray:
    """A whole signal from one rate to another, as long as the input at the new rate."""
    return _audio(_alkove.resample(_samples(pcm), float(in_rate), float(out_rate)))
