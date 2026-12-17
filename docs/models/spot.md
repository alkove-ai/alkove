---
title: Spot
description: alkove-spot-1, open-vocabulary keyword spotting in 11 languages, for any typed word, with no training.
sidebar:
  order: 3
---

```ts
import { createWakeListener, Spot } from 'alkove'

const word = await Spot.compile('Nova', { lang: 'en' })
const wake = await createWakeListener({ words: [word] })
wake.on('wake', ({ word, score }) => console.log('heard', word, score))
```

**alkove-spot-1** detects any word you type, in real time, from 16 kHz audio: a wake word, a command, a product or contact name, a word in the middle of a sentence. No model to train, no recordings to collect. It also says when someone is speaking.

| | |
|---|---|
| Size | 0.55 MB shared by every language, on top of [Cue](/docs/models/cue/)'s 1.3 MB whose first layers it shares, plus 0.34 MB per language (4-bit and int8 weights) |
| Languages | French, English, Spanish, Italian, Portuguese, Catalan, Romanian, German, Dutch, Polish, Swedish |
| Input | 16 kHz mono, 480 samples (30 ms) per step |
| Output | phoneme log-probabilities, 90 ms late; probability of speech, 30 ms late |
| License | Apache-2.0 |

## How a word is found

Spot hears phonemes, not words. To listen for a word, the SDK:

1. turns the text into its likely pronunciations with [Lex](/docs/models/lex/) (`Spot.compile`);
2. searches those phoneme sequences in what Spot hears, continuously;
3. fires when the score of a pronunciation crosses the word's threshold.

```ts
const word = await Spot.compile('Camille', { lang: 'fr' })
word.toJSON() // text, languages, pronunciations with their probabilities, thresholds
```

A compiled word is plain JSON: store it, ship it with your app, compile it on a server-side build step if you like. Pass the word, its JSON or the JSON string to any API that takes `words`. You can also skip Lex and write the phonemes yourself, between slashes.

`lang` takes one language or several (`['fr', 'en']`) for a name said in more than one language.

Spot comes in two parts: a bottom shared by every language, which hears the sounds and the speech, and a small top per language, which names the phonemes. The bottom runs once; each pronunciation is searched in its own language's top, and only the tops of the words' languages run. The SDK downloads the bottom and those tops with the first word.

## Thresholds

Every word has two thresholds, one for anywhere in speech and a lower one for after a pause. Where they come from:

- **Compiled** (`Spot.compile`): a default per language, set from typed words on the published Spot. Good enough to try any word right away.
- **Enrolled** (`Spot.enroll`): the user says the word three times, and the thresholds are set from these takes and from what is heard between them. The word is then tuned to their voice and their microphone.

```ts
const enrollment = Spot.enroll('Camille', { lang: 'fr' })
enrollment.on('take', (take) => showTake(take))
const { word, voiceprint } = await enrollment.done
```

Enrolling also gives a voiceprint of the user, ready for a wake listener's `voiceprint`. See [Wake words](/docs/guides/wake-words/).

## Where a word counts

The `context` option decides where in speech a word may fire:

| `context` | Fires on |
|---|---|
| `'pause'` | the word said after a pause (300 ms without speech). Far fewer false alarms: "so, Camille, let's go" does not wake it. |
| `'anywhere'` | the word anywhere, including mid-sentence. |
| `'both'` | either, each with its own threshold. |

Each `wake` event says which one fired (`context: 'pause'` or `'anywhere'`), with its `score`, the `threshold` it crossed, and `start` and `end` in seconds.

## Using Spot from the SDK

| API | Spot reads | Default `context` |
|---|---|---|
| [`createWakeListener({ words })`](/docs/start/wake-word/) | the raw microphone | `'pause'` |
| [`createAgentInput({ wake: { words } })`](/docs/start/agent/#a-wake-word-in-front-of-the-agent-wake) | the raw microphone, beside Focus | `'pause'` |
| `input.spot(words)` on a call or agent input | Focus's output, in the same worker | `'anywhere'` |
| [`createAligner({ text, lang })`](/docs/guides/alignment/) | the raw microphone | a whole text, in its order |
| `Alkove.process(file, { spot: { words } })` | Focus's output with `focus`, the raw audio without | `'anywhere'` |

A wake listener runs Spot alone, the lightest way to listen all day. With a `voiceprint`, a detection counts only if [Timbre](/docs/models/timbre/) recognizes the user's voice in the word.

On a call or agent input, `input.spot()` reads the cleaned audio: no second microphone, no second Focus, and with a print the other voices are already gone. A word enrolled on the raw microphone keeps thresholds measured there; to listen behind Focus, enroll it on the input with `input.enrollWord()`.

## Commands and languages

The same frames decode [voice commands](/docs/guides/commands/): the phrases an app lists, read by Lex, against a whole utterance once it ends. With two languages or more loaded, a language head on the shared bottom (`alkove-spot-1-lang.alk`, 264 KB) tells each utterance's language among them; it reads the bottom's frame and the speech head only, so no other top runs for it. On FLEURS, the 11 languages loaded, it gives the right one for 99.2 % of whole sentences and 91.2 % of utterances after 3 s of speech ([languages](/docs/guides/languages/#how-well)).

## A text aligned

The same log-probabilities follow a whole text read by Lex: the word being said and each word's start and end, [live or in a file](/docs/guides/alignment/). On ten readers per language, three minutes each, the live aligner tells a word about 0.3 s after it starts, and gives 99.9 % of the words in English and 98.4 % in French ([`bench/results/spot.json`](https://github.com/alkove-ai/alkove/blob/main/bench/results/spot.json), `text-alignment`).

## Performance

| | |
|---|---|
| Native, 1 thread, Galaxy Z Fold8 (Android 17), Cue's `speech` plan, the bottom and one top | 4.1 ms per second of audio (4.6 ms with the top never cut) |
| Native, 1 thread, Apple M1 Max (macOS), Cue's `speech` plan, the bottom and one top | 5.9 ms per second of audio (7.0 ms with the top never cut) |
| ESP32-S3 (240 MHz, octal PSRAM), one language | 16.3 ms per 30 ms step: 0.54x real time (`alkove-spot-mcu`'s own single-file build, 2.05 MB) |

In the SDK, the tops only run while the speech head hears someone, and for half a second after: in silence and in noise without speech, only the bottom runs.

On the ESP32-S3, the [ESPHome component](https://github.com/alkove-ai/alkove/tree/main/integrations/esphome) runs one language per device, in any of the 11: the language's Spot in one file, the same weights as the files above, its outputs the same as the reference's to the bit. Recall on the chip: 84.3 % at 1 false alarm per hour on average over 9 languages, against 84.7 % in the SDK (from 1.9 points under to 1.1 above depending on the language; [`bench/results/spot.json`](https://github.com/alkove-ai/alkove/blob/main/bench/results/spot.json), `typed-words-esp32`).

## Benchmarks

Recall of typed words at 1 and 0.5 false alarm per hour. 37 to 43 words per language, each phonetized by alkove-lex-1 alone (its first pronunciation, plus the variants it gives at least 15 %) and searched in its language's top. For each word, the threshold is set for the target false-alarm rate on half of the speakers, and recall is measured on the other half. False alarms are counted on all the speech that does not contain the word.

| Recall | fr | en | es | it | ca | pt | de | nl | pl | mean |
|---|---|---|---|---|---|---|---|---|---|---|
| at 1 false alarm / hour | 91.1 | 75.7 | 73.7 | 87.6 | 93.8 | 86.6 | 79.3 | 81.6 | 92.9 | **84.7 %** |
| at 0.5 false alarm / hour | 88.2 | 70.8 | 66.3 | 84.8 | 91.2 | 75.3 | 74.5 | 70.3 | 90.1 | **79.0 %** |
| behind alkove-focus-1, at 1 / hour | 91.8 | 75.8 | 73.7 | 89.6 | 93.8 | 86.1 | 78.0 | 81.2 | 91.3 | **84.6 %** |
| behind alkove-focus-1, at 0.5 / hour | 88.7 | 71.6 | 65.7 | 84.7 | 90.3 | 76.0 | 72.3 | 68.6 | 90.1 | **78.7 %** |
| alkove-spot-1-preview, at 1 / hour | 89.9 | 66.9 | 69.9 | 78.8 | 91.3 | 85.3 | | | | |
| alkove-spot-1-preview, at 0.5 / hour | 85.3 | 62.2 | 61.9 | 74.0 | 86.8 | 72.2 | | | | |

Behind alkove-focus-1 (each clip through Focus as the SDK runs it, without a print; the thresholds set on its output the same way), recall stays at the raw microphone's level: 84.6 % against 84.7 at 1 false alarm per hour, 78.7 against 79.0 at 0.5. On the 6 languages the preview was benched in, the mean goes from 80.4 to 84.8 % at 1 false alarm per hour, and from 73.7 to 79.4 % at 0.5.

Only after a pause (the word said after 300 ms without speech), at 1 false alarm per hour: **89.5 %**, at 0.5: 86.2 % (mean of the 9 languages). The preview through the same bench, on the same words, pronunciations and clips of its 6 languages: 83.7 and 79.2 %, against 88.3 and 84.9 % for alkove-spot-1.

French, English, Spanish and Italian on MOCKS (CC BY 4.0 / MPL 2.0); Catalan, Portuguese, German, Dutch and Polish on the Common Voice test sets (CC0). Romanian and Swedish are supported, but their Common Voice test sets are too short to set a threshold at these false-alarm rates, so they are left out of the table.

## Limitations

- 16 kHz only; the 11 languages above.
- As with any keyword spotter, short words false-alarm more than long ones.
- Recall is lowest in Spanish and English.
- A word is searched in its language's top: a word typed in one language and said with another language's sounds is found less well. Give both languages for such a word.

Out of scope: transcription (Spot finds the words it is given, it does not write down what was said), languages outside the 11 above, and triggering anything safety-critical or irreversible on a single detection: false alarms happen, at the rate you choose.

## Running it without the SDK

The model is `.alk` files for the [Alkove engine](https://github.com/alkove-ai/alkove/tree/main/crates/engine) (Rust, Apache-2.0), natively or in WebAssembly; [its format](https://github.com/alkove-ai/alkove/blob/main/crates/engine/FORMAT.md) is documented. Spot starts from the `speech` plan of `alkove-cue-1.alk`, the layers it shares with Cue; `alkove-spot-1.alk` is the bottom on that plan's frame, `alkove-spot-1-<lang>.alk` a language's top. Per 480 samples: one call of Cue's `speech` plan, one of the bottom on its frame, then one of each top on the bottom's frame:

| Cue's `speech` plan | Type | |
|---|---|---|
| `audio` (in) | float32 `[1, 480]` | 16 kHz mono, -1 to 1 |
| `frame` (out) | float32 `[1, 1, 192]` | for the bottom |
| `speech` (out) | float32 `[1, 1]` | probability of speech, 1 step (30 ms) late |

| Bottom | Type | |
|---|---|---|
| `frame` (in) | float32 `[1, 1, 192]` | Cue's frame |
| `h` (out) | float32 `[1, 1, 192]` | the frame the tops read, 2 steps (60 ms) after the audio |

| Top | Type | |
|---|---|---|
| `h` (in) | float32 `[1, 1, 192]` | the bottom's frame |
| `logp` (out) | float32 `[1, 1, 66]` | log-probabilities of the CTC blank and the 65 phonemes, 1 step after its frame (3 steps, 90 ms, after the audio) |

The engine keeps each session's state from one call to the next; it starts at zeros. Each top carries its language as the named data `lang`. The model gives phoneme probabilities; the search for a word and its thresholds are in the SDK.
