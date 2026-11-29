---
title: Models
description: The five Alkove models, what each one does, how big it is, and which part of the SDK runs it.
sidebar:
  label: Overview
  order: 0
---

Alkove is five small models, each doing a single job, and one engine that runs them on the device: in WebAssembly in the browser, natively in Python, on Android and on iOS. You rarely load a model by hand: the recipes (`createCallInput`, `createAgentInput`, `createWakeListener`) and `Alkove.process()` load what they need.

## The five models

| Model | Job | Size | Languages |
|---|---|---|---|
| [alkove-focus-1](/docs/models/focus/) | Voice isolation: keeps its user's voice, from a print and a few seconds of that voice, and removes noise, music and other voices | 2.3 MB | any (speech) |
| [alkove-cue-1](/docs/models/cue/) | Voice activity: the probability that someone is speaking, every 30 ms, and that their turn ends | 1.3 MB | any (speech) |
| [alkove-spot-1](/docs/models/spot/) | Keyword spotting and voice commands: any typed word or listed phrase, no training, and the language of each utterance | 0.55 MB on Cue's first layers, plus 0.34 MB per language, and 0.26 MB with two languages or more | fr, en, es, it, pt, ca, ro, de, nl, pl, sv |
| [alkove-lex-1](/docs/models/lex/) | Pronunciation: a written word to its likely phonemes, with probabilities | 0.37 to 1.5 MB per language | fr, en, es, it, pt, ca, ro, de, nl, pl, sv |
| [alkove-timbre-1](/docs/models/timbre/) | Voiceprints: who is speaking, and the voice Focus keeps | 0.97 MB | any (speech) |

With one language (French), all five together weigh 6.8 MB (6,769,423 bytes); each other language adds its Spot top and its Lex, and a second language the language head. The SDK only downloads the languages of your words. All take 16 kHz mono audio (Lex takes text). The SDK resamples the microphone or your file for you.

The engine, `alkove-engine.wasm` (798 KB, 223 KB brotli), is Alkove's own: it runs these five models, with [the core](https://github.com/alkove-ai/alkove/tree/main/crates/core) that turns their outputs into features, and gives the same result to the bit on every target. It ships inside the npm package, runs on one thread, and needs WebAssembly SIMD. The engine and the `.alk` format are open: [the engine](https://github.com/alkove-ai/alkove/tree/main/crates/engine), [the format](https://github.com/alkove-ai/alkove/blob/main/crates/engine/FORMAT.md).

## Who runs what

| You use | Models loaded |
|---|---|
| [`createCallInput()`](/docs/start/call/), [`createAgentInput()`](/docs/start/agent/) | Focus, Cue and Timbre: Focus takes its user's voice through Timbre |
| `createAgentInput({ wake })` | Spot on the raw microphone, and Lex for a typed word |
| `input.spot(words)` on a call or agent input | Spot, reading Focus's output |
| [`createWakeListener()`](/docs/start/wake-word/) | Spot on the raw microphone; Timbre too with a `voiceprint` |
| `Spot.compile('word')` | Lex, to turn the text into phonemes (no model for phonemes written between slashes) |
| `Spot.enroll()` | Lex (for typed text), Spot, and Timbre (the takes also give a voiceprint) |
| [`Alkove.process()`](/docs/start/files/) | `focus` → Focus, Timbre and Cue, `cue` → Cue, `spot` → Spot |
| `Timbre.create()`, `VoiceprintLearner.create()` | Timbre |
| `Lex.create()` | Lex |

In a live input, Focus, Cue and Spot run in a real-time worker, fed by an AudioWorklet, with the Timbre that reads the microphone beside Focus. Learning and checking prints, Lex and `Alkove.process()` run in a second, background worker, so a voiceprint, a pronunciation or a file never delays the live audio. One engine serves the whole page, whatever the number of inputs.

To download models ahead (an onboarding screen, a settings page) and to check that a usage works offline:

```ts
import { Alkove } from 'alkove'

await Alkove.preload('call')
const offline = await Alkove.cached('wake', { typedWords: true, langs: ['fr'] })
```

See [Self-hosting models](/docs/guides/self-hosting/) for where the files come from and how they are cached.

## Speed

Measured natively on a Galaxy Z Fold8, one thread:

| Model | Cost |
|---|---|
| Focus | about 46 ms per second of audio, 170 once it reads its user's sample |
| Cue | 1.9 ms per second of audio |
| Spot | about 7.5 ms per second of audio |
| Timbre | 5.9 ms per 1.5 s window |
| Lex | about 2.9 ms per word |

On that phone the outputs are the same, to the bit, as on a desktop. Timbre runs on a 1.5 s window every 0.5 s while a print is in use, and Lex only when a word is compiled: neither runs per audio frame.

## Versions

Each version of the SDK pins its set of models by SHA-256. A file whose hash does not match is refused (`models.hash`), so the SDK always runs exactly the models it was tested with, wherever you host them.

When a model changes, the SDK version changes with it, and the [changelog](https://github.com/alkove-ai/alkove/blob/main/CHANGELOG.md) says what to redo:

- **Timbre changes**: voiceprints made by the previous Timbre no longer mean anything. `Voiceprint.fromJSON()` returns `null` for them: learn the print again (about 6 s of the user's voice on an input that learns). 0.5 is such a version: prints made by alkove-timbre-1-preview must be learned again (see the [changelog](https://github.com/alkove-ai/alkove/blob/main/CHANGELOG.md)).
- **Spot changes**: compiled words carry the Spot they were compiled for. A word from another Spot (another name or other weights) is refused with an `AlkoveError` `word.outdated`: compile its text again, or enroll it again. 0.6 is such a version: words compiled for alkove-spot-1-preview must be compiled again (see [moving to 0.6](/docs/guides/migration/)).

The five models are generation 1: `alkove-focus-1`, `alkove-timbre-1`, `alkove-cue-1`, `alkove-spot-1` and `alkove-lex-1` each name one set of weights. See [stability and versions](/docs/guides/stability/).

## License

Apache-2.0, for the weights and the SDK. The model cards on Hugging Face (`huggingface.co/alkove-ai/<model>`) give the full benchmarks and their datasets.

## Limits shared by all models

- **16 kHz.** The models work on 16 kHz audio: the output carries speech up to 8 kHz ("HD voice"), not full band.
- **Speech.** The models are built for speech, not music.
