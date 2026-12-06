"""The models of this version, by name: from your files, a folder, or Hugging Face at the pinned revision, each checked by its sha256."""

from __future__ import annotations

import hashlib
import http.client
import json
import os
import sys
import tempfile
import urllib.request
from pathlib import Path
from typing import Iterable, List, Mapping, Optional, Union

from . import _alkove
from .errors import AlkoveError

MANIFEST = json.loads(_alkove.MANIFEST)
"""The models this version runs: under `models`, by name, their file, size, sha256 and revision on Hugging Face."""
NAMES = tuple(MANIFEST["models"])
LANGS = tuple(n.split("-", 1)[1] for n in NAMES if n.startswith("lex-"))


def expand(names: Iterable[str], langs: Iterable[str] = ()) -> List[str]:
    """`spot` as Cue's file (Spot reads its speech plan), Spot's bottom and a top per language (no top without langs) and its language head for two languages or more, `spot-lang` as Cue's file, Spot's bottom and the language head with no top, `lex` as a Lex per language; other names as they are."""
    names, langs = list(names), list(langs)
    out: List[str] = []
    for n in names:
        if n == "lex" and not langs and not any(m.startswith("lex-") for m in names):
            raise ValueError(f"lex needs langs=: the languages of the words, among {', '.join(LANGS)}")
        for l in langs if n in ("spot", "lex", "spot-lang") else ():
            if l not in LANGS:
                raise AlkoveError("lang.unsupported", f"No {l}: {', '.join(LANGS)} only.")
        got = (["cue", "spot"] if n == "spot" else []) + [f"{n}-{l}" for l in langs] if n in ("spot", "lex") else ["cue", "spot", n] if n == "spot-lang" else [n]
        if n == "spot" and len(langs) > 1 and "spot-lang" in NAMES:  # the language head, once Spot hears two languages or more
            got.append("spot-lang")
        out += [g for g in got if g not in out]
    return out

Source = Union[str, os.PathLike, bytes]


def cache_dir() -> Path:
    """Where `fetch` keeps the models: `~/Library/Caches/alkove` on macOS, `%LOCALAPPDATA%\\alkove` on Windows, `$XDG_CACHE_HOME/alkove` or `~/.cache/alkove` elsewhere."""
    if sys.platform == "darwin":
        base = Path.home() / "Library" / "Caches"
    elif sys.platform == "win32":
        base = Path(os.environ.get("LOCALAPPDATA") or Path.home() / "AppData" / "Local")
    else:
        base = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    return base / "alkove"


def _spec(name: str) -> dict:
    try:
        return MANIFEST["models"][name]
    except KeyError:
        raise ValueError(f"no model named {name!r}: {', '.join(NAMES)}") from None


def _checked(name: str, data: bytes) -> bytes:
    m = _spec(name)
    digest = hashlib.sha256(data).hexdigest()
    if digest != m["sha256"]:
        raise AlkoveError("models.hash", f"{m['name']}: sha256 {digest}, expected {m['sha256']} (a truncated download, or the file of another version)")
    return data


def _url(name: str) -> str:
    m = _spec(name)
    if not m.get("revision"):
        raise AlkoveError("models.fetch", f"{m['name']}: not on Hugging Face in this version, pass dir= or files=")
    return f"https://huggingface.co/{MANIFEST['org']}/{m['name']}/resolve/{m['revision']}/{m['file']}"


def fetch(names: Iterable[str] = NAMES, *, cache: Optional[Union[str, os.PathLike]] = None, download: bool = True) -> dict:
    """Downloads the models into the cache once, checked by their sha256, and gives their paths. Nothing goes on the network afterwards; `download=False` only reads the cache."""
    root = Path(cache) if cache is not None else cache_dir()
    paths = {}
    names = list(names)
    if "focus" in names and "timbre" not in names:  # Focus takes its user's voice through Timbre
        names.append("timbre")
    for name in names:
        m = _spec(name)
        path = root / m["sha256"] / m["file"]
        if not path.exists():
            if not download:
                raise AlkoveError("models.fetch", f"{m['name']}: not in the cache {root}, fetch it first (alkove.fetch, or your framework's download step)")
            path.parent.mkdir(parents=True, exist_ok=True)
            try:
                with urllib.request.urlopen(_url(name), timeout=60) as r:
                    data = _checked(name, r.read())
            except (OSError, http.client.HTTPException) as e:
                raise AlkoveError("models.fetch", f"{m['name']}: {e}") from e
            # whole or not at all: another process may read the cache meanwhile
            with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
                try:
                    f.write(data)
                    f.close()
                    # the temporary file is 0600: a cache shared between users stays readable
                    os.chmod(f.name, 0o644)
                    os.replace(f.name, path)
                except BaseException:
                    os.unlink(f.name)
                    raise
        paths[name] = path
    return paths


class Models:
    """Models loaded once and shared by every `Processor` and `Chain`, in any thread."""

    def __init__(self, models: Mapping[str, "_alkove.Model"], langs: Iterable[str] = ()):
        self._models = dict(models)
        self._spot = None
        if "spot" in self._models:
            if "cue" not in self._models:
                raise AlkoveError("models.missing", "Spot reads Cue's file: load cue with spot.")
            self._spot = _alkove.SpotModels(self._models["cue"], self._models["spot"])
            for n, m in self._models.items():
                if n == "spot-lang":
                    self._spot.set_lang(m)
                elif n.startswith("spot-"):
                    self._spot.add(m)
            if "spot-lang" in self._models:  # the language head chooses among these too, with no top
                self._spot.add_langs(list(langs))

    @classmethod
    def load(
        cls,
        names: Iterable[str] = ("focus", "cue"),
        *,
        langs: Iterable[str] = (),
        dir: Optional[Union[str, os.PathLike]] = None,
        files: Optional[Mapping[str, Source]] = None,
        cache: Optional[Union[str, os.PathLike]] = None,
        download: bool = True,
    ) -> "Models":
        """`spot` and `lex` need `langs`, the languages of the words: Spot's top and Lex for each. `spot-lang` with two `langs` or more gives the language of each utterance (`language` events) on every `Live` and `Listener` of these models, with no top. `files` gives a path or the bytes of a model, `dir` a folder holding the .alk files, else they come from Hugging Face (`fetch`)."""
        files = dict(files or {})
        loaded = {}
        names = expand(names, langs)
        if "focus" in names and "timbre" not in names:  # Focus takes its user's voice through Timbre
            names.append("timbre")
        for name in names:
            src = files.get(name)
            if src is None and dir is not None:
                src = Path(dir) / _spec(name)["file"]
            if src is None:
                src = fetch([name], cache=cache, download=download)[name]
            data = bytes(src) if isinstance(src, (bytes, bytearray, memoryview)) else Path(src).read_bytes()
            loaded[name] = _alkove.Model(_checked(name, data))
        return cls(loaded, langs)

    def get(self, name: str) -> Optional["_alkove.Model"]:
        """The model of that name if it was loaded, else None: the handle the classes of this package take."""
        return self._models.get(name)

    def spot(self) -> Optional["_alkove.SpotModels"]:
        """Spot's bottom with every top loaded, or None: the core runs only the tops its words use."""
        return self._spot

    def names(self) -> List[str]:
        """The names loaded, a language's files by their own names (spot-fr, lex-fr)."""
        return list(self._models)

    def __contains__(self, name: str) -> bool:
        return name in self._models

    def __repr__(self) -> str:
        return f"Models({', '.join(self._models)})"
