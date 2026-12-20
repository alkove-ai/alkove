package com.alkove.reactnative

import ai.alkove.AgentInput
import ai.alkove.AgentOptions
import ai.alkove.AlignInput
import ai.alkove.AlignOptions
import ai.alkove.Alkove
import ai.alkove.AlkoveException
import ai.alkove.AlkoveInput
import ai.alkove.Event
import ai.alkove.Format
import ai.alkove.Lex
import ai.alkove.Mode
import ai.alkove.Models
import ai.alkove.Output
import ai.alkove.PhraseLevel
import ai.alkove.Status
import ai.alkove.TurnParams
import ai.alkove.Usage
import ai.alkove.Voiceprint
import ai.alkove.Wake
import ai.alkove.WakeListener
import ai.alkove.WakeOptions
import ai.alkove.WakeWords
import android.util.Base64
import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReadableArray
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

class AlkoveModule(context: ReactApplicationContext) : NativeAlkoveSpec(context) {
  // nothing thrown in a coroutine may end the app
  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default + CoroutineExceptionHandler { _, _ -> })
  private val inputs = ConcurrentHashMap<Int, Pair<AlkoveInput, Job>>()
  private val utterances = ConcurrentHashMap.newKeySet<Int>()
  private val lock = Any()
  private var closed = false
  private val lexes = java.util.concurrent.ConcurrentHashMap<List<String>, Lex>()

  override fun configure(config: String) {
    runCatching {
      val o = JSONObject(config)
      Alkove.configure(modelBaseUrl = o.optString("url").ifEmpty { null }, dir = o.optString("dir").ifEmpty { null }?.let(::File), assets = if (o.has("bundled")) o.getString("bundled") else null)
    }
  }

  override fun compile(text: String, langs: ReadableArray, promise: Promise) {
    scope.launch {
      try {
        val ls = strings(langs)
        val l = lexes[ls] ?: Lex(Models.load(reactApplicationContext, ls.map { "lex-$it" })).also { lexes[ls] = it }
        val word = synchronized(l) { l.compile(text, ls) }
        val warnings = JSONArray(word.warnings.map { JSONObject(mapOf("code" to it.code, "message" to it.message)) })
        promise.resolve(JSONObject().put("word", JSONObject(word.toJson())).put("warnings", warnings).toString())
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun commands(spec: String, langs: ReadableArray, promise: Promise) {
    scope.launch {
      try {
        val ls = strings(langs)
        val l = lexes[ls] ?: Lex(Models.load(reactApplicationContext, ls.map { "lex-$it" })).also { lexes[ls] = it }
        @Suppress("UNCHECKED_CAST")
        val compiled = synchronized(l) { l.commands(kotlinOf(JSONObject(spec)) as Map<String, Any?>, ls) }
        promise.resolve(plain(compiled).toString())
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun preload(id: Double, usage: String, voiceprint: Boolean, typedWords: Boolean, langs: ReadableArray, wake: String, promise: Promise) {
    scope.launch {
      try {
        var sent = -1L
        Alkove.preload(reactApplicationContext, Usage.valueOf(usage.uppercase()), voiceprint, typedWords, strings(langs), wake = wakeWords(wake.ifEmpty { null }?.let(::JSONObject))) { p ->
          // a hundred crossings at most
          if (sent < 0 || p.loaded >= p.total || p.loaded - sent >= p.total / 100) {
            sent = p.loaded
            emit(id, "progress", JSONObject().put("loaded", p.loaded).put("total", p.total).toString())
          }
        }
        promise.resolve(null)
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun cached(usage: String, voiceprint: Boolean, typedWords: Boolean, langs: ReadableArray, wake: String, promise: Promise) {
    scope.launch {
      try {
        promise.resolve(Alkove.cached(reactApplicationContext, Usage.valueOf(usage.uppercase()), voiceprint, typedWords, strings(langs), wakeWords(wake.ifEmpty { null }?.let(::JSONObject))))
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun start(id: Double, kind: String, options: String, promise: Promise) {
    scope.launch {
      try {
        val o = JSONObject(options)
        val input = when (kind) {
          "wake" -> WakeListener.start(reactApplicationContext, WakeOptions(strings(o.getJSONArray("words")), o.optString("context", "pause"), voice(o), o.optBoolean("trace"), langs = o.optJSONArray("langs")?.let(::strings).orEmpty()))
          "agent" -> AgentInput.start(reactApplicationContext, agentOptions(o), if (o.optBoolean("audio")) { chunk -> emit(id, "audio", JSONObject.quote(base64(chunk))) } else null)
          "align" -> AlignInput.start(reactApplicationContext, AlignOptions(o.optString("text"), o.optString("lang")))
          else -> throw IllegalArgumentException("no input $kind")
        }
        if (kind == "agent" && o.optBoolean("utterances", true)) utterances.add(id.toInt())
        val job = scope.launch { input.events.collect { sendSafely(id, it) } }
        (input as? AlignInput)?.let { a ->
          scope.launch { a.reading.collect { w -> runCatching { emit(id, "reading", JSONObject().put("index", w.index).put("text", w.text).toString()) } } }
          scope.launch { a.words.collect { w -> runCatching { emit(id, "word", JSONObject().put("index", w.index).put("text", w.text).n("start", w.start).n("end", w.end).toString()) } } }
        }
        // invalidate() ran meanwhile (a reload): nobody owns this input any more
        val old = synchronized(lock) { if (closed) null else inputs.put(id.toInt(), input to job) }
        if (synchronized(lock) { closed }) {
          job.cancel()
          input.close()
          throw AlkoveException("engine.failed", "The module was closed while the input opened.")
        }
        old?.let { (o2, j2) -> j2.cancel(); o2.close() }
        promise.resolve(JSONObject().put("mode", mode(input.mode)).put("status", status(input.status)).toString())
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  // a bad argument is ignored, as on iOS: an exception out of a void method ends the app
  override fun call(id: Double, method: String, arg: String) {
    val input = inputs[id.toInt()]?.first ?: return
    runCatching {
      val v = JSONArray("[$arg]").opt(0)
      when (method) {
        "listen" -> input.listen(v as Boolean)
        "hold" -> input.hold()
        "release" -> input.release()
        "farEndActive" -> input.farEndActive(v as Boolean)
        "setVoiceprint" -> if (v is JSONArray) input.setVoiceprint(floats(v)) else input.setVoiceprint(if (v is JSONObject) Voiceprint.fromJson(v.toString()) else null)
        "setText" -> read(id, input as AlignInput, v as JSONObject)
        "setCommands" -> @Suppress("UNCHECKED_CAST") input.setCommands(kotlinOf(v) as List<Map<String, Any?>>?)
      }
    }
  }

  // up to its first wait on the caller's thread: the last text asked is the one read
  private fun read(id: Double, input: AlignInput, o: JSONObject) {
    scope.launch(start = CoroutineStart.UNDISPATCHED) {
      runCatching { input.setText(o.optString("text"), o.optString("lang")) }.onFailure { e ->
        runCatching { emit(id, "diag", JSONObject().put("code", "worker.error").put("level", "warn").put("on", "setText").put("message", e.message ?: e.toString()).toString()) }
      }
    }
  }

  override fun recent(id: Double, promise: Promise) {
    val input = inputs[id.toInt()]?.first ?: return promise.resolve("")
    scope.launch {
      try {
        promise.resolve(input.recent()?.let(::base64) ?: "")
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun record(id: Double, seconds: Double, promise: Promise) {
    val input = inputs[id.toInt()]?.first ?: return promise.reject("engine.failed", "The input is closed.")
    scope.launch {
      try {
        promise.resolve(base64(input.record(seconds)))
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun stats(id: Double, promise: Promise) {
    val input = inputs[id.toInt()]?.first ?: return promise.resolve("null")
    scope.launch {
      try {
        val s = input.stats()
        promise.resolve(s?.let { JSONObject().n("speechSeconds", it.speechSeconds).n("seconds", it.seconds).n("noiseRemovedDb", it.noiseRemovedDb).toString() } ?: "null")
      } catch (e: Throwable) {
        reject(promise, e)
      }
    }
  }

  override fun close(id: Double) {
    utterances.remove(id.toInt())
    inputs.remove(id.toInt())?.let { (input, job) ->
      job.cancel()
      input.close()
    }
  }

  override fun invalidate() {
    synchronized(lock) { closed = true }
    for (id in inputs.keys) close(id.toDouble())
    lexes.values.forEach(Lex::close)
    lexes.clear()
    scope.cancel()
    super.invalidate()
  }

  private fun send(id: Double, e: Event) {
    val (type, v) = when (e) {
      is Wake -> "wake" to JSONObject().put("word", e.word).n("score", e.score).n("threshold", e.threshold).put("context", e.context).n("start", e.start).n("end", e.end).putOpt("audio", e.audio?.let(::f32)).putOpt("voice", e.voice?.takeIf(Double::isFinite))
      is Event.SpeechStart -> "speechstart" to JSONObject().n("start", e.start)
      is Event.SpeechEnd -> "speechend" to level(JSONObject().n("start", e.start).n("end", e.end), e.level)
      is Event.SpeechCancel -> "speechcancel" to JSONObject().n("start", e.start)
      is Event.Turn -> "turn" to JSONObject().n("pause", e.pause).n("probability", e.probability).n("hesitation", e.hesitation).n("at", e.at)
      is Event.TurnEnd -> "turnend" to JSONObject().n("start", e.start).n("end", e.end).n("probability", e.probability).n("hesitation", e.hesitation).n("at", e.at)
      is Event.InterruptStart -> "interruptstart" to JSONObject().n("start", e.start)
      is Event.Interrupt -> "interrupt" to JSONObject().n("start", e.start).n("at", e.at)
      is Event.InterruptCancel -> "interruptcancel" to JSONObject().n("start", e.start).n("end", e.end)
      is Event.Utterance -> if (id.toInt() !in utterances) return else "utterance" to level(JSONObject().put("pcm", base64(e.pcm)).n("start", e.start).n("end", e.end), e.level)
      is Event.VoiceprintLearned -> "voiceprint" to JSONObject(e.voiceprint.toJson())
      is Event.Learn -> "learn" to JSONObject().n("progress", e.progress)
      is Event.HeardScores -> "heard" to JSONObject().n("speech", e.speech).put("scores", JSONArray(e.scores.map { (w, s) -> JSONObject().put("word", w).n("score", s) }))
      is Event.Trace -> "trace" to plain(e.rows)
      is Event.ModeChange -> "mode" to JSONObject().put("mode", mode(e.mode)).put("reason", e.reason?.name?.lowercase())
      is Event.StatusChange -> "status" to status(e.status)
      is Event.Diag -> "diag" to JSONObject(e.data).put("code", e.code).put("level", e.level)
      is Event.Mic -> "mic" to JSONObject().put("state", e.state.name.lowercase())
      is Event.Command -> "command" to JSONObject().put("id", e.id).put("phrase", e.phrase).put("slots", plain(e.slots)).n("score", e.score).n("gap", e.gap).put("lang", e.lang).n("start", e.start).n("end", e.end)
      is Event.Language -> "language" to JSONObject().put("lang", e.lang).n("p", e.p).n("start", e.start).n("end", e.end)
      else -> return
    }
    emit(id, type, if (v is String) JSONObject.quote(v) else v.toString())
  }

  private fun sendSafely(id: Double, e: Event) = runCatching { send(id, e) }

  private fun emit(id: Double, type: String, json: String) {
    emitOnEvent(Arguments.createMap().apply {
      putDouble("id", id)
      putString("type", type)
      putString("json", json)
    })
  }

  private fun strings(a: ReadableArray): List<String> = (0 until a.size()).map { i -> a.getString(i)!! }

  private fun reject(promise: Promise, e: Throwable) {
    if (e is AlkoveException) promise.reject(e.code, e.message, e) else promise.reject("engine.failed", e.message ?: e.toString(), e)
  }

  companion object {
    const val NAME = NativeAlkoveSpec.NAME

    private fun strings(a: JSONArray) = (0 until a.length()).map { a.getString(it) }

    // an agent's wake words { words, lang, context? }
    private fun wakeWords(w: JSONObject?) = w?.let { WakeWords(strings(it.getJSONArray("words")), it.optJSONArray("lang")?.let(::strings) ?: listOfNotNull(it.optString("lang").ifEmpty { null }), it.optString("context", "pause")) }

    private fun floats(a: JSONArray) = FloatArray(a.length()) { a.getDouble(it).toFloat() }

    private fun base64(b: ByteArray) = Base64.encodeToString(b, Base64.NO_WRAP)

    // little-endian float32, as a Float32Array reads it
    private fun f32(a: FloatArray) = base64(ByteBuffer.allocate(4 * a.size).order(ByteOrder.LITTLE_ENDIAN).apply { asFloatBuffer().put(a) }.array())

    // JSONObject throws on NaN and infinities: null instead, as the web's JSON
    private fun JSONObject.n(k: String, d: Double?) = put(k, if (d != null && d.isFinite()) d else JSONObject.NULL)

    private fun level(o: JSONObject, l: PhraseLevel?) =
      if (l == null) o else o.put("level", JSONObject().n("voiceDb", l.voiceDb).n("noiseDb", l.noiseDb).n("refDb", l.refDb))

    private fun JSONObject.num(k: String, d: Double) = if (has(k) && !isNull(k)) getDouble(k) else d

    // JSON as the SDK's values: maps, lists, doubles
    private fun kotlinOf(v: Any?): Any? = when (v) {
      null, JSONObject.NULL -> null
      is JSONObject -> v.keys().asSequence().associateWith { kotlinOf(v.get(it)) }
      is JSONArray -> (0 until v.length()).map { kotlinOf(v.get(it)) }
      is Number -> v.toDouble()
      else -> v
    }

    // the core's values as JSON: org.json throws on NaN and infinities, null instead
    private fun plain(v: Any?): Any = when (v) {
      null -> JSONObject.NULL
      is Number -> v.toDouble().let { if (it.isFinite()) it else JSONObject.NULL }
      is Map<*, *> -> JSONObject().apply { for ((k, x) in v) put(k.toString(), plain(x)) }
      is Collection<*> -> JSONArray(v.map(::plain))
      is FloatArray -> JSONArray(v.map { plain(it) })
      is ByteArray -> base64(v)
      else -> v
    }

    // a print's JSON, or a recording of the user as numbers
    private fun voice(o: JSONObject): Any? = o.optJSONObject("voiceprint")?.let { Voiceprint.fromJson(it.toString()) } ?: o.optJSONArray("voiceprint")?.let(::floats)

    // the web's AgentOptions as JSON
    private fun agentOptions(o: JSONObject): AgentOptions {
      val out = o.optJSONObject("output") ?: JSONObject()
      val turn = o.optJSONObject("turn")
      return AgentOptions(
        voiceprint = voice(o),
        output = Output(if (out.optString("format") == "s16") Format.S16 else Format.F32, out.optInt("rate", 16000), out.optInt("chunkMs", 32)),
        keepRecent = o.optDouble("keepRecent", 0.0),
        trace = o.optBoolean("trace"),
        near = o.optBoolean("near"),
        turn = turn?.let { TurnParams(it.num("threshold", 0.6), it.num("minPause", 0.3), it.num("maxPause", 1.5)) } ?: TurnParams(),
        wake = wakeWords(o.optJSONObject("wake")),
        onlyMyVoice = o.optBoolean("onlyMyVoice"),
        lowPower = if (o.has("lowPower") && !o.isNull("lowPower")) o.getBoolean("lowPower") else null,
        langs = o.optJSONArray("langs")?.let(::strings).orEmpty(),
        whispers = o.optBoolean("whispers"),
        anyWhisper = o.optBoolean("anyWhisper"),
      )
    }

    private fun mode(m: Mode) = when (m) {
      Mode.RAW -> "raw"
      Mode.FOCUS -> "focus"
      Mode.FOCUS_PRINT -> "focus+print"
      Mode.SPOT -> "spot"
      Mode.SPOT_PRINT -> "spot+print"
    }

    // the web's names: an input closed is disposed
    private fun status(s: Status) = if (s == Status.CLOSED) "disposed" else s.name.lowercase()
  }
}
