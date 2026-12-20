import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:alkove/alkove.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const methods = MethodChannel('ai.alkove/alkove');
const events = 'ai.alkove/events';

// what the Dart side sends the native plugin, and the events the native plugin sends back
final calls = <MethodCall>[];
final sent = StreamController<Map<String, Object?>>.broadcast();
FutureOr<Object?> Function(MethodCall c) answer = (_) => null;

void emit(int id, String type, Object? value) => sent.add({'id': id, 'type': type, 'json': jsonEncode(value)});

Map<String, Object?> args(String method) => Map<String, Object?>.from(calls.lastWhere((c) => c.method == method).arguments as Map);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  // once: the plugin reads the event channel once for the whole app
  setUpAll(() => messenger.setMockStreamHandler(const EventChannel(events), MockStreamHandler.inline(onListen: (_, sink) => sent.stream.listen(sink.success))));

  setUp(() {
    calls.clear();
    answer = (c) => switch (c.method) {
          'mic' => true,
          'start' => jsonEncode({'status': 'starting', 'mode': 'raw'}),
          'cached' => true,
          _ => null,
        };
    messenger.setMockMethodCallHandler(methods, (c) async {
      calls.add(c);
      final a = await answer(c);
      if (a is PlatformException) throw a;
      return a;
    });
  });

  test('preload and cached send the usage, the languages and an agent\'s wake words as the native SDKs take them', () async {
    final seen = <Progress>[];
    final downloaded = Completer<Object?>();
    final base = answer;
    answer = (c) => c.method == 'preload' ? downloaded.future : base(c);
    final done = Alkove.preload(Usage.agent, langs: ['fr', 'en'], wake: const WakeWords(['hey alkove'], lang: ['fr']), onProgress: seen.add);
    await Future<void>.delayed(Duration.zero);
    final id = args('preload')['id'] as int;
    emit(id, 'progress', {'loaded': 5, 'total': 10});
    await Future<void>.delayed(Duration.zero);
    downloaded.complete(null);
    await done;
    expect(args('preload'), {'id': id, 'usage': 'agent', 'voiceprint': false, 'typedWords': false, 'langs': ['fr', 'en'], 'wake': '{"words":["hey alkove"],"lang":["fr"]}'});
    expect(seen.map((p) => (p.loaded, p.total)), [(5, 10)]);
    expect(await Alkove.cached(Usage.wake, langs: ['fr']), isTrue);
    expect(args('cached')['wake'], '');
    expect(() => Alkove.cached(Usage.wake, langs: ['xx']), throwsArgumentError);
  });

  test('configure tells a URL, a folder on the device and one shipped in the app apart', () async {
    for (final (base, want) in [
      ('https://cdn.example/models/', {'url': 'https://cdn.example/models/'}),
      ('/data/models', {'dir': '/data/models'}),
      ('file:///data/my%20models', {'dir': '/data/my models'}),
      ('./models/', {'bundled': 'models'}),
    ]) {
      await Alkove.configure(modelBaseUrl: base);
      expect(jsonDecode(args('configure')['config'] as String), want);
    }
    expect(() => Alkove.configure(modelBaseUrl: 'ftp://x'), throwsArgumentError);
  });

  test('an agent input: its options as JSON, its events decoded in order, its status and mode followed', () async {
    final input = await AgentInput.start(const AgentOptions(langs: ['fr', 'en'], lowPower: true, onlyMyVoice: true, whispers: true, anyWhisper: true, wake: WakeWords(['hey alkove'], lang: ['fr'])));
    final a = args('start');
    final o = jsonDecode(a['options'] as String) as Map;
    expect(a['kind'], 'agent');
    expect(o['langs'], ['fr', 'en']);
    expect(o['lowPower'], true);
    expect([o['onlyMyVoice'], o['whispers'], o['anyWhisper']], [true, true, true]);
    expect(o['wake'], {'words': ['hey alkove'], 'lang': ['fr'], 'context': 'pause'});
    expect(o['audio'], false);
    final id = a['id'] as int;
    final got = <AlkoveEvent>[];
    final sub = input.events.listen(got.add);
    emit(id, 'status', 'running');
    emit(id, 'mode', {'mode': 'focus+print'});
    emit(id, 'speechend', {'start': 1.0, 'end': 2.5, 'level': {'voiceDb': -20.0, 'noiseDb': -60.0, 'refDb': null}});
    emit(id, 'language', {'lang': 'fr', 'p': 0.98, 'start': 1.0, 'end': 2.5});
    emit(id, 'command', {'id': 'timer', 'phrase': 'mets un minuteur de 6 minutes', 'slots': {'number': 6}, 'score': -1.1, 'gap': 0.4, 'lang': 'fr', 'start': 1.0, 'end': 3.5});
    emit(id + 100, 'status', 'disposed');
    await Future<void>.delayed(Duration.zero);
    expect(got.map((e) => e.runtimeType), [StatusChange, ModeChange, SpeechEnd, Language, Command]);
    expect((input.status, input.mode), (Status.running, Mode.focusPrint));
    expect((got[2] as SpeechEnd).level!.voiceDb, -20.0);
    expect((got[3] as Language).lang, 'fr');
    expect((got[4] as Command).slots, {'number': 6});
    await input.farEndActive(true);
    expect(args('call'), {'id': id, 'method': 'farEndActive', 'arg': 'true'});
    await input.setCommands(null);
    expect(args('call')['arg'], '[]');
    await input.close();
    await sub.cancel();
    expect(args('close'), {'id': id});
  });

  test('a wake listener: compiled words as JSON, a wake with its audio as floats', () async {
    final word = Word({'alkove': 'word', 'text': 'hey alkove'});
    final input = await WakeListener.start(WakeOptions([word, '/ɛ alkɔv/'], langs: ['fr', 'en']));
    final o = jsonDecode(args('start')['options'] as String) as Map;
    expect(o['words'], ['{"alkove":"word","text":"hey alkove"}', '/ɛ alkɔv/']);
    expect(o['context'], 'pause');
    final id = args('start')['id'] as int;
    final next = input.events.first;
    emit(id, 'wake', {'word': 'hey alkove', 'score': 0.9, 'threshold': 0.5, 'context': 'pause', 'start': 1.0, 'end': 1.6, 'audio': base64Encode(Float32List.fromList([0.5, -0.25]).buffer.asUint8List())});
    final w = await next as Wake;
    expect(w.word, 'hey alkove');
    expect(w.audio!.toList(), [0.5, -0.25]);
    expect(() => WakeListener.start(const WakeOptions([])), throwsArgumentError);
    answer = (c) => c.method == 'start' ? PlatformException(code: 'word.outdated', message: 'Compiled for another Spot') : c.method == 'mic' ? true : null;
    await expectLater(WakeListener.start(WakeOptions([word])).timeout(const Duration(seconds: 5)), throwsA(isA<AlkoveError>().having((e) => e.code, 'code', 'word.outdated')));

  });

  test('a native error is an AlkoveError with its code; a denied microphone opens nothing', () async {
    answer = (c) => c.method == 'compile' ? PlatformException(code: 'models.fetch', message: 'alkove-lex-1: not on Hugging Face') : c.method == 'mic' ? false : null;
    await expectLater(Spot.compile('salut', lang: ['fr']), throwsA(isA<AlkoveError>().having((e) => e.code, 'code', 'models.fetch')));
    await expectLater(AgentInput.start(), throwsA(isA<AlkoveError>().having((e) => e.code, 'code', 'mic.denied')));
    expect(calls.where((c) => c.method == 'start'), isEmpty);
  });

  test('Spot.compile and Spot.commands read what the native side gives', () async {
    answer = (c) => switch (c.method) {
          'compile' => jsonEncode({'word': {'text': 'salut'}, 'warnings': [{'code': 'word.short', 'message': 'short'}]}),
          'commands' => jsonEncode([{'alkove': 'commands', 'lang': 'fr'}]),
          _ => null,
        };
    final w = await Spot.compile('salut', lang: ['fr']);
    expect((w.text, w.warnings.single.code), ('salut', 'word.short'));
    final c = await Spot.commands({'commands': [{'id': 'hi', 'phrases': ['salut']}]}, langs: ['fr']);
    expect(c.single['lang'], 'fr');
    expect(jsonDecode(args('commands')['spec'] as String), {'commands': [{'id': 'hi', 'phrases': ['salut']}]});
  });

  test('an aligner opens on its text, gives its words apart from the events, and takes another text', () async {
    final input = await AlignInput.start('Once upon a time', lang: 'en');
    final id = args('start')['id'] as int;
    expect(args('start')['kind'], 'align');
    expect(jsonDecode(args('start')['options'] as String), {'text': 'Once upon a time', 'lang': 'en'});
    final said = <AlignedWord>[], lit = <Reading>[], seen = <AlkoveEvent>[];
    input.words.listen(said.add);
    input.reading.listen(lit.add);
    emit(id, 'reading', {'index': 0, 'text': 'Once'});
    input.events.listen(seen.add);
    emit(id, 'word', {'index': 0, 'text': 'Once', 'start': 0.4, 'end': 0.7});
    emit(id, 'mode', {'mode': 'spot'});
    await Future<void>.delayed(Duration.zero);
    expect(said.map((w) => (w.index, w.text, w.start, w.end)), [(0, 'Once', 0.4, 0.7)]);
    expect(lit.map((r) => (r.index, r.text)), [(0, 'Once')]);
    expect(seen, [isA<ModeChange>()]);
    await input.setText('Il était une fois', lang: 'fr');
    expect(args('call'), {'id': id, 'method': 'setText', 'arg': jsonEncode({'text': 'Il était une fois', 'lang': 'fr'})});
    expect(() => input.setText(' … '), throwsArgumentError);
    await expectLater(AlignInput.start('Once', lang: 'xx'), throwsArgumentError);
    await input.close();
  });
}
