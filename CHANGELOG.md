# Changelog

The `alkove` npm package. Before 1.0, a minor version (0.2, 0.3) may break; a patch version never does. See [stability and versions](https://alkove.ai/docs/guides/stability/).

## 0.6.5 (2027-01-01)

npm, PyPI, Android and Swift move to 0.6.5, with `@alkove/react-native` 0.3.6, `@alkove/react-native-livekit` 0.3.5 and Flutter's `alkove` 0.1.5 on the native SDKs 0.6.5. A patch: nothing breaks, the models do not move.

- The sample of the user's voice that Focus gathers from the stream, up to three windows of it, no longer stops at the first one when Focus changes its number of threads, as it does on a busy device. 0.6.4 had fixed the same before the first window only. On Android, iOS, in Python and in Node; the web runs Focus on one thread and never had it.
- Resampling by 25 or more (768 kHz to 16 kHz, 48 kHz to 1 kHz) no longer fails on short chunks (#12), and on the web a rate outside 1000 to 768000 Hz is refused with a `RangeError`, as the other platforms do. Found and fixed on the web by KasenDing (#11).

## 0.6.4 (2026-12-20)

npm, PyPI, Android and Swift move to 0.6.4, with `@alkove/react-native` 0.3.5, `@alkove/react-native-livekit` 0.3.4 and Flutter's `alkove` 0.1.4 on the native SDKs 0.6.4. A patch: nothing breaks, the models do not move. The integrations, on `alkove>=0.6.0,<0.7`, take it without a release of their own.

- `anyWhisper`, with `onlyMyVoice` and `whispers`: a whisper passes as the microphone gives it, though a print cannot tell whose it is. The phrase is told without being checked; the voice that follows is checked as before, and ends the phrase where the whisper did when it is somebody else's. Off by default: without it, nothing changes. In a call's or an agent's options on the web, in `AgentOptions` on Android, iOS, React Native and Flutter. [How it works](https://alkove.ai/docs/models/focus/#whispers).
- While Focus gathers the user's voice from the stream, a change in its number of threads no longer makes it start over: on a busy device, it kept the voice later. On every platform.

## 0.6.3 (2026-12-18)

npm, PyPI, Android and Swift move to 0.6.3, with `@alkove/react-native` 0.3.4, `@alkove/react-native-livekit` 0.3.3 and Flutter's `alkove` 0.1.3 on the native SDKs 0.6.3. A patch with one default changed: a whisper passes Focus only with `whispers` on. The models do not move. The integrations, on `alkove>=0.6.0,<0.7`, take it without a release of their own; with it, a whisper no longer passes their Focus.

- Whispers pass only when asked: `whispers: true` in a call's or an agent's options (`focus: { whispers: true }` for `process()`), `whispers=True` in Python's `Live`, `Chain` and `process`, `whispers = true` on Android, `whispers: true` on iOS, React Native and Flutter. 0.6.2 let them through by default: a noise taken for a whisper let the raw microphone through, noise included, and Cue ran a second time on every input with Focus. [How it works](https://alkove.ai/docs/models/focus/#whispers).
- Whispers alone, on the web: `createWhisperListener()` tells when someone whispers, with Cue and nothing else (1.3 MB, no Focus nor Timbre). Its events are `whisperstart` `{ start, at }`, once a whisper has lasted half a second, and `whisperend` `{ start, end, at }`, from its first sound to its last. `useWhisperListener` in React; `'whisper'` for `Alkove.preload` and `Alkove.cached`; the input's `mode` is `cue`. [How it works](https://alkove.ai/docs/models/cue/#whispers-alone).
- Someone already talking when the microphone opens is heard at once, on every platform: the first phrase was told late, or never when the voice was in the middle of a sentence. The same for a wake word or a whisper that begins as the microphone opens; a wake word said then counts as said after a pause. What comes after the first seconds does not change.
- Whispers are noticed when the browser or the phone empties the background between the sounds, as echo cancellation does: there, they were told seconds late or not at all. On every platform.
- Text alignment finds its place when the reading has already begun as the sound starts: the speech detector took seconds to hear a voice already talking, up to 13 s before the first word lit in English; it is now about a second. Live and on a recording, on every platform.
- Web: `Alkove.preload`, `Spot.compile` and the other calls that load models end when the last input closes meanwhile; they waited forever. An input closed while its models load leaves no worker behind.

## 0.6.2 (2026-12-17)

npm, PyPI, Android and Swift move to 0.6.2, with `@alkove/react-native` 0.3.3, `@alkove/react-native-livekit` 0.3.2 and Flutter's `alkove` 0.1.2 on the native SDKs 0.6.2. A patch: nothing breaks, the models do not move, and without a whisper the audio is the same to the bit as 0.6.1. The integrations, on `alkove>=0.6.0,<0.7`, take it without a release of their own.

- Text alignment, on every platform: the app gives a text; the word being read comes as soon as its first sounds are heard, then each word with when it was said, live or over a whole recording, in the 11 languages. No new model: Lex reads the text, Spot hears it. [The guide](https://alkove.ai/docs/guides/alignment/) has the details and the figures.
  - Web and Node: `createAligner({ text, lang })` and its events `reading` `{ index, text }`, the word being said, and `word` `{ index, text, start, end }`, `aligner.setText(text, { lang })`, `Alkove.align(file, { text, lang })`; `useAligner` in React; `'align'` for `Alkove.preload` and `Alkove.cached`, `langs` being the text's.
  - Python: `alkove.align(models, pcm, text, lang)` and `alkove.Aligner(models, text, lang)`, whose `push` gives the words said and `reading` the one being said.
  - Android and iOS: `AlignInput` on the microphone, with a `reading` and a `words` stream of their own, `Aligner` on audio the app pushes, `align` on a recording, `Usage.ALIGN` and `Usage.align`.
  - React Native `useAligner`, Flutter `AlignInput`.
- Whispers: Focus removed them as noise. The SDK now notices one that lasts half a second or more and lets the raw microphone pass until the user speaks aloud again; the phrase and its utterance start where the whisper did. On every platform, with nothing to set and no new file; the diag `speech.whisper` tells it. With `onlyMyVoice` whispers stay out, since nothing tells whose they are. Without a whisper, the output is the same to the bit. [How it works](https://alkove.ai/docs/models/focus/#whispers).
- French read aloud as it is spoken in more cases, for Lex, commands and alignment: fractions (un demi, trois quarts, 15 sur 20), ranges and scores, units (cl, mg, kcal, m², Mo, Go), letters glued to digits (A380, PS5), ordinals, `&`, `+`, `=`, `#`, `%`, e-mail and web addresses; `20 °C` is now read « vingt degrés », without « Celsius ».
- The engine has an `ATTENTION` instruction (code 16 in `crates/engine/FORMAT.md`): scaled dot-product attention a block of query rows at a time, the same bits as the four instructions it replaces, with memory that grows with the keys rather than with queries times keys. An older engine refuses a model that uses it; the published models do not.
- Android, from Java: `SpotKt.compile(text)` and `SpotKt.compile(text, langs)` exist again; in 0.6.0 and 0.6.1 only the form with every argument did.
- The diags `focus.mode` and `timing` carry a `message` when they warn, as the other warnings do: the console and the logs that print `message` say what was cut and why. On the web beside `code`; in Python (`focus.mode`), on Android and on iOS in the diag's `data`, so React Native and Flutter get it too.
- `SPEECH_DEFAULTS`, the speech parameters the inputs run with, is exported: `process()` can start from them.
- Docs: `process()` with Focus and no print learns one from the recording's closest voice, so the other voices are removed; without `focus`, every voice stays.

## 0.6.1 (2026-12-08)

npm, PyPI, Android and Swift move to 0.6.1. A patch: nothing breaks, the models do not move, and the engine gives the same output to the bit as 0.6.0 on every target. The integrations, on `alkove>=0.6.0,<0.7`, take it without a release of their own; React Native and Flutter stay on the native SDKs 0.6.0 until their next version.

- Node runs natively: npm installs the platform's package with `alkove` (`@alkove/node-linux-x64-gnu`, `-linux-arm64-gnu`, `-linux-x64-musl`, `-linux-arm64-musl`, `-darwin-arm64`, `-darwin-x64`, `-win32-x64`), and `Alkove.process`, `Alkove.stream`, `Timbre`, `Lex` and `Spot.compile` run on it, with the same output as the WebAssembly engine. On another platform, or with optional dependencies left out, they run on the WebAssembly engine as before.
- A faster engine: on x86-64, matrix products use AVX2 when the processor has it, chosen at run time (natively only: WebAssembly SIMD has 128 bits); on every target, whole rows stored at once, an unrolled 3×3 depthwise convolution and a one-thread GRU step without the thread pool. The kernel changes start from Erkam Kavak's pull request (#7).
- Focus without Cue, for an app with a speech detector of its own: `cue: false` with a `voiceprint` and without `normalize` on `Alkove.process` and `Alkove.stream`, and on `process` on Android and iOS; `Chain` and `Live` take `cue=False` in Python, `cue = false` in Kotlin, `cue: false` in Swift. Cue is then neither loaded nor run: no speech events, so no gate, `near`, turns or leveling, and no print learned from the stream.
- Linux and Android on ARM: under a host that flushes subnormal floats, the compiler could move some of the engine's float operations out of its IEEE mode; they now stay in it, as on the other platforms.

## 0.6.0 (2026-11-30)

Cue, Spot and Lex leave the preview, Spot and Lex in 11 languages. A minor version before 1.0, so it breaks: words compiled for the previous Spot must be compiled again, and a wake word now loads Cue; voiceprints stay. The [migration guide](https://alkove.ai/docs/guides/migration/) lists what to change.

Every package moves to 0.6 (npm, Python, Android, Swift), with `livekit-plugins-alkove` and `pipecat-alkove` 2.1.0 and `wyoming-alkove` 0.3.0 on `alkove>=0.6.0,<0.7`, `alkove-esphome` 0.2.0 (alkove-spot-1 on the ESP32-S3 in 11 languages, one per device, with speech events and its task stack in PSRAM), and `@alkove/react-native` and `@alkove/react-native-livekit` 0.3.0 on the Swift package 0.6.0 and `ai.alkove:alkove` 0.6.0.

- Cue, Spot and Lex leave the preview: `alkove-cue-1`, `alkove-spot-1` and `alkove-lex-1` are the models every SDK runs, Spot and Lex in 11 languages (French, English, Spanish, Portuguese, Italian, Catalan, Romanian, German, Dutch, Polish, Swedish).
- Cue's file holds three plans: `speech` turns the audio into a frame, `vad` gives the speech probability from it, and `turn` the end of turn. The SDK runs all three; an app that runs the engine itself follows [the page](https://alkove.ai/docs/models/cue/#running-it-without-the-sdk).
- Speech opens at 0.7 and may end under 0.4 by default (`confidence`, `exitConfidence`), where it was 0.5 / 0.1: the TV and other voices that leak through Focus open fewer phrases. For the end of turn, the user's phrase stays open until Cue falls under 0.1, and the pause restarts on any frame over 0.5, so a quiet syllable no longer ends the turn early. Interruptions keep the app's phrases.
- A new end of turn head: it answers sooner at the same share of turns cut off, and reads `farEndActive()`. The app tells it when the agent speaks, as it already does for interruptions; without a call it reads 0.
- Spot starts from Cue's first layers: a wake word loads `alkove-cue-1` beside `alkove-spot-1` and its languages, a little more to download for a wake word alone and nothing more when the app also runs an agent or call input. Spot finds Lex's variants from 15 %. Words compiled for the previous Spot are refused (`word.outdated`): compile them again.
- Voice commands, on every platform: the app lists its phrases per command, with `{number}` (1 to 99, said in words) and lists of its own (`{room}`); Lex reads them, nothing is trained. Each utterance, decoded once it ends, gives a `command` event `{ id, phrase, slots, score, gap, lang, start, end }` when the best phrase leads the best phrase of another command by 0.25 per frame, nothing otherwise. In French the phrases are also read with their liaisons and the numbers' final sounds.
- Web and React Native: `Spot.commands(spec, { langs })` compiles them, `input.setCommands(commands)` sets them on a running input, `input.on('command', …)` and `input.on('language', …)` (`on.command`, `on.language` in React Native); the React hooks forward both. Python: `alkove.commands(spec, langs, lex=…)`, `Listener(models, commands=…)`, `listener.set_commands(…)`, `listener.events()`. Android: `lex.commands(spec, langs)`, `input.setCommands(commands)`, `Event.Command` and `Event.Language`; `Listener(models, words, commands = …)`, `listener.setCommands(…)`, `listener.events()`. iOS: `lex.commands(spec, langs:)`, `input.setCommands(_:)`, `.command(CommandEvent)` and `.language(LanguageEvent)`; `Listener(models:words:commands:)`, `listener.setCommands(_:)`, `listener.events()`.
- Python, Android and iOS: `Models.load` takes the languages for Spot and Lex (`langs=["fr"]`, `langs = listOf("fr")`, `langs: ["fr"]`): a top and a Lex per language. Without them Spot loads no top, and Python raises a `ValueError` for `lex`. On the web, give `langs` to `Alkove.preload('wake', …)` and `Alkove.cached('wake', …)`.
- `npx alkove models <dir> spot lex` copies Cue and every language again; `spot-fr`, `lex-fr`, … copy one language, `spot-fr` with Cue and Spot's bottom, two or more with the language head.
- The language of each utterance: with two languages or more loaded, a language head on Spot's bottom (`alkove-spot-1-lang.alk`, loaded with the second language) gives a `language` event `{ lang, p, start, end }`, among the loaded languages only. The commands of the language heard are decoded; when it has none, the first language's are.
- The language alone, with no word or command: `langs: ['fr', 'en']` on the agent and call inputs and the wake listener (web, React Native, Android's and iOS's `AgentOptions` and `WakeOptions`) gives a `language` event per utterance among them, with the words' and commands' languages. It loads Spot's bottom and its language head, no top: with Cue already there on an agent, 0.8 MB more. Python, Android and iOS: `Models.load(["cue", "spot-lang"], langs=["fr", "en"])` gives it on every `Listener` of those models, and Python's `Live` too. With one language there is no head and no event. With the language alone asked, Spot runs no top at all. `Alkove.preload` and `Alkove.cached` count them for an agent or a call given two `langs` or more (every platform). They also take an agent's `wake` as the agent input takes it, `{ words, lang }`, and count what its wake words load: their languages' tops, the head from two languages, Lex for a typed word; before, `cached('agent')` could say ready offline without them.
- Focus adapts to the device in real time, on every platform: more threads first (up to 4 natively, the output the same bit for bit on any number), then Focus without its separator, then the raw microphone when even that does not keep up, Focus coming back from it without the separator; each cut tried again after 30 s, then twice as long, up to 5 minutes; the raw microphone sooner, after 10 s in the first 30 s and at once when the device speeds up, and no longer on a timer where Focus alone took more than the whole step twice in a row. A diag `focus.mode` (`focus`, `separator`, `threads`) at each change, warn while something is cut.
- `lowPower`: `true` runs Focus without its separator, `false` never cuts it for the device's speed; on the inputs, `process()`, the chains (`low_power` in Python). `process()` and step-by-step chains never adapt by themselves, so a recording gives the same output on every device.
- The engine computes on several threads natively (`alkove-engine`), one in the browser.
- Without a voiceprint, Focus now has one almost everywhere: `process()` learns a print from the recording first, from the closest voice heard long enough, and runs the whole file with it; `Processor`, `Live` (Python, Android, iOS), the call processors and the LiveKit and Pipecat plugins learn it from the stream as the web inputs do, never while the far end speaks (`far_end_active`). `Live` runs Timbre for it on a thread of its own: the audio thread that pushes, as in the LiveKit plugins, never waits for it. Python's `Live` gives `learn` and `voiceprint` events; `set_voiceprint(None)` learns it again. The step-by-step `Chain` does not learn.
- A learned print goes to the closest voice: windows 10 dB under the loudest voice heard are left out, and in the print's first 20 s a voice at least 6 dB louder that the print does not match takes it over after three windows that sound alike (diag `print.closer`). After that the print stays; one from the app or a wake word never moves.
- Live inputs no longer run Timbre inside the audio step. The check that Focus is not removing a far user's voice, and the sample Focus takes from the stream, run Timbre on a thread of their own natively; their result is used half a second after its window on every platform, `process()` included, and nothing runs while Focus is cut.
- Docs: Focus 1 without a print removes noise and music but keeps every voice; the pages that said it kept the closest voice are corrected.

## 0.5.0 (2026-11-21)

Focus and Timbre leave the preview: `alkove-focus-1` and `alkove-timbre-1` are the models every SDK runs, on npm, PyPI, Android, Swift and React Native alike. A minor version before 1.0, so it breaks: prints made by the previous Timbre must be learned again, and the API drops the options the SDK now decides by itself. Spot, Cue and Lex stay `-1-preview`, unchanged. The [migration guide](https://alkove.ai/docs/guides/migration/) lists what to change.

Every package moves to 0.5 (npm, Python, Android, Swift), with `livekit-plugins-alkove` and `pipecat-alkove` 2.0.0 on `alkove>=0.5.0,<0.6`, and `@alkove/react-native` and `@alkove/react-native-livekit` 0.2.0 on the Swift package 0.5.0 and `ai.alkove:alkove` 0.5.0.

- Focus keeps its user's voice when someone else talks at the same time, at the same distance, even in the same register: it reads a few seconds of that voice, its sample, beside the print. The sample comes from the stream, where Timbre hears the print's voice alone, or from the wake word, or from the app: `voiceprint` takes a recording of the user (16 kHz) anywhere a print goes, on every platform, the SDK making the print with Timbre and Focus reading the recording at once.
- Timbre is loaded with Focus on every platform (0.97 MB): Focus takes its user's voice through it.
- A print made by `alkove-timbre-1-preview` is refused with `voiceprint.outdated`: learn it again. Timbre's shortest audio is now 1,400 samples (88 ms), from 280.
- `createAgentInput({ wake: { words, lang, context } })`, on every platform: typed wake words heard on the raw microphone; each one makes the print from the word and decides, for the request that follows, whether the user is too far for Focus, in which case the raw microphone passes. Diags `wake.print` and `wake.far`.
- `onlyMyVoice: true` on agent inputs on every platform, and on call inputs on the web: a phrase is told to the app, and ends a turn, only once Timbre heard the print's voice in it (the given print, the learned one, or else the last wake word's voice); another voice's phrase gives `speech.other-voice` instead.
- From far, when Focus keeps removing the voice of the print, the raw microphone passes for the rest of the session.
- A new print applies at once, at the next hop; a print of another person also drops the sample of the previous one. The diag `focus.reset` is gone: Focus without a print keeps its state for the whole stream, where the chain restarted it after 1 s of silence and took the first voice it then heard.
- The API trims to what an app must decide, on every platform ([API changes](https://alkove.ai/docs/guides/migration/#api-changes) lists them): `learn` goes, a call input always learns its user's print and an agent input starts at the first `farEndActive()` (or with a far-end track on the web); `farEnd: 'manual'` and the mobile `farEnd: true` go; turns, interruptions (0.7 s), levels, stats and input normalization are always on (`turn: false`, `interrupt`, `levels`, `stats`, `normalize` go); `speech`, `near`'s gap (`near` is a boolean), `strength` on agent inputs and `echoCancellation` leave the inputs, Python's `Chain`, `Live` and `CallProcessor` keeping the integrations' settings; `voiceprint` takes a print or a recording everywhere (Android's and iOS's `recording`, the wake listener's `onlyMyVoice`, `sample` go; any array is a recording), and giving it to `process` runs Focus; `chain`, `takes`, `source` go from Spot, Lex and Timbre; on the web `withTrack`, `followDefault`, `keepAliveWhenHidden` go and `modelDir` folds into `modelBaseUrl`; Android and iOS get one `Alkove.configure` for the models, read by every input (bundled models reach the inputs), and `preload` / `cached` by usage; React Native gets `Alkove.configure({ modelBaseUrl })`, where it only downloaded from Hugging Face, and catches up with the web: `preload` / `cached` by usage, a wake listener's `voiceprint`, `context: 'both'`, several wake languages, `keepRecent` with `recent()`, `record()`, `stats()`, `trace`, the wake word's `audio`.

## 0.4.3 (2026-11-04)

The Swift package and `alkove-livekit-swift` move to 0.4.3, for React Native; npm stays at 0.4.2, PyPI at 0.4.0, Android at 0.4.1, and the core, the engine and the models do not move (the same outputs to the bit).

- iOS: the XCFramework's simulator slice holds x86_64 next to arm64, so an app builds for any simulator and on Intel Macs without `EXCLUDED_ARCHS`; its headers sit under `Headers/AlkoveFFI/`, which no longer collides with React Native's own module map.
- React Native, a preview released apart (`react-native-v0.1.0`, `react-native-livekit-v0.1.0`): `@alkove/react-native`, the hooks of `alkove/react` (`useAgentInput`, `useWakeListener`) and `Spot.compile` on the native SDKs, CocoaPods or Swift Package Manager on iOS, an Expo config plugin; `@alkove/react-native-livekit`, `AlkoveFocus()` as LiveKit React Native's microphone processor. Tested in the Android emulator and the iOS simulator, not yet on a phone. The [React Native quick start](https://alkove.ai/docs/start/react-native/).

## 0.4.2 (2026-11-03)

npm only: the React hooks. PyPI, Android, Swift and the integrations stay where they are; the core, the engine and the models do not move (the wasm the same to the bit).

- React: `useAgentInput`, `useCallInput` and `useWakeListener` in `alkove/react` (React 18 and later, optional). The same options as `createAgentInput`, `createCallInput` and `createWakeListener`, plus `enabled` and `on`; they return `status`, `mode`, `error`, `track`, `input` and `resume`. The input opens with the component and closes with it; `strength` and `voiceprint` apply live, any other option opens a new input; React's strict mode never holds the microphone twice. Marked `'use client'` for Next.js. The [React guide](https://alkove.ai/docs/guides/react/), and two apps in `examples`: `next-agent` (Next.js) and `vite-wake` (Vite).

## 0.4.1 (2026-11-03)

The Swift package arrives and the Android library moves to 0.4.1; npm and PyPI stay at 0.4.0, unchanged (the same core, the web's wasm the same to the bit), and so do the integrations.

- iOS and macOS: the `Alkove` Swift package (iOS 15, macOS 12, arm64), the same core natively, the web's digests to the bit on a Mac and in the iOS simulator. The primitives (`Processor`, `process`, `Chain`, `Live`, `Lex`, `Listener`, `Enroller`, `Timbre`, `Voiceprint`, `VoiceprintLearner`), the real-time inputs on the microphone (`AgentInput`, `WakeListener`, `Spot.enroll`) and `CallProcessor`. A preview: not yet tried on an iPhone's microphone.
- `alkove-livekit-swift`: `AlkoveFocus`, Focus as LiveKit Swift's capture post-processor.
- Android: after an engine crash, the agent gets the raw microphone at once instead of nothing until the models are back, and a recording under way fails (`engine.failed`) instead of waiting forever; a model name given twice is loaded once.

## 0.4.0 (2026-10-31)

Every package moves to 0.4 (npm, Python, Android), with `livekit-plugins-alkove` and `pipecat-alkove` 1.1.0 and `wyoming-alkove` 0.2.0 on `alkove>=0.4.0,<0.5`. Cue gets an end of turn head: `speech` is the same to the bit, and every digest of a call, of the primitives and of the files too. Nothing to change in your code; an agent input now also gives turns and interruptions.

- `turn` and `turnend` on the agent input (web, Android) and on `Chain` and `Live` in Python: Cue's end of turn head, read every 0.1 s of each pause, gives the probability that the user has finished and that they stopped on a hesitation. `turnend` comes once per turn, at the first read over `threshold` (0.6) once the pause reaches `minPause` (0.3 s), or at `maxPause` (1.5 s). The head starts over at each turn's end.
- `interruptstart`, `interrupt`, `interruptcancel` on the agent input with `farEnd`: speech that starts while the agent talks; `interrupt` once its speech spans `minDuration` (0.7 s, short gaps included), `interruptcancel` if it stops before. A backchannel gives no `turnend`; an answer begun as the agent stops is a turn.
- Python: `Chain` and `Live` take `turn` and `interrupt` (off unless asked), and `far_end_active()`.
- The Cue file gains the outputs `turn` and `hesitation` and 133 KB; its state grows from 5,848 to 5,976 floats.
- `pipecat-alkove`: `AlkoveTurnAnalyzer`, the end of turn in place of Smart Turn, and `turn.interruption_strategy()`, a start strategy that lets a "mm" through while the bot speaks.
- `livekit-plugins-alkove`: `alkove.TurnDetector`, a streaming turn detector; interruptions stay LiveKit's, its VAD mode with `min_duration=0.7` being the same rule.
- Python: `alkove.Turns`, Cue alone on the raw microphone with the same events, for a microphone across the room.
- `wyoming-alkove`: `--stt-uri`, Alkove's end of turn in front of a Wyoming speech-to-text for Home Assistant's Assist; it tells Home Assistant it finds the end of speech itself.
- The model card of alkove-cue-1-preview gives the end of turn on LiveKit's eot-bench, against Smart Turn v3.2 and LiveKit's detectors, and Cue's speed with the head: 1.9 ms per second of audio on a Galaxy Z Fold8 (1.7 before), 3.0 on an Apple M1 Max (2.6).
- The 0.3.3 entry's phone figures are measured again: the background noise of their scenes was read at the wrong rate. The fix holds; the figures above are the new ones (published: 328 to 365, 0 to 2, iLBC 383 to 8).

## 0.3.3 (2026-10-30)

Wideband sound gives the same outputs to the bit as 0.3.2; only a stream empty above 4 kHz changes.

- Phone audio (#1): a stream with nothing above 4 kHz, as a phone line at 8 kHz leaves it, gets a faint noise up there, -45 dBFS, before Focus and before Cue. The two models never heard such an empty band and lost the voice. The stream itself tells: the power from 4.6 kHz up, averaged in dB over a second of sound, under -78 dB of the total (phone lines -87 at most, wideband sound -71 at least). Wideband sound is the same to the bit: the digests do not move. On 384 phrases through G.711, G.726, G.723.1 and Opus at 8 kHz, with another voice in the gaps, the chain missed 339 to 367 of them in 0.3.2 and misses 0 to 1 now, `near` included, as Pipecat's filter then VAD; iLBC 384 to 11 (14 with `near` or Pipecat's filter).
- `livekit-plugins-alkove` 1.0.0 and `pipecat-alkove` 1.0.0, on `alkove>=0.3.3,<0.4`.

## 0.3.2 (2026-10-22)

Every package moves to 0.3.2 together; the core is unchanged, the same outputs to the bit as 0.3.1.

- `livekit-plugins-alkove`, as in its pull request to `livekit/agents`. Focus keeps one stream per sample rate: LiveKit sends the pre-connect audio through the same processor as the live track, which reset it in mid-phrase. Focus and the VAD refuse models without theirs when they are built, not on every frame. The VAD's start of speech keeps its whole prefix whatever `start_secs` (from 1 s on, it was cut); a speech longer than `max_buffered_speech` keeps its start and warns once, as Silero does (it kept its end); a frame at another rate is refused with an error, as Silero does; `min_silence_duration` follows `speech.stop_secs`; the audio is no longer copied whole on every frame. `alkove.Timbre` and `alkove.Voiceprint` come with the plugin.

## 0.3.1 (2026-10-22)

- The gain before Focus brings a quiet microphone up to about -30 dBFS on its loud moments, no longer -20: a microphone at a speaking level gets none. In 0.3.0, AMI's headsets got about 5 dB, and the other voices came through Focus twice as often (1.19 to 2.26 words a minute on the 134 windows of the model card); another voice alone came out 1.8 dB louder (-7.76 to -5.95 dB). Every number of the model card is back: AMI, another voice, VoiceBank+DEMAND (the same to the bit) and DNS. A quiet microphone still comes up: AMI's headsets brought down to -50 to -60 dBFS keep within 4 s as much speech as at -30, where 0.2 kept almost none at -55 and -60. Two of the three digests 0.3.0 moved are back.

## 0.3.0 (2026-10-22)

Every package moves to 0.3 together (npm, Python and its LiveKit and Pipecat plugins, Android): the same core. One default changes an output: a quiet microphone gets a gain before Focus.

- `near` on the agent and call inputs: a voice 10 dB under the session's main voice (`near: { gapDb }` to change it) opens no phrase and comes as the diag `speech.far`, without any voiceprint. The session's voice is the median of its last phrases within the gap of the loudest. A far voice right after the user ends the phrase on the user's last near frame; the leveling, a call's gate and a print's learning follow the near voice.
- `levels`, implied by `near`: `speechend` and `utterance` carry the phrase's `level` (`voiceDb`, Focus's output before the leveling; `noiseDb`; `refDb`, the session's voice).
- `input.listen(on)`: off drops the phrase under way (the new event `speechcancel`) and every phrase until it is on again.
- `input.hold()` and `input.release()`: a phrase between the two whatever Cue hears, its utterance sent once Focus has given the last samples; with `near`, the far voices it holds are silenced.
- Off by default: every output is the same to the bit.
- A quiet microphone is brought up before Focus, which takes a voice under about -45 dBFS for noise: at most 24 dB, rising 4 dB a second, from the loudest hops of the last 10 s of loud ones, so a silence never raises it; exactly none at a normal level. Phrase levels stay those the microphone gave. On by default: on the test streams, only their quiet passages move (three digests); Python's `Chain` and `Live` give `input_gain_db`.
- `input.ready`: resolves once the models run; a failed try rejects the calls waiting on it (the load's code, `engine.failed`) and a later call waits for the SDK's next try; without SIMD (`browser.unsupported`) or once disposed, it rejects at once. `listen()`, `hold()` and `release()` called before the models run apply once they do, and again after a crash.
- A `warn` diag nobody listens to, on an input or on `Alkove.onDiag`, goes to the console once per code.
- Raw for 2 s on a microphone the SDK opened: the browser's noise suppression and gain control come back on, and go off once the models run (`mic.browser`). Chrome keeps a live track's processing: the SDK opens the microphone again there.

## 0.2.1 (2026-10-21)

- A wake listener with `onlyMyVoice` checks a word longer than one second: the word and its 0.5 s past Timbre's 1.5 s window were refused, and the wake waited forever. It is now checked on Timbre's windows, as a print is; shorter words give the same result as before.
- The package's `bin` written as npm expects it. The README points to the Python package, its LiveKit and Pipecat plugins, and the Android library.

## 0.2.0

**The SDK runs on Alkove's own engine instead of onnxruntime.** Breaking: stored prints and words must be made again.

- The models are `.alk` files (`alkove-focus-1-preview.alk`, …) instead of `.onnx`. Same weights: the outputs differ from the ONNX ones by less than 10⁻⁴.
- The engine is `alkove-engine.wasm`, 134 KB brotli instead of 1.5 MB, and gives the same result to the bit in every browser.
- The chain (Focus, Cue, level, gate), Spot's search, compiling and enrolling words, Lex's beam search, Timbre's prints and learning, and the inputs' own rules (learning windows, verified wakes, utterances) run in Alkove's core, in Rust inside `alkove-engine.wasm`: the same outputs and events to the bit, shared with the Python package. An input's `utterance` now comes as soon as the speech ends, not with the next batch of events.
- A print's learning paces itself on the audio's clock (one window every 1.5 s, then every 10 s), not on the wall clock: the same under load as without.
- Lex reads a word once, then gives one phoneme per call, keeping what it computed for each beam: a word takes about 5 ms instead of 75 (WebAssembly, Apple M1 Max). Same pronunciations.
- Focus is 4 % faster and takes half the memory per input.
- The SDK's own math (word scores, levels, fades, resampling, voiceprint thresholds) no longer goes through `Math.exp`, `Math.log`, `Math.sin` or `**`, whose last digit varies between browsers: the same audio gives the same events, to the bit, in Chrome, Firefox and Safari.
- `Alkove.configure({ models: { ort } })` becomes `models: { engine }`.
- Self-hosting: run `npx alkove models <dir>` again. The `.onnx` files and `alkove-ort.wasm` can go; your CSP stays the same.
- Prints and words are bound to the model file's hash, which changed: `Voiceprint.fromJSON()` returns `null` for a print made by 0.1, and a word compiled or enrolled with 0.1 throws `word.outdated`. Learn prints again, compile or enroll words again.
- Spot's default thresholds for typed words, measured again on the engine: fr −1.26, en −1.22, es −1.18, it −1.02, pt −1.41, other languages −1.21 (were −1.23, −1.21, −1.14, −1.01, −1.39, −1.17); ca and ro unchanged.
- Spot keeps the input's clock when its words change, when it starts on a running input (`input.spot()`), and for a second enrollment on the same input: wakes and takes are dated on the stream, and their audio is cut from the right place. In 0.1 their times started again from 0.
- Options the engine cannot follow throw a `RangeError` instead of stopping the worker: an output `rate` outside 1 to 768 kHz, `keepRecent` or `record()` past 600 seconds.
- `THIRD_PARTY_LICENSES` is gone with onnxruntime.

## 0.1.1 (2026-10-18)

- Package metadata for npm: keywords, repository, bugs, author. No code change.

## 0.1.0 (2026-10-18)

First release: call, agent and wake inputs, `Alkove.process` and `Alkove.stream`, the primitives (`Timbre`, `Lex`, `Spot`, `Voiceprint`), five models on Hugging Face.
