# alkove

Alkove for Flutter, on the native SDKs: `ai.alkove:alkove` on Android, the iOS SDK's Swift sources and its `AlkoveFFI` XCFramework on iOS (an app takes this plugin or the `Alkove` Swift package, not both). The surface of `@alkove/react-native` in Dart: `AgentInput`, `WakeListener` and `AlignInput` with their events as a `Stream`, `Spot.compile` and `Spot.commands`, `Alkove.configure`, `Alkove.preload` and `Alkove.cached`. Android and iOS, no Flutter web.

```dart
import 'package:alkove/alkove.dart';

final word = await Spot.compile('Hey Nova', lang: ['en']);
final wake = await WakeListener.start(WakeOptions([word]));
wake.events.listen((e) {
  if (e is Wake) startListening();
});
```

```dart
final input = await AgentInput.start(const AgentOptions(utterances: true));
input.events.listen((e) => switch (e) {
      Utterance(:final pcm) => transcribe(pcm),
      TurnEnd() => agent.reply(),
      Interrupt() => player.stop(),
      _ => null,
    });
// input.farEndActive(true) while the agent speaks: from the first call, the input learns the user's print
```

```dart
final input = await AlignInput.start('Once upon a time, there was a king.', lang: 'en');
input.reading.listen((r) => highlight(r.index)); // the word being said
input.words.listen((w) => print('${w.text} ${w.start}')); // each word once it was said
```

With `whispers: true` in the agent's options, a whisper of half a second or more passes instead of being removed as noise, its phrase starting where it did; the diag `speech.whisper` tells it. With `onlyMyVoice` it stays out, unless `anyWhisper: true`.

On iOS, the app's `Info.plist` needs `NSMicrophoneUsageDescription`; on Android, the plugin brings the permission and asks for it the first time an input starts.

The example app is in [`example`](./example). `flutter test` runs the Dart tests; `scripts/integration.sh android emulator-5554` or `scripts/integration.sh ios <simulator>` runs the example's integration test on a device, on its microphone.

Apache-2.0.
