import 'dart:convert';
import 'dart:typed_data';

/// Where the input's audio comes from now.
enum Mode {
  raw('raw'),
  focus('focus'),
  focusPrint('focus+print'),
  spot('spot'),
  spotPrint('spot+print');

  const Mode(this.wire);
  final String wire;

  static Mode of(String s) => values.firstWhere((m) => m.wire == s, orElse: () => raw);
}

enum Status {
  starting,
  running,
  interrupted,
  disposed;

  static Status of(String s) => values.firstWhere((m) => m.name == s, orElse: () => disposed);
}

/// The levels of a phrase, in dB.
class PhraseLevel {
  const PhraseLevel({required this.voiceDb, required this.noiseDb, required this.refDb});
  final double? voiceDb;
  final double noiseDb;
  final double? refDb;

  static PhraseLevel? of(Object? v) {
    if (v is! Map) return null;
    return PhraseLevel(voiceDb: _numOrNull(v['voiceDb']), noiseDb: _num(v['noiseDb']), refDb: _numOrNull(v['refDb']));
  }
}

/// What an input gives, as a `Stream` on [AlkoveInput.events]: match on the subclasses.
sealed class AlkoveEvent {
  const AlkoveEvent();

  static AlkoveEvent? decode(String type, String json) {
    final v = jsonDecode(json);
    final m = v is Map<String, Object?> ? v : const <String, Object?>{};
    return switch (type) {
      'speechstart' => SpeechStart(_num(m['start'])),
      'speechend' => SpeechEnd(_num(m['start']), _num(m['end']), PhraseLevel.of(m['level'])),
      'speechcancel' => SpeechCancel(_num(m['start'])),
      'turn' => Turn(_num(m['pause']), _num(m['probability']), _num(m['hesitation']), _num(m['at'])),
      'turnend' => TurnEnd(_num(m['start']), _num(m['end']), _num(m['probability']), _num(m['hesitation']), _num(m['at'])),
      'interruptstart' => InterruptStart(_num(m['start'])),
      'interrupt' => Interrupt(_num(m['start']), _num(m['at'])),
      'interruptcancel' => InterruptCancel(_num(m['start']), _num(m['end'])),
      'utterance' => Utterance(base64Decode(m['pcm'] as String), _num(m['start']), _num(m['end']), PhraseLevel.of(m['level'])),
      'audio' => Audio(base64Decode(v as String)),
      'voiceprint' => VoiceprintLearned(m),
      'learn' => Learn(_num(m['progress'])),
      'wake' => Wake(
          word: m['word'] as String,
          score: _num(m['score']),
          threshold: _num(m['threshold']),
          context: m['context'] as String,
          start: _num(m['start']),
          end: _num(m['end']),
          audio: m['audio'] is String ? base64Decode(m['audio'] as String).buffer.asFloat32List() : null,
          voice: _numOrNull(m['voice']),
        ),
      'heard' => Heard(_numOrNull(m['speech']), [for (final s in (m['scores'] as List? ?? const [])) (word: (s as Map)['word'] as String, score: _num(s['score']))]),
      'trace' => Trace([for (final r in (v as List)) Map<String, Object?>.from(r as Map)]),
      'mode' => ModeChange(Mode.of(m['mode'] as String), m['reason'] as String?),
      'status' => StatusChange(Status.of(v as String)),
      'diag' => Diag(m['code'] as String, m['level'] as String? ?? 'info', m),
      'mic' => MicChange(m['state'] as String),
      'command' => Command(
          id: m['id'] as String,
          phrase: m['phrase'] as String,
          slots: Map<String, Object?>.from(m['slots'] as Map? ?? const {}),
          score: _num(m['score']),
          gap: _num(m['gap']),
          lang: m['lang'] as String,
          start: _num(m['start']),
          end: _num(m['end']),
        ),
      'language' => Language(m['lang'] as String, _num(m['p']), _num(m['start']), _num(m['end'])),
      _ => null,
    };
  }
}

/// Times are in seconds from the input's start.
final class SpeechStart extends AlkoveEvent {
  const SpeechStart(this.start);
  final double start;
}

final class SpeechEnd extends AlkoveEvent {
  const SpeechEnd(this.start, this.end, this.level);
  final double start, end;
  final PhraseLevel? level;
}

final class SpeechCancel extends AlkoveEvent {
  const SpeechCancel(this.start);
  final double start;
}

final class Turn extends AlkoveEvent {
  const Turn(this.pause, this.probability, this.hesitation, this.at);
  final double pause, probability, hesitation, at;
}

final class TurnEnd extends AlkoveEvent {
  const TurnEnd(this.start, this.end, this.probability, this.hesitation, this.at);
  final double start, end, probability, hesitation, at;
}

final class InterruptStart extends AlkoveEvent {
  const InterruptStart(this.start);
  final double start;
}

final class Interrupt extends AlkoveEvent {
  const Interrupt(this.start, this.at);
  final double start, at;
}

final class InterruptCancel extends AlkoveEvent {
  const InterruptCancel(this.start, this.end);
  final double start, end;
}

/// A phrase's audio with its pre-roll, in the agent's output format; only with [AgentOptions.utterances].
final class Utterance extends AlkoveEvent {
  const Utterance(this.pcm, this.start, this.end, this.level);
  final Uint8List pcm;
  final double start, end;
  final PhraseLevel? level;
}

/// The continuous audio, in the agent's output format; only with [AgentOptions.audio].
final class Audio extends AlkoveEvent {
  const Audio(this.bytes);
  final Uint8List bytes;
}

/// The user's print, learned from the stream: store it, give it back as `voiceprint`.
final class VoiceprintLearned extends AlkoveEvent {
  const VoiceprintLearned(this.voiceprint);
  final Map<String, Object?> voiceprint;
}

final class Learn extends AlkoveEvent {
  const Learn(this.progress);
  final double progress;
}

/// A wake word heard; [audio] is the word's raw audio at 16 kHz, [voice] its likeness to the voiceprint.
final class Wake extends AlkoveEvent {
  const Wake({required this.word, required this.score, required this.threshold, required this.context, required this.start, required this.end, this.audio, this.voice});
  final String word;
  final double score, threshold, start, end;
  final String context;
  final Float32List? audio;
  final double? voice;
}

final class Heard extends AlkoveEvent {
  const Heard(this.speech, this.scores);
  final double? speech;
  final List<({String word, double score})> scores;
}

final class Trace extends AlkoveEvent {
  const Trace(this.rows);
  final List<Map<String, Object?>> rows;
}

final class ModeChange extends AlkoveEvent {
  const ModeChange(this.mode, this.reason);
  final Mode mode;
  final String? reason;
}

final class StatusChange extends AlkoveEvent {
  const StatusChange(this.status);
  final Status status;
}

/// What the SDK tells about itself: `code` as on every platform, its data beside.
final class Diag extends AlkoveEvent {
  const Diag(this.code, this.level, this.data);
  final String code;
  final String level;
  final Map<String, Object?> data;
}

/// `muted`, `unmuted`, `lost`, `reopened` or `denied`.
final class MicChange extends AlkoveEvent {
  const MicChange(this.state);
  final String state;
}

/// A command said: it led the best phrase of another command by [gap] per frame, 0.25 at least.
final class Command extends AlkoveEvent {
  const Command({required this.id, required this.phrase, required this.slots, required this.score, required this.gap, required this.lang, required this.start, required this.end});
  final String id, phrase, lang;
  final Map<String, Object?> slots;
  final double score, gap, start, end;
}

/// An utterance's language among the loaded ones, and its probability among them.
final class Language extends AlkoveEvent {
  const Language(this.lang, this.p, this.start, this.end);
  final String lang;
  final double p, start, end;
}

/// The word of an [AlignInput]'s text being said; [index] counts the text's pieces between spaces.
final class Reading {
  const Reading(this.index, this.text);

  final int index;
  final String text;

  static Reading decode(String json) {
    final m = jsonDecode(json) as Map;
    return Reading((m['index'] as num).toInt(), m['text'] as String);
  }
}

/// A word of an [AlignInput]'s text and when it was said, in seconds; [index] counts the text's pieces between spaces.
final class AlignedWord {
  const AlignedWord(this.index, this.text, this.start, this.end);
  final int index;
  final String text;
  final double start, end;

  static AlignedWord decode(String json) {
    final m = jsonDecode(json) as Map;
    return AlignedWord((m['index'] as num).toInt(), m['text'] as String, _num(m['start']), _num(m['end']));
  }
}

double _num(Object? v) => v is num ? v.toDouble() : double.nan;

double? _numOrNull(Object? v) => v is num ? v.toDouble() : null;
