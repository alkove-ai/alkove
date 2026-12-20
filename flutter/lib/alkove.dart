/// Alkove for Flutter: Focus, Cue, Spot, Timbre and Lex on the device, over the native Android and iOS SDKs.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/services.dart';

import 'src/events.dart';

export 'src/events.dart';

const _methods = MethodChannel('ai.alkove/alkove');
const _events = EventChannel('ai.alkove/events');

/// What [Alkove.preload] and [Alkove.cached] get the models of.
enum Usage { call, agent, wake, align }

/// An SDK error, with the same codes on every platform (`models.fetch`, `mic.denied`, `word.outdated`...).
class AlkoveError implements Exception {
  const AlkoveError(this.code, this.message);
  final String code;
  final String message;

  @override
  String toString() => 'AlkoveError($code): $message';
}

class Warning {
  const Warning(this.code, this.message);
  final String code;
  final String message;
}

/// A word compiled by Spot: store [toJson], give it back as is.
class Word {
  Word(this._json, [this.warnings = const []]) : text = '${_json['text']}';

  factory Word.fromJson(Object json) => Word(Map<String, Object?>.from(json is String ? jsonDecode(json) as Map : json as Map));

  final Map<String, Object?> _json;
  final String text;
  final List<Warning> warnings;

  Map<String, Object?> toJson() => _json;
}

/// Wake words: [Word]s, their JSON, or texts typed in [lang] (compiled by Lex when the input starts), phonemes between slashes.
class WakeWords {
  const WakeWords(this.words, {this.lang = const [], this.context = 'pause'});
  final List<Object> words;
  final List<String> lang;
  final String context;

  Map<String, Object?> _wire() => {'words': words.map(_wordWire).toList(), 'lang': lang, 'context': context};
}

class Progress {
  const Progress(this.loaded, this.total);
  final int loaded;
  final int total;
}

abstract final class Alkove {
  /// The languages Spot and Lex read.
  static const langs = ['fr', 'en', 'es', 'pt', 'it', 'ca', 'ro', 'de', 'nl', 'pl', 'sv'];

  /// Where the models come from, before the first input: an http(s) URL, a folder on the device (an absolute path or a file: URL), or a relative path for a folder shipped in the app (Android's assets, the iOS bundle). Unset, they come from Hugging Face.
  static Future<void> configure({String? modelBaseUrl}) => _methods.invokeMethod('configure', {'config': jsonEncode(_where(modelBaseUrl))});

  /// Everything a usage needs, downloaded ahead (a settings or onboarding screen). [langs]: a wake listener's words' languages, or an agent's `langs`; [wake]: an agent's wake words, counted as the input loads them.
  static Future<void> preload(Usage usage, {bool voiceprint = false, bool typedWords = false, List<String> langs = const [], WakeWords? wake, void Function(Progress)? onProgress}) async {
    final id = _nextId();
    final sub = onProgress == null ? null : _of(id).listen((e) => e.type == 'progress' ? onProgress(_progress(e.json)) : null);
    try {
      await _invoke('preload', {'id': id, 'usage': usage.name, 'voiceprint': voiceprint, 'typedWords': typedWords, 'langs': _checked(langs), 'wake': _wakeWire(wake)});
    } finally {
      await sub?.cancel();
    }
  }

  /// True when everything a usage needs is on the device: an input can start without network.
  static Future<bool> cached(Usage usage, {bool voiceprint = false, bool typedWords = false, List<String> langs = const [], WakeWords? wake}) async =>
      (await _invoke<bool>('cached', {'usage': usage.name, 'voiceprint': voiceprint, 'typedWords': typedWords, 'langs': _checked(langs), 'wake': _wakeWire(wake)})) ?? false;
}

abstract final class Spot {
  /// Any typed word, no training: Lex turns it into phonemes for Spot.
  static Future<Word> compile(String text, {List<String> lang = const []}) async {
    final r = jsonDecode((await _invoke<String>('compile', {'text': text, 'langs': _checked(lang)}))!) as Map;
    return Word(Map<String, Object?>.from(r['word'] as Map), [for (final w in r['warnings'] as List) Warning((w as Map)['code'] as String, w['message'] as String)]);
  }

  /// An app's commands, `{commands: [{id, phrases}], lists?}`, compiled per language for [AlkoveInput.setCommands].
  static Future<List<Map<String, Object?>>> commands(Map<String, Object?> spec, {required List<String> langs}) async {
    final r = jsonDecode((await _invoke<String>('commands', {'spec': jsonEncode(spec), 'langs': _checked(langs)}))!) as List;
    return [for (final c in r) Map<String, Object?>.from(c as Map)];
  }
}

enum OutputFormat { f32, s16 }

/// The agent's audio: its format, rate in Hz and chunk length.
class Output {
  const Output({this.format = OutputFormat.f32, this.rate = 16000, this.chunkMs = 32});
  final OutputFormat format;
  final int rate;
  final int chunkMs;
}

/// When [Turn] and [TurnEnd] come.
class TurnParams {
  const TurnParams({this.threshold = 0.6, this.minPause = 0.3, this.maxPause = 1.5});
  final double threshold, minPause, maxPause;
}

class AgentOptions {
  const AgentOptions({
    this.voiceprint,
    this.output = const Output(),
    this.near = false,
    this.lowPower,
    this.turn = const TurnParams(),
    this.wake,
    this.onlyMyVoice = false,
    this.keepRecent = 0,
    this.trace = false,
    this.langs = const [],
    this.whispers = false,
    this.anyWhisper = false,
    this.audio = false,
    this.utterances = false,
  });

  /// A print's JSON ([VoiceprintLearned.voiceprint]), or a few seconds of the user alone at 16 kHz.
  final Object? voiceprint;
  final Output output;
  final bool near;

  /// True: Focus without its separator; false: never cut; null: adapts to the device (diag `focus.mode`).
  final bool? lowPower;
  final TurnParams turn;

  /// Wake words on the raw microphone, each one deciding whether the user is far for what follows.
  final WakeWords? wake;
  final bool onlyMyVoice;

  /// Seconds of audio [AlkoveInput.recent] gives back.
  final double keepRecent;
  final bool trace;

  /// A [Language] per utterance among these, the wake words' and the commands' languages.
  final List<String> langs;

  /// True: a whisper of half a second or more passes as the microphone gives it (diag `speech.whisper`); Cue then runs a second time, on the microphone.
  final bool whispers;

  /// With `whispers` and `onlyMyVoice`, true: a whisper passes though a print cannot tell whose it is; false, it stays out.
  final bool anyWhisper;

  /// [Audio] events with the continuous audio, [Utterance] events with each phrase's: only when the app reads them.
  final bool audio, utterances;

  Map<String, Object?> _wire() => {
        if (voiceprint != null) 'voiceprint': voiceprint,
        'output': {'format': output.format.name, 'rate': output.rate, 'chunkMs': output.chunkMs},
        'near': near,
        if (lowPower != null) 'lowPower': lowPower,
        'turn': {'threshold': turn.threshold, 'minPause': turn.minPause, 'maxPause': turn.maxPause},
        if (wake != null) 'wake': wake!._wire(),
        'onlyMyVoice': onlyMyVoice,
        'whispers': whispers,
        'anyWhisper': anyWhisper,
        'keepRecent': keepRecent,
        'trace': trace,
        'langs': _checked(langs),
        'audio': audio,
        'utterances': utterances,
      };
}

class WakeOptions {
  const WakeOptions(this.words, {this.context = 'pause', this.voiceprint, this.trace = false, this.langs = const []});

  /// [Word]s, their JSON, or phonemes between slashes; compile typed words with [Spot.compile] first.
  final List<Object> words;

  /// `pause`, `anywhere` or `both`.
  final String context;

  /// Only this voice wakes it: a print's JSON, or a few seconds of the user alone at 16 kHz.
  final Object? voiceprint;
  final bool trace;

  /// A [Language] per utterance among these and the words' languages.
  final List<String> langs;

  Map<String, Object?> _wire() {
    if (words.isEmpty) throw ArgumentError('WakeOptions: no word');
    return {'words': words.map(_wordWire).toList(), 'context': context, if (voiceprint != null) 'voiceprint': voiceprint, 'trace': trace, 'langs': _checked(langs)};
  }
}

/// A running input: its [events] (listen once), what the app tells it, [close] when done.
class AlkoveInput {
  AlkoveInput._(this._id, this._out);

  final int _id;
  final StreamController<AlkoveEvent> _out;
  StreamSubscription<_Raw>? _sub;
  Status _status = Status.starting;
  Mode _mode = Mode.raw;

  /// Everything the input gives, in order, from its start: a single-subscription stream, held until listened to.
  Stream<AlkoveEvent> get events => _out.stream;
  Status get status => _status;
  Mode get mode => _mode;

  static Future<T> _open<T extends AlkoveInput>(String kind, Map<String, Object?> options, T Function(int, StreamController<AlkoveEvent>) make) async {
    if (!((await _invoke<bool>('mic', const {})) ?? false)) throw const AlkoveError('mic.denied', 'The microphone is not allowed.');
    final id = _nextId();
    final input = make(id, StreamController<AlkoveEvent>());
    input._sub = _of(id).listen(input._take);
    try {
      final r = jsonDecode((await _invoke<String>('start', {'id': id, 'kind': kind, 'options': jsonEncode(options)}))!) as Map;
      input._status = Status.of(r['status'] as String);
      input._mode = Mode.of(r['mode'] as String);
      return input;
    } catch (_) {
      await input._sub?.cancel();
      // a stream nobody listened to never finishes delivering: its close is not awaited
      unawaited(input._out.close());
      rethrow;
    }
  }

  void _take(_Raw raw) {
    final e = AlkoveEvent.decode(raw.type, raw.json);
    if (e == null) return;
    if (e is StatusChange) _status = e.status;
    if (e is ModeChange) _mode = e.mode;
    if (!_out.isClosed) _out.add(e);
  }

  Future<void> _call(String method, [Object? arg]) => _methods.invokeMethod('call', {'id': _id, 'method': method, 'arg': jsonEncode(arg)});

  /// False: the input stops making phrases, as a push-to-talk button released.
  Future<void> listen(bool on) => _call('listen', on);
  Future<void> hold() => _call('hold');
  Future<void> release() => _call('release');

  /// The far end (the agent's voice) starts or stops: speech that starts while it speaks may interrupt it, and Cue's end of turn reads it.
  Future<void> farEndActive(bool on) => _call('farEndActive', on);

  /// A print's JSON, a recording of the user alone at 16 kHz, or null to learn it again from the stream.
  Future<void> setVoiceprint(Object? voiceprint) => _call('setVoiceprint', voiceprint is Float32List ? voiceprint.toList() : voiceprint);

  /// Commands compiled by [Spot.commands]: each utterance that says one gives a [Command], and with two languages its [Language]; null for none.
  Future<void> setCommands(List<Map<String, Object?>>? commands) => _call('setCommands', commands ?? const []);

  /// The last `keepRecent` seconds as a stereo WAV (raw, then Focus), null without keepRecent.
  Future<Uint8List?> recent() async {
    final wav = await _invoke<String>('recent', {'id': _id});
    return wav == null || wav.isEmpty ? null : base64Decode(wav);
  }

  /// The next seconds (up to 600), as [recent] gives them.
  Future<Uint8List> record(double seconds) async => base64Decode((await _invoke<String>('record', {'id': _id, 'seconds': seconds}))!);

  /// Since the models started; null before.
  Future<({double speechSeconds, double seconds, double? noiseRemovedDb})?> stats() async {
    final v = jsonDecode((await _invoke<String>('stats', {'id': _id})) ?? 'null');
    if (v is! Map) return null;
    return (speechSeconds: (v['speechSeconds'] as num).toDouble(), seconds: (v['seconds'] as num).toDouble(), noiseRemovedDb: (v['noiseRemovedDb'] as num?)?.toDouble());
  }

  /// Stops the microphone and the models; [events] ends.
  Future<void> close() async {
    await _methods.invokeMethod('close', {'id': _id});
    await _sub?.cancel();
    unawaited(_out.close());
  }
}

/// The user's voice for a voice agent: Focus and Cue on the microphone, the audio at the agent's format, speech, turns, interruptions.
class AgentInput extends AlkoveInput {
  AgentInput._(super.id, super.out) : super._();

  static Future<AgentInput> start([AgentOptions options = const AgentOptions()]) => AlkoveInput._open('agent', options._wire(), AgentInput._);
}

/// Spot alone on the raw microphone: a [Wake] for each word heard, with its raw audio.
class WakeListener extends AlkoveInput {
  WakeListener._(super.id, super.out) : super._();

  static Future<WakeListener> start(WakeOptions options) => AlkoveInput._open('wake', options._wire(), WakeListener._);
}

/// The microphone aligned on a text the user reads: the word being said on [reading], each one once it was said on [words]. It follows a reader who skips, repeats or starts again, and says nothing on other speech.
class AlignInput extends AlkoveInput {
  AlignInput._(super.id, super.out) : super._();

  final _words = StreamController<AlignedWord>();
  final _reading = StreamController<Reading>();
  String _lang = '';

  /// The words said, in seconds from the start: a single-subscription stream, held until listened to.
  Stream<AlignedWord> get words => _words.stream;

  /// The word being said, as soon as its first sounds are heard: the one to show. It stays there when the reader stops. A single-subscription stream.
  Stream<Reading> get reading => _reading.stream;

  static Future<AlignInput> start(String text, {required String lang}) async {
    final input = await AlkoveInput._open('align', {'text': _spoken(text), 'lang': _checked([lang]).first}, AlignInput._);
    return input.._lang = lang;
  }

  @override
  void _take(_Raw raw) {
    switch (raw.type) {
      case 'word':
        if (!_words.isClosed) _words.add(AlignedWord.decode(raw.json));
      case 'reading':
        // held for nobody, they would all play back at the first listen
        if (_reading.hasListener) _reading.add(Reading.decode(raw.json));
      default:
        super._take(raw);
    }
  }

  /// Another text, or the same from its beginning: the words said from now on are its own.
  Future<void> setText(String text, {String? lang}) {
    if (lang != null) _lang = _checked([lang]).first;
    return _call('setText', {'text': _spoken(text), 'lang': _lang});
  }

  @override
  Future<void> close() async {
    await super.close();
    unawaited(_words.close());
    unawaited(_reading.close());
  }
}

String _spoken(String text) => RegExp(r'[\p{L}\p{N}]', unicode: true).hasMatch(text) ? text : throw ArgumentError.value(text, 'text', 'no word to align');

typedef _Raw = ({int id, String type, String json});

int _ids = 0;
int _nextId() => ++_ids;

Stream<_Raw>? _all;

// every event of every input, read once from the channel
Stream<_Raw> _of(int id) {
  _all ??= _events.receiveBroadcastStream().map((e) {
    final m = e as Map;
    return (id: (m['id'] as num).toInt(), type: m['type'] as String, json: m['json'] as String);
  }).asBroadcastStream();
  return _all!.where((e) => e.id == id);
}

Future<T?> _invoke<T>(String method, Map<String, Object?> args) async {
  try {
    return await _methods.invokeMethod<T>(method, args);
  } on PlatformException catch (e) {
    throw AlkoveError(e.code.contains('.') ? e.code : 'engine.failed', e.message ?? e.code);
  }
}

Progress _progress(String json) {
  final m = jsonDecode(json) as Map;
  return Progress((m['loaded'] as num).toInt(), (m['total'] as num).toInt());
}

List<String> _checked(List<String> langs) {
  for (final l in langs) {
    if (!Alkove.langs.contains(l)) throw ArgumentError.value(l, 'langs', 'one of ${Alkove.langs.join(', ')}');
  }
  return langs;
}

// a typed word or phonemes as they are, a compiled word as its JSON
String _wordWire(Object w) => switch (w) {
      String s => s,
      Word w => jsonEncode(w.toJson()),
      Map m => jsonEncode(m),
      _ => throw ArgumentError.value(w, 'words', 'a Word, its JSON or a string'),
    };

String _wakeWire(WakeWords? wake) => wake == null ? '' : jsonEncode({'words': wake.words.map(_wordWire).toList(), 'lang': _checked(wake.lang)});

Map<String, String> _where(String? base) {
  if (base == null || base.isEmpty) return const {};
  final scheme = RegExp(r'^([a-z][a-z0-9+.-]*):', caseSensitive: false).firstMatch(base)?.group(1)?.toLowerCase();
  if (scheme == 'http' || scheme == 'https') return {'url': base};
  if (scheme == 'file') return {'dir': Uri.decodeComponent(base.replaceFirst(RegExp(r'^file:(//[^/]*)?', caseSensitive: false), ''))};
  if (scheme != null) throw ArgumentError.value(base, 'modelBaseUrl', 'an http(s) URL, a path or a file: URL');
  if (base.startsWith('/')) return {'dir': base};
  return {'bundled': base.replaceFirst(RegExp(r'^(\./)+'), '').replaceFirst(RegExp(r'/+$'), '')};
}
