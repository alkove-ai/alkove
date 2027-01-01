from __future__ import annotations

import asyncio
from typing import Any, Optional

import numpy as np
from pipecat.audio.filters.base_audio_filter import BaseAudioFilter
from pipecat.frames.frames import BotStartedSpeakingFrame, BotStoppedSpeakingFrame, FilterControlFrame, FilterEnableFrame, FilterUpdateSettingsFrame
from pipecat.observers.base_observer import BaseObserver, FramePushed

import alkove

from .models import models as shared_models


class AlkoveFilter(BaseAudioFilter):
    """Alkove Focus as the transport's `audio_in_filter`: keeps the user's voice, from a print it learns or the one given, and removes the others and the noise."""

    def __init__(self, *, models: Optional[alkove.Models] = None, voiceprint: Any = None, strength: float = 1.0, normalize: bool = False) -> None:
        self._models = models
        self._voiceprint = voiceprint
        self._strength = strength
        self._normalize = normalize
        self._enabled = True
        self._far = False
        self._live: Optional[alkove.Live] = None

    async def start(self, sample_rate: int) -> None:
        self._models = self._models or await asyncio.to_thread(shared_models)
        self._rate = sample_rate
        self._open()

    def _open(self) -> None:
        self._live = alkove.Live(self._models, self._rate, normalize=self._normalize, strength=self._strength, voiceprint=self._voiceprint, cue=self._cue)
        self._live.set_enabled(self._enabled)
        self._live.far_end_active(self._far)

    def far_end_active(self, on: bool) -> None:
        """The bot starts or stops speaking: no print is learned from its echo. `observer()` tells it by itself."""
        self._far = on
        if self._live is not None:
            self._live.far_end_active(on)

    def observer(self) -> BaseObserver:
        """The pipeline's observer that tells this filter when the bot speaks: a transport gives its filter the audio only."""
        return _BotSpeaking(self)

    @property
    def _cue(self) -> bool:
        # Cue finds the speech a print is learned from and the level is set on; Focus alone gives the same bits
        return self._voiceprint is None or self._normalize

    async def stop(self) -> None:
        self._live = None

    # FilterUpdateSettingsFrame: `strength` (0 to 1) and `voiceprint` (an alkove.Voiceprint, a 16 kHz recording of the user, or None)
    async def process_frame(self, frame: FilterControlFrame) -> None:
        if isinstance(frame, FilterEnableFrame):
            self._enabled = frame.enable
            if self._live is not None:
                self._live.set_enabled(frame.enable)
        elif isinstance(frame, FilterUpdateSettingsFrame):
            if "strength" in frame.settings:
                self._strength = float(frame.settings["strength"])
                if self._live is not None:
                    self._live.set_strength(self._strength)
            if "voiceprint" in frame.settings:
                cue, self._voiceprint = self._cue, frame.settings["voiceprint"]
                if self._live is not None and self._cue and not cue:
                    # a stream without Cue cannot learn a print
                    self._open()
                elif self._live is not None:
                    self._live.set_voiceprint(self._voiceprint)

    # the samples that are ready, b"" while the first hop fills; disabled, the raw mic at the same delay
    async def filter(self, audio: bytes) -> bytes:
        if self._live is None:
            return audio
        out, _ = self._live.push(np.frombuffer(audio, dtype=np.int16))
        return alkove.to_int16(out).tobytes()


class _BotSpeaking(BaseObserver):
    def __init__(self, audio_filter: AlkoveFilter) -> None:
        super().__init__()
        self._filter = audio_filter
        self._last = -1

    async def on_push_frame(self, data: FramePushed) -> None:
        # every processor pushes a frame on: a start may come again after its stop
        if isinstance(data.frame, (BotStartedSpeakingFrame, BotStoppedSpeakingFrame)) and data.frame.id > self._last:
            self._last = data.frame.id
            self._filter.far_end_active(isinstance(data.frame, BotStartedSpeakingFrame))
