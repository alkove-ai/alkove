<p align="center">
  <a href="https://alkove.ai">
    <img alt="Alkove" src=".github/assets/alkove.png" width="164" height="46">
  </a>
</p>

<h3 align="center">On-device voice models and SDK</h3>

<p align="center">
  Voice isolation, wake words, voice activity and voiceprints, on the device.<br>
  In the browser, in Python, on Android and on iOS. No server, no key, no telemetry.
</p>

<p align="center">
  <a href="https://www.npmjs.com/package/alkove"><img alt="npm" src="https://img.shields.io/npm/v/alkove.svg?color=e0702c&label=npm&cacheSeconds=3600"></a>
  <a href="https://pypi.org/project/alkove/"><img alt="PyPI" src="https://img.shields.io/pypi/v/alkove.svg?color=e0702c&label=pypi&cacheSeconds=3600"></a>
  <a href="https://alkove.ai/docs/start/android/"><img alt="Android" src="https://img.shields.io/badge/android-v0.6.3-e0702c"></a>
  <a href="https://alkove.ai/docs/start/ios/"><img alt="iOS" src="https://img.shields.io/badge/ios-v0.6.3-e0702c"></a>
  <a href="./LICENSE"><img alt="Apache-2.0, code and weights" src="https://img.shields.io/badge/code%20%2B%20weights-Apache--2.0-13254a"></a>
  <a href="https://huggingface.co/alkove-ai"><img alt="Models on Hugging Face" src="https://img.shields.io/badge/models-Hugging%20Face-13254a"></a>
</p>

<p align="center">
  <a href="https://alkove.ai/#demo"><b>Try it on your voice</b></a> ·
  <a href="https://alkove.ai/docs/">Docs</a> ·
  <a href="https://alkove.ai/docs/start/android/">Android</a> ·
  <a href="https://alkove.ai/docs/start/ios/">iOS</a> ·
  <a href="https://alkove.ai/docs/start/react-native/">React Native</a> ·
  <a href="https://alkove.ai/docs/start/flutter/">Flutter</a> ·
  <a href="./integrations/livekit">LiveKit Agents</a> ·
  <a href="./integrations/pipecat">Pipecat</a> ·
  <a href="./integrations/esphome">Home Assistant</a>
</p>

<br>

<a href="https://alkove.ai/#demo">
  <img alt="A living room: the assistant takes a typed name, ignores the TV and a guest, hears its user four metres away, waits through a pause, stops only when its user interrupts, all on the device" src=".github/assets/alkove.avif" width="800">
</a>

<p align="center"><sub>The five models on one scene: a typed wake word, your voice only, your turns only. <a href="https://alkove.ai/#demo">Try it on your voice</a>.</sub></p>

## Why Alkove

- **The other voices stay out.** On meetings recorded on headset microphones (AMI), words from other people reaching the transcript drop from 17 per minute to 2.3. Denoisers let 19 or more through.
- **Far voices stay out without a voiceprint.** With `near`, a colleague across the room or a video on another device opens no turn: it goes by loudness against the user's own voice, nothing biometric.
- **A whisper can get through.** A whisper has no voice in it, and to Focus it is noise: with `whispers` on, once one has lasted half a second, the SDK lets the microphone pass until the user speaks aloud again. [How it works](https://alkove.ai/docs/models/focus/#whispers).
- **Any word is a wake word.** Type it in one of 11 languages: no training, no recording session. 85 % recall at one false alarm per hour.
- **A text followed as it is read.** Give a script: the word being read comes about 0.3 s after it starts, then each word with when it was said, on the microphone or in a file, in the same 11 languages. [The guide](https://alkove.ai/docs/guides/alignment/).
- **Answers sooner.** At the same share of turns cut off, Cue ends a turn about 290 ms sooner than a silence timeout.
- **Small enough for a phone.** Five models in 6.8 MB together with one language, Focus at 2.3 MB, an engine of 270 KB (brotli).
- **Open.** Code and weights under Apache-2.0, the engine is Alkove's own, in Rust. Every number above comes with its datasets and protocol in [`bench/`](./bench).

## Quick start

### In the browser

```sh
npm install alkove
```

```ts
import { createCallInput } from 'alkove'

const input = await createCallInput()
pc.addTrack(input.track) // only the user's voice goes out
```

```ts
import { createWakeListener, Spot } from 'alkove'

const word = await Spot.compile('Hey Nova', { lang: 'en' })
const wake = await createWakeListener({ words: [word] })
wake.on('wake', ({ audio }) => startListening(audio))
```

Voice agents, files, Node and the primitives: [the `alkove` package](./packages/alkove). With React, `useAgentInput`, `useCallInput` and `useWakeListener` from `alkove/react`: [the React guide](https://alkove.ai/docs/guides/react/).

### On Android

```kotlin
// settings.gradle.kts: repositories { maven("https://maven.alkove.ai") }
implementation("ai.alkove:alkove:0.6.3")
```

```kotlin
val input = AgentInput.start(context, AgentOptions(output = Output(Format.S16, rate = 24000))) { chunk ->
    socket.send(chunk) // only the user's voice goes out
}
```

Wake words, files, a LiveKit room (`ai.alkove:alkove-livekit`): [the Android quick start](https://alkove.ai/docs/start/android/).

### On iOS and macOS

```swift
.package(url: "https://github.com/alkove-ai/alkove.git", from: "0.6.3")
```

```swift
let input = try await AgentInput.start(AgentOptions(output: Output(format: .s16, rate: 24000))) { chunk in
    socket.send(chunk) // only the user's voice goes out
}
```

Wake words, files, a LiveKit room (`alkove-livekit-swift`): [the iOS quick start](https://alkove.ai/docs/start/ios/).

### On React Native

```sh
npm install @alkove/react-native
```

```tsx
const { status } = useAgentInput({ enabled: talking, on: { utterance: ({ pcm }) => transcribe(pcm) } })
```

The hooks of `alkove/react` on the native SDKs, Expo plugin included. Wake words, a LiveKit room (`@alkove/react-native-livekit`): [the React Native quick start](https://alkove.ai/docs/start/react-native/).

### On Flutter

```sh
flutter pub add alkove
```

```dart
final input = await AgentInput.start(const AgentOptions(utterances: true));
input.events.listen((e) => switch (e) { Utterance(:final pcm) => transcribe(pcm), _ => null });
```

`AgentInput`, `WakeListener` and `Spot.compile` on the native SDKs, Android and iOS: [the Flutter quick start](https://alkove.ai/docs/start/flutter/).

### LiveKit Agents

```sh
pip install livekit-plugins-alkove
```

```python
from livekit.plugins import alkove

session = AgentSession(vad=alkove.VAD.load(), ...)
await session.start(
    agent,
    room=ctx.room,
    room_options=room_io.RoomOptions(
        audio_input=room_io.AudioInputOptions(noise_cancellation=alkove.Focus()),
    ),
)
```

### Pipecat

```sh
pip install pipecat-alkove
```

```python
from pipecat_alkove import AlkoveFilter, AlkoveVADAnalyzer

params = TransportParams(audio_in_enabled=True, audio_in_filter=AlkoveFilter())
vad = AlkoveVADAnalyzer()
```

### Home Assistant

Typed wake words on an ESP32-S3, in place of `micro_wake_word`, in any of the 11 languages, one per device ([the ESPHome component](./integrations/esphome)):

```yaml
alkove_spot:
  microphone: my_microphone
  words:
    - text: ok Nabu
      lang: en
  on_wake_word_detected:
    - voice_assistant.start:
        wake_word: !lambda return wake_word;
```

On a satellite, in place of openWakeWord ([the Wyoming server](./integrations/wyoming)):

```sh
pip install wyoming-alkove
wyoming-alkove --uri tcp://0.0.0.0:10400 --word "ok nabu" --word "fr:salut maison" --zeroconf
```

Python on its own: `pip install alkove`, see [the Python package](./python).

## The five models

| Model | What it does | Size |
|---|---|---|
| [Focus](https://alkove.ai/docs/models/focus/) | Keeps its user's voice, from a print it learns or one you give, and removes noise, music and other voices | 2.3 MB |
| [Cue](https://alkove.ai/docs/models/cue/) | Tells when someone speaks, every 30 ms, and when their turn ends | 1.3 MB |
| [Spot](https://alkove.ai/docs/models/spot/) | Hears any word you type and the commands you list, in 11 languages, with no training; tells which loaded language each utterance is in | 0.55 MB on Cue's first layers, plus 0.34 MB per language, and 0.26 MB with two languages or more |
| [Lex](https://alkove.ai/docs/models/lex/) | Turns a written word into its likely pronunciations | 0.37 to 1.5 MB per language |
| [Timbre](https://alkove.ai/docs/models/timbre/) | Makes voiceprints and compares them | 0.97 MB |

Weights on [Hugging Face](https://huggingface.co/alkove-ai), downloaded once, checked by sha256 and cached. In production, [host them yourself](https://alkove.ai/docs/guides/self-hosting/).

## Read this first

- **A near microphone, one person.** A phone, a headset, a laptop in front of you. Alkove keeps the user's voice and removes the others: on a room microphone in the middle of a meeting table, it removes the other participants too.
- **16 kHz voice.** The output carries speech up to 8 kHz: HD voice, not full band.
- **Preview (0.x).** A minor version may break the API until 1.0, a patch never does. See the [changelog](./CHANGELOG.md).

## In this repository

| | |
|---|---|
| [`packages/alkove`](./packages/alkove) | the web library (npm) |
| [`python`](./python) | the Python package (PyPI) |
| [`android`](./android) | the Android library and its LiveKit plugin ([maven.alkove.ai](https://maven.alkove.ai)) |
| [`ios`](./ios) | the Swift package (iOS, macOS), its LiveKit plugin and an example app |
| [`integrations/livekit`](./integrations/livekit) | Focus and Cue for LiveKit Agents |
| [`integrations/pipecat`](./integrations/pipecat) | Focus and Cue for Pipecat |
| [`crates/engine`](./crates/engine) | the inference engine and the `.alk` format |
| [`crates/core`](./crates/core) | the features, written once in Rust for every package |
| [`bench`](./bench) | every benchmark number, with its datasets and protocol |
| [`examples`](./examples) | two React apps (Next.js, Vite) and two plain HTML pages |

Building from source: [CONTRIBUTING.md](./CONTRIBUTING.md).

## Help and custom models

Integrating Alkove into your app or agent, or need a model trained for your own use? Write to me through [alkove.ai/contact](https://alkove.ai/contact/). Bugs and questions about the SDK go to [issues](https://github.com/alkove-ai/alkove/issues).

## License

Apache-2.0, code and weights. See [LICENSE](./LICENSE) and [NOTICE](./NOTICE).
