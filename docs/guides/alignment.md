---
title: Text alignment
description: Give a text and the voice that reads it, live or in a file; each word comes back with when it was said.
sidebar:
  order: 5.7
---

```ts
import { createAligner } from 'alkove'

const text = 'Once upon a time, there was a king who loved maps.'
const aligner = await createAligner({ text, lang: 'en' })
aligner.on('reading', ({ index, text }) => highlight(index)) // the word being said
aligner.on('word', ({ index, text, start, end }) => save(index, start, end)) // once it was said
```

The app gives the text; the aligner says which word of it is being read, then when each one was said. It is not transcription: nothing is written down, and speech that is not in the text gives nothing. Use it for a teleprompter, subtitles on a known script, a reading exercise, or to time a recording against its transcript.

No model is added. [Lex](/docs/models/lex/) reads the text once, then [Spot](/docs/models/spot/) hears the sounds and an alignment follows them in the text, on the device, in the [11 languages](/docs/guides/languages/).

## The words

Two events, each once per word read:

- `reading`, `{ index, text }`: the word being said, as soon as its first sounds are heard. This is the one to show. It stays where it is when the reader stops, and nothing is guessed ahead: it moves only on sounds of the text.
- `word`, an [`AlignedWord`](/docs/reference/interfaces/alignedword/): the word once it was said, with its times. This is the one to keep.

| Field | Meaning |
|---|---|
| `index` | the word's place in the text: the text split on spaces, from 0 |
| `text` | the word as the text writes it, punctuation included |
| `start`, `end` | when it was said, in seconds on the aligner's clock |

`text.split(/\s+/)` gives the same indexes, so a page that wraps each word in a `<span>` lights up number `index`. A dash or a lone punctuation mark counts in the indexes and gets no event. The page decides the rest: colors, scrolling, what to do with the words already read.

Numbers, times, units and common abbreviations are read as people say them ("42", "10:30", "Dr."); pieces said as one, such as "3 kg", share their times. What the text writes and nobody says that way, an acronym or an unusual symbol, is better written out.

## Live

`reading` comes about 0.3 s after the word starts, `word` about a quarter of a second after it ends. The reader does not have to be perfect:

- A stop leaves everything in place: a silence or a noise is no word.
- Something else said, to someone or on the phone, is not followed. Breaking off in the middle of a sentence may still light the next word when it starts with the same sound.
- Reading on after a stop, skipping or repeating a passage, starting again from the top, opening the microphone once the reading has begun: several sounds of the text in a row are asked for, more of them the further the place is, so that a word that only sounds the same moves nothing. The new place is usually found in about a second.
- A missed word is left out: `index` may jump. Light up everything before the last word given if the page should not show holes.

`aligner.setText(text)` gives the next page, or the same one from its beginning, and `setText(text, { lang })` one in another language. An aligner has the status, the modes and the diagnostics of the other inputs, and closes with `dispose()`. In React, `useAligner({ text, lang, on: { reading, word } })` takes another `text` without opening the microphone again.

## A file

```ts
const words = await Alkove.align(file, { text, lang: 'en' })
// [{ index: 0, text: 'Once', start: 0.42, end: 0.71 }, …]
```

The whole recording is read before the answer, so every word gets its times, including the ones the live aligner would leave out. The text must be what is said, in its order, without skips: a missing paragraph shifts the words around it. `onProgress` and `signal` work as in [`Alkove.process`](/docs/start/files/).

## How well

Ten readers per language, up to three minutes each in a row, microphone audio as it was recorded:

| | English | French |
|---|---|---|
| `reading` after the word starts, median | 0.29 s | 0.34 s |
| `word` after the word ends, median | 0.24 s | 0.26 s |
| words given live | 99.9 % | 98.4 % |
| words given at the wrong place | 0 % | 0.9 % |
| start within 100 ms of the reference | 99.2 % | 81.6 % |
| words given live in noise at 5 dB | 94.1 % | 93.3 % |
| words given live in music at 5 dB | 88.1 % | 83.1 % |
| back on the text after a skip or a return, median | 0.3 to 0.9 s | 0.8 to 1.4 s |
| words given per minute when another text is read | 2.1 | 0.7 |

The references are not equal: in English, the word times come from a forced aligner; in French, from Whisper, which often starts a word in the silence before it. Datasets and protocol: [`bench/results/spot.json`](https://github.com/alkove-ai/alkove/blob/main/bench/results/spot.json), `text-alignment`. The nine other languages run the same way and are not measured.

## Other platforms

```python
import alkove

models = alkove.Models.load(["spot", "lex"], langs=["en"])
words = alkove.align(models, pcm, text, "en")  # a recording

aligner = alkove.Aligner(models, text, "en")  # or as the audio comes
for w in aligner.push(chunk):
    print(w.index, w.text, w.start, w.end)
aligner.reading  # the word being said: Reading(index, text)
```

- Android: `AlignInput.start(context, AlignOptions(text, lang))` on the microphone, with a `reading` and a `words` flow; `align(models, pcm, text, lang)` on a recording, `Aligner(models, text, lang)`, its `push(pcm)` and its `reading`, on audio of your own.
- iOS and macOS: `AlignInput.start(AlignOptions(text:lang:))`, with a `reading` and a `words` stream; `align(models:pcm:text:lang:)` and `Aligner(models:text:lang:)`, its `push(_:)` and its `reading`.
- React Native: `useAligner({ text, lang, on: { reading, word } })`.
- Flutter: `AlignInput.start(text, lang: 'en')`, with a `reading` and a `words` stream.
- Node: `Alkove.align({ pcm, rate }, { text, lang })`.

## Limits

- Speech, not singing: held notes are not followed.
- One reader at a time. Two voices reading together, or an answer given over the text, confuse it.
- A sentence written several times in the text is followed at the place nearest to the reader.
- In loud noise or music, more words are left out, and the aligner takes longer to find the reader again after a stop.
