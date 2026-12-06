---
title: Lex
description: alkove-lex-1, grapheme to phoneme in 11 languages, the likely pronunciations of any written word with their probabilities.
sidebar:
  order: 4
---

```ts
import { Lex } from 'alkove'

const lex = await Lex.create({ langs: ['fr'] })
await lex.phonemize('Camille', 'fr')
// [{ ipa, p }, …] up to 3 pronunciations, the likeliest first
```

**alkove-lex-1** turns a written word into its most likely pronunciations, with their probabilities, in the phoneme set of [Spot](/docs/models/spot/). Names, brands and invented words included. It is what lets Spot listen for any word you type.

| | |
|---|---|
| Size | 0.37 to 1.5 MB per language (4-bit weights) |
| Languages | French, English, Spanish, Portuguese, Italian, Catalan, Romanian, German, Dutch, Polish, Swedish |
| Input | a word of up to 33 characters, and its language |
| Output | up to 3 pronunciations, in Spot's 65 phonemes, each with its probability |
| License | Apache-2.0 |

## Using Lex from the SDK

Most apps never call Lex directly: `Spot.compile()` and `Spot.enroll()` run it for you when you give them text.

```ts
import { Spot } from 'alkove'

const word = await Spot.compile('Hey Nova', { lang: 'en' }) // Lex runs here
```

Call it yourself to show users how a word will be heard, before they pick it as a wake word, or to check two words do not sound alike:

```ts
import { Lex } from 'alkove'

const lex = await Lex.create()
const [best] = await lex.phonemize('Nova', 'en')
const options = await lex.phonemize(['Nova', 'Noah'], 'en') // one list per text

Lex.distance(options[0][0].ipa, options[1][0].ipa) // 0 = same sound, 1 = nothing in common
Lex.langs // ['fr', 'en', 'es', 'pt', 'it', 'ca', 'ro', 'de', 'nl', 'pl', 'sv']
Lex.inventory // the 65 phonemes, in IPA
```

| API | What it gives |
|---|---|
| `Lex.create({ langs })` | a Lex instance in the background worker, with the models of `langs` downloaded and loaded ahead; any other language's comes with its first `phonemize` |
| `lex.phonemize(text, lang)` | the pronunciations of `text`, `{ ipa, p }`, likeliest first. A phrase works too: each word's pronunciations are combined, the 3 likeliest kept. |
| `lex.phonemize(texts, lang)` | the same for several texts, one list each |
| `Lex.distance(a, b)` | how different two pronunciations sound, from 0 (same) to 1; phonemes that are easily confused count half |
| `Lex.langs` | the supported languages |
| `Lex.inventory` | Spot's phonemes, in IPA |

An unsupported language rejects with an `AlkoveError`.

### Writing the phonemes yourself

If Lex gets a name wrong, write the pronunciation between slashes, in IPA from `Lex.inventory`. Lex is then not used at all:

```ts
const word = await Spot.compile('/kamij/', { lang: 'fr' })
```

Phonemes outside the inventory are refused.

### Text that Lex reads poorly

Before Lex, the text is put as it is said, in the word's language: numbers (cardinals, decimals, negatives, the ordinals written with their mark), times, percentages, currencies (€, $, £), common units (km, kg, °C, km/h…) and common abbreviations (« M. », « Dr. », « Sr. »…). « 14h30 » is read « quatorze heures trente », « 2 h » « deux heures ».

When it compiles a word, the SDK warns about text that will not be read the way you expect. The warnings are on `word.warnings`:

| Code | Why |
|---|---|
| `text.digits` | Digits left after that are not read: write them in letters. |
| `text.acronym` | Acronyms are read as words: write them as they sound. |
| `text.abbreviation` | Abbreviations the SDK does not know are read as written. |
| `word.too-short` | Short words give more false alarms in Spot. |

## Performance

| | |
|---|---|
| Native, 1 thread, Galaxy Z Fold8 (Android 17) | about 0.9 ms per word, the search whole |
| Native, 1 thread, Apple M1 Max (macOS) | about 1.1 ms per word, the search whole |

Lex runs in the background worker, never on the audio path.

## Benchmarks

The first pronunciation against the dictionary, on held-out words of each language (never seen in training), the model alone, without the SDK's exception list:

| | fr | en | es | pt | it | ca | ro | de | nl | pl | sv | mean |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| first pronunciation right | 87.1 | 75.1 | 97.3 | 82.4 | 92.7 | 94.0 | 93.9 | 85.5 | 88.7 | 98.4 | 83.5 | **89.0 %** |
| held-out words | 2,112 | 2,296 | 2,850 | 2,646 | 1,745 | 955 | 425 | 2,786 | 943 | 3,171 | 1,082 | 21,011 |

English is measured on American and British English, Spanish on Spain's and Latin America's, Portuguese on Brazil's and Portugal's.

## Limitations

- Words of up to 33 characters, longer ones cut in two where both halves are likeliest; the 11 languages above.
- English is read as American English, Spanish as Spain's, Portuguese as Brazil's.
- Loanwords and names follow the rules of the chosen language. For a name said in two languages, compile it with both: `Spot.compile('Nova', { lang: ['fr', 'en'] })`.

Out of scope: phonetizing whole sentences for speech synthesis (it works word by word, up to 33 characters), languages outside the 11 above, and phoneme sets other than Spot's 65 phonemes.

## Running it without the SDK

Each language is an `.alk` file for the [Alkove engine](https://github.com/alkove-ai/alkove/tree/main/crates/engine) (Rust, Apache-2.0), natively or in WebAssembly; [its format](https://github.com/alkove-ai/alkove/blob/main/crates/engine/FORMAT.md) is documented. It holds two plans over the same weights, and the language's data as named entries: its regions, a list of exceptions per region, the dictionary's words with a hyphen or an apostrophe, and noun genders for numbers said in words. The `encoder` plan reads the word once. Then the `decoder` plan gives, one call per position, the probabilities of the next phoneme for each of 3 beams, and keeps each beam's keys and values in its state. You run a beam search around it. Whole numbers are held as floats.

| Encoder | Type | |
|---|---|---|
| `word` (in) | float32 `[1, 33]` | the word's Unicode code points after NFC and lowercase, zeros after |
| `token` (in) | float32 `[1]` | the region: its index in the file's `regions` |
| `caps` (in) | float32 `[1]` | 1 when the word was typed in capitals (an acronym), else 0 |
| `cross` (out) | float32 `[3, 34, 256]` | for each decoder layer, the keys then the values over the word |
| `pad` (out) | float32 `[34]` | 1 where there is no letter |

| Decoder | Type | |
|---|---|---|
| `token` (in) | float32 `[3]` | each beam's phoneme at `pos`: `bos` at 0 |
| `parent` (in) | float32 `[3]` | the row of the previous call each beam goes on from: zeros at 0 |
| `pos` (in) | float32 `[1]` | the position, from 0 |
| `cross`, `pad` (in) | | the encoder's outputs, the same for the whole word |
| `logp` (out) | float32 `[3, 68]` | log-probabilities of the phoneme after `pos`, for each beam (0 padding, 1 to 65 phonemes, 66 `bos`, 67 `eos`) |

Clear the decoder's state before each word. The [model card](https://huggingface.co/alkove-ai/alkove-lex-1) gives the beam search step by step. The SDK runs it, with the exceptions first, and combines the words of a phrase with the sounds that change across words (French liaison, Spanish and Catalan assimilations, Dutch and Polish voicing).
