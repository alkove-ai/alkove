"""One Wyoming client: the words it asks for, its audio through Spot, a detection per wake."""

import logging
import time
from typing import Optional

import alkove
import numpy as np
from wyoming.asr import Transcribe
from wyoming.audio import AudioChunk, AudioChunkConverter, AudioStart, AudioStop
from wyoming.event import Event
from wyoming.info import Attribution, Describe, Info, WakeModel, WakeProgram
from wyoming.server import AsyncEventHandler
from wyoming.wake import Detect, Detection, NotDetected

from . import __version__
from .turn import TurnProxy, TurnSetup
from .words import Spoken, Words

_LOGGER = logging.getLogger(__name__)
ALKOVE = Attribution(name="Alkove", url="https://github.com/alkove-ai/alkove")


class SpotHandler(AsyncEventHandler):
    def __init__(self, models: alkove.Models, words: Words, context: str, *args, turn: Optional[TurnSetup] = None, **kwargs) -> None:
        super().__init__(*args, **kwargs)
        self.turn = turn
        self.proxy: Optional[TurnProxy] = None
        self.models = models
        self.words = words
        self.context = context
        self.converter = AudioChunkConverter(rate=16000, width=2, channels=1)
        self.chosen: list[Spoken] = list(words.by_name.values())[:1]
        self._active_chosen: list[Spoken] = list(self.chosen)
        self.listener: alkove.Listener | None = None
        self.detected = False
        self.client = str(time.monotonic_ns())

    def _start_listener(self) -> None:
        self._active_chosen = list(self.chosen)
        self.listener = alkove.Listener(self.models, [s.word for s in self._active_chosen], self.context)

    async def _close_proxy(self) -> None:
        proxy, self.proxy = self.proxy, None
        if proxy is None or proxy.done:
            return
        proxy.done = True
        if proxy.client is not None:
            try:
                await proxy.client.disconnect()
            except OSError:
                _LOGGER.debug("%s: closing prior speech-to-text connection failed", self.client, exc_info=True)

    async def disconnect(self) -> None:
        await self._close_proxy()
        await super().disconnect()

    async def handle_event(self, event: Event) -> bool:
        if Describe.is_type(event.type):
            info = self.info()
            if self.turn is not None:
                info.asr = [await self.turn.program()]
            await self.write_event(info.event())
        elif Transcribe.is_type(event.type) and self.turn is not None:
            await self._close_proxy()
            self.proxy = TurnProxy(self.turn, self.write_event)
            await self.proxy.transcribe(Transcribe.from_event(event))
        elif self.proxy is not None and AudioStart.is_type(event.type):
            await self.proxy.start(AudioStart.from_event(event))
        elif self.proxy is not None and AudioChunk.is_type(event.type):
            await self.proxy.chunk(AudioChunk.from_event(event))
        elif self.proxy is not None and AudioStop.is_type(event.type):
            await self.proxy.finish()
            self.proxy = None
        elif Detect.is_type(event.type):
            names = Detect.from_event(event).names or []
            chosen = [s for s in (self.words.get(n) for n in names) if s is not None]
            if chosen:
                self.chosen = chosen
            _LOGGER.debug("%s listens for %s", self.client, [s.name for s in self.chosen])
        elif AudioStart.is_type(event.type):
            self._start_listener()
            self.detected = False
        elif AudioChunk.is_type(event.type):
            if self.listener is None:
                self._start_listener()
            chunk = self.converter.convert(AudioChunk.from_event(event))
            for heard in self.listener.push(np.frombuffer(chunk.audio, dtype=np.int16)):
                for wake in heard.wakes:
                    spoken = next(s for s in self._active_chosen if s.word.text == wake["word"])
                    self.detected = True
                    await self.write_event(Detection(name=spoken.name, timestamp=int(wake["end"] * 1000)).event())
                    _LOGGER.debug("%s: %s at %.2f s, score %.3f (%s)", self.client, spoken.name, wake["end"], wake["score"], wake["context"])
        elif AudioStop.is_type(event.type) and not self.detected:
            await self.write_event(NotDetected().event())
        return True

    def info(self) -> Info:
        models = [WakeModel(name=s.name, description=s.text, phrase=s.text, attribution=ALKOVE, installed=True, languages=[s.lang], version=alkove.__version__) for s in self.words.by_name.values()]
        return Info(
            wake=[
                WakeProgram(
                    name="alkove",
                    description="Alkove's Spot: any word you type is a wake word, in 11 languages, with no training",
                    attribution=ALKOVE,
                    installed=True,
                    version=__version__,
                    models=models,
                )
            ]
        )
