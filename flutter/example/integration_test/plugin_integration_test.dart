import 'dart:async';

import 'package:alkove/alkove.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

// the native inputs on the device's microphone, the models from Hugging Face: the microphone granted beforehand (scripts/integration.sh)
void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  // the host grants the microphone once the app is installed: no input asks for it before, so no system dialog waits for a tap
  setUpAll(() async {
    const plugin = MethodChannel('ai.alkove/alkove');
    for (var i = 0; i < 600 && await plugin.invokeMethod<bool>('micGranted') != true; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
  });

  Future<List<AlkoveEvent>> run(AlkoveInput input, bool Function(List<AlkoveEvent>) enough) async {
    final seen = <AlkoveEvent>[];
    final done = Completer<void>();
    final sub = input.events.listen((e) {
      seen.add(e);
      if (!done.isCompleted && enough(seen)) done.complete();
    });
    await done.future.timeout(const Duration(minutes: 4), onTimeout: () => fail('${seen.map((e) => e.runtimeType).toList()}'));
    await input.close();
    await sub.cancel();
    return seen;
  }

  testWidgets('an agent input runs Focus on the microphone and gives its events', (_) async {
    await Alkove.preload(Usage.agent, langs: ['fr', 'en']);
    expect(await Alkove.cached(Usage.agent, langs: ['fr', 'en']), isTrue);
    final input = await AgentInput.start(const AgentOptions(langs: ['fr', 'en'], trace: true));
    final seen = await run(input, (s) => s.any((e) => e is Diag && e.code == 'timing') && input.mode == Mode.focus);
    expect(seen.whereType<StatusChange>().first.status, Status.running);
    expect(seen.whereType<ModeChange>().map((e) => e.mode), contains(Mode.focus));
    expect(seen.whereType<Trace>(), isNotEmpty);
  });

  testWidgets('a wake listener on a word Lex compiled runs Spot and gives its scores', (_) async {
    final word = await Spot.compile('alkove', lang: ['fr']);
    expect(word.text, 'alkove');
    final input = await WakeListener.start(WakeOptions([word], context: 'anywhere', trace: true));
    final seen = await run(input, (s) => s.whereType<Heard>().length >= 3);
    expect(seen.whereType<StatusChange>().first.status, Status.running);
    expect(seen.whereType<Heard>().first.scores.single.word, 'alkove');
  });

  testWidgets('a word compiled for another Spot is refused with its code', (_) async {
    await expectLater(WakeListener.start(WakeOptions([{'alkove': 'word', 'spot': 'alkove-spot-1@000000000000', 'text': 'x', 'lang': ['fr'], 'phonemes': []}])), throwsA(isA<AlkoveError>()));
  });
}
