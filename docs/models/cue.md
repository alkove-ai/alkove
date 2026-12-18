---
title: Cue
description: alkove-cue-1, voice activity detection every 30 ms and the end of the user's turn, made to run behind Focus.
sidebar:
  order: 2
---

```ts
import { createAgentInput } from 'alkove'

const input = await createAgentInput()
input.on('speechstart', ({ start }) => agent.userStarted(start))
input.on('speechend', ({ start, end }) => agent.userStopped(end))
```

**alkove-cue-1** detects speech: every 30 ms, the probability that someone is speaking, from 16 kHz audio. A second head on the same layers hears the end of a turn: the probability that the user has finished, and that they stopped on a hesitation. It is small, runs in real time, and is made to run behind [Focus](/docs/models/focus/), so the voices and the noise Focus removed do not open it.

| | |
|---|---|
| Size | 1.3 MB (int8 weights) |
| Input | 16 kHz mono, 480 samples (30 ms) per step |
| Output | probability of speech; of the turn's end; of a hesitation; one step (30 ms) late |
| License | Apache-2.0 |

## Using Cue from the SDK

Cue runs behind Focus in every [call](/docs/start/call/) and [agent](/docs/start/agent/) input. You never call it directly; you get its decisions as events:

| Event | When |
|---|---|
| `speechstart` | Speech is confirmed. `start` is when it began, in seconds. |
| `speechend` | Speech has stopped. `start` and `end` in seconds. |
| `turn` | An agent input, every 0.1 s of a pause: `probability` that the turn ends here, `hesitation` that it ends on a hesitation. |
| `turnend` | An agent input: the user's turn is over. `start`, `end`, `probability`, `hesitation`, `at`. |
| `interruptstart` | An agent input that knows when the agent talks (`farEnd` or `farEndActive()`): speech starts while the agent talks. `start`. |
| `interrupt` | That speech spans 0.7 s, short gaps included: a real interruption, stop the agent. `start`, `at`. |
| `interruptcancel` | It stopped before: a "mm" or a "yeah", the agent goes on. `start`, `end`. See [When the user cuts in](/docs/start/agent/#when-the-user-cuts-in-interrupt). |

What the recipes do with it:

- **A call** (`createCallInput`): the outgoing audio is gated between sentences. The gate opens as soon as speech starts (with 100 ms of look-ahead, so the first syllable is not cut) and closes after it ends.
- **A voice agent** (`createAgentInput`): `audio` stays continuous, nothing is cut; `utterance` delivers each sentence as one segment, with 300 ms of pre-roll.

Times are measured on the input audio: the delay of Focus and Cue is already taken off.

### Tuning the decision

The default decision: speech starts when the probability reaches 0.7 and holds for 0.2 s, and ends once it has stayed under 0.4 for 0.6 s. The inputs run with it; when an agent answers is the end of turn head's call, set with `turn` (see [When the user is done](/docs/start/agent/#when-the-user-is-done-turnend)). On a file, `cue` takes other values:

```ts
const { speech } = await Alkove.process(file, { cue: { stopSecs: 0.8 } }) // join phrases split by short pauses
```

| Field | Default | Meaning |
|---|---|---|
| `confidence` | 0.7 | probability that opens speech |
| `exitConfidence` | 0.4 | probability under which speech may end |
| `startSecs` | 0.2 | how long speech must last to be confirmed |
| `stopSecs` | 0.6 | how long it must stay under `exitConfidence` to end |

These defaults are tuned behind Focus. Lower `stopSecs` to split on shorter pauses, raise it to join them.

### Files

`Alkove.process()` and `Alkove.stream()` give the speech segments of a file:

```ts
import { Alkove } from 'alkove'

const { speech } = await Alkove.process(file, { focus: true, cue: { stopSecs: 0.4 } })
// [{ start: 1.52, end: 4.22 }, …]
```

With `focus`, Cue runs on the cleaned audio, as in a live input. With `cue` alone, it runs on the raw audio. See [Files and streams](/docs/start/files/).

## Whispers alone

```ts
import { createWhisperListener } from 'alkove'

const whispers = await createWhisperListener()
whispers.on('whisperstart', ({ start }) => showWhisper(start))
whispers.on('whisperend', ({ start, end }) => hideWhisper(start, end))
```

For an app that only needs to know when someone whispers: no Focus, no Timbre, the 1.3 MB of Cue's file and nothing else. `whisperstart` comes once a whisper has lasted half a second, or longer when it is faint; its `start` is the whisper's first sound, so it is in the past. `whisperend` comes when it stops or when a voice takes over, with both times. A pause in a whisper ends it, as a pause ends a phrase; the next words are another one. A low voice is not a whisper and gives nothing; once in a while a breath or a noise passes for one. All times are in seconds on the listener's clock, and each event has `at`, when it was told.

It has the status and the diagnostics of the other inputs, and closes with `dispose()`. In React, `useWhisperListener({ on: { whisperstart, whisperend } })`. On the web only for now. A call or an agent input does not need it: [whispers pass through them](/docs/models/focus/#whispers) by themselves.

## Cue or Spot

[Spot](/docs/models/spot/) gives a speech probability too. A wake listener uses Spot's to know when a word comes after a pause, so it needs no Cue. Cue is for when you need speech detection without keyword spotting, behind Focus.

## Performance

| | |
|---|---|
| Native, 1 thread, Galaxy Z Fold8 (Android 17) | 2.4 ms per second of audio (the three plans) |
| Native, 1 thread, Apple M1 Max (macOS) | 3.3 ms per second of audio (the three plans) |

## Benchmarks

192 streams of one minute: in each one, a voice from the Common Voice French or English test sets, between -45 and -25 dBFS, speaks over noise or music, and another voice speaks alone in 40 % of the gaps. Measured on the 96 streams not used to tune the decisions. Cue uses the default decision above; Silero VAD v6 (MIT) uses 0.65 / 0.5, on the same streams.

| | Cue | Silero VAD v6 |
|---|---|---|
| Behind alkove-focus-1 with a print: missed speech | 7.75 % | 8.0 % |
| false starts (96 min) | 10 | 5 |
| open during the speaker's silences | 4.5 % | 4.1 % |
| Behind alkove-focus-1 without a print: missed speech | 8.24 % | 8.82 % |
| false starts (96 min) | 7 | 5 |
| Raw microphone: missed speech | 6.95 % | 7.21 % |
| false starts (96 min) | 15 | 17 |
| open during the speaker's silences | 7.4 % | 7.3 % |

Speech onset: 10 ms after Silero behind Focus with a print, the same without.

Noise, music or TV voices alone behind alkove-focus-1 with a print (80 clips of 30 s each): no false start on noise for any. On music alone behind Focus, Cue makes 0.4 false starts a minute, as Silero does. On TV voices, Cue 2.0 per minute and open 12 % of the time, Silero 2.3 and 15 %.

Speech from the Common Voice test sets (CC0); noise, music and TV voices from MUSAN (CC BY 4.0).

## End of turn

The agent input reads the end of turn head every 0.1 s of each pause and gives `turnend` once per turn ([When the user is done](/docs/start/agent/#when-the-user-is-done-turnend)). For the turn, the user's phrase stays open until the speech probability falls under 0.1, and the pause starts again on any step over 0.5: a quiet syllable does not end the turn early. The head also reads `farEndActive()`, whether the agent is talking. On LiveKit's eot-bench, real user turns to voice agents in English, French, Spanish, Italian, Portuguese, German and Dutch (CC BY 4.0), scored by its own harness, mean of the 7 languages:

| | Pauses wrongly ended at 300 ms | at 600 ms | Latency at 10 % wrongly ended |
|---|---|---|---|
| Cue | 31.5 % | 11.0 % | 635 ms |
| Smart Turn v3.2 (BSD-2-Clause), read every 0.1 s | 35.3 % | 13.2 % | 687 ms |
| LiveKit turn detector v1-mini | 29.2 % | 12.0 % | 661 ms |
| LiveKit turn detector v1 (LiveKit Cloud) | 14.2 % | 6.0 % | 400 ms |
| Silence alone | 55.6 % | 20.2 % | 871 ms |

The same turns through the SDK's chain, alkove-focus-1 then Cue, as an agent input decides them; a turn is cut off when the user still had words to say:

| | Turns cut off | Median latency | 90th percentile |
|---|---|---|---|
| Cue, defaults | 19.2 % | 603 ms | 1488 ms |
| Silence alone, 0.7 s | 24.2 % | 835 ms | 1050 ms |
| Cue, threshold 0.4 | 37.9 % | 305 ms | 1032 ms |
| Smart Turn v3.2 as Pipecat runs it | 41.3 % | 343 ms | 2860 ms |

Between 24 and 37 % of turns cut off, Cue answers about 300 ms sooner than a silence alone at the same share, and waits longer when it is unsure; against Smart Turn as Pipecat runs it (read once 0.2 s into each pause, else 3 s of silence), Cue at threshold 0.4 is ahead on all three. The head hears the voice, not the words.

## Limitations

- 16 kHz only.
- It reacts to any voice: behind Focus with a print, the other voices are already gone, and `onlyMyVoice` tells only the phrases in the print's voice.

Out of scope: telling who is speaking (use Focus with a print first), the end of a turn from the meaning of the words (the end of turn head hears the voice, not the words), and detecting sounds other than speech.

## Running it without the SDK

The model is an `.alk` file for the [Alkove engine](https://github.com/alkove-ai/alkove/tree/main/crates/engine) (Rust, Apache-2.0), natively or in WebAssembly; [its format](https://github.com/alkove-ai/alkove/blob/main/crates/engine/FORMAT.md) is documented. Three plans, one call each per 480 samples: `speech` turns the audio into a frame, `vad` and `turn` read it.

| Plan | Name | Type | |
|---|---|---|---|
| `speech` | `audio` (in) | float32 `[1, 480]` | 16 kHz mono, -1 to 1 |
| `speech` | `frame` (out) | float32 `[1, 1, 192]` | for the two plans below |
| `vad` | `speech` (out) | float32 `[1, 1]` | probability of speech, one step late |
| `turn` | `far_end` (in) | float32 `[1, 1]` | 1 while the agent speaks, else 0 |
| `turn` | `turn` (out) | float32 `[1, 1]` | probability that the turn ends here, one step late; read it in pauses |
| `turn` | `hesitation` (out) | float32 `[1, 1]` | probability that it ends on a hesitation, one step late |

The engine keeps each plan's state from one call to the next; it starts at zeros. The SDK sets the `turn` plan's state back to zero at each turn's end, and feeds `far_end` from `farEndActive()`, 0 without it.
