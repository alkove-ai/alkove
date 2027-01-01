## 0.1.5

- On the native SDKs 0.6.5: on a busy phone, the sample of the user's voice that Focus gathers from the stream no longer stops at its first seconds.

## 0.1.4

- On the native SDKs 0.6.4: `AgentOptions(anyWhisper: true)`, with `onlyMyVoice` and `whispers`, lets a whisper pass though a print cannot tell whose it is.

## 0.1.3

- On the native SDKs 0.6.3: someone already talking when the microphone opens is heard at once. Whispers pass only with `AgentOptions(whispers: true)`; 0.1.2 let them through by default.

## 0.1.2

- `AlignInput`: a text the user reads, the word being said on `reading`, each word on `words` once it was said, with its start and end; `Usage.align` for `Alkove.preload` and `Alkove.cached`.
- On the native SDKs 0.6.2, which let a user's whispers through (diag `speech.whisper`).

## 0.1.1

- The package's LICENSE is Apache-2.0, as the rest of Alkove, with its NOTICE (0.1.0 carried an MIT text by mistake).

## 0.1.0

- First version, on the native SDKs 0.6.0: `AgentInput`, `WakeListener`, their events as a `Stream` of sealed classes, `Spot.compile`, `Spot.commands`, `Alkove.configure`, `Alkove.preload` and `Alkove.cached` with `langs` and `wake`, voiceprints, `farEndActive`, `lowPower`, `AlkoveError` with the SDK's codes.
