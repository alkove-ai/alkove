package ai.alkove.flutter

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
import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import android.util.Base64
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.embedding.engine.plugins.activity.ActivityAware
import io.flutter.embedding.engine.plugins.activity.ActivityPluginBinding
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.PluginRegistry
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

// the native inputs behind the Dart side, by the ids it gives them: the React Native module's protocol, JSON strings both ways
class AlkovePlugin : FlutterPlugin, MethodChannel.MethodCallHandler, EventChannel.StreamHandler, ActivityAware, PluginRegistry.RequestPermissionsResultListener {
    // nothing thrown in a coroutine may end the app
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default + CoroutineExceptionHandler { _, _ -> })
    private val main = Handler(Looper.getMainLooper())
    private val inputs = ConcurrentHashMap<Int, Pair<AlkoveInput, Job>>()
    private val utterances = ConcurrentHashMap.newKeySet<Int>()
    private val lexes = ConcurrentHashMap<List<String>, Lex>()
    private val lock = Any()
    private var closed = false
    private lateinit var context: Context
    private lateinit var methods: MethodChannel
    private lateinit var eventChannel: EventChannel
    @Volatile private var sink: EventChannel.EventSink? = null
    private var activity: ActivityPluginBinding? = null
    private val asking = mutableListOf<MethodChannel.Result>()

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        context = binding.applicationContext
        methods = MethodChannel(binding.binaryMessenger, "ai.alkove/alkove").also { it.setMethodCallHandler(this) }
        eventChannel = EventChannel(binding.binaryMessenger, "ai.alkove/events").also { it.setStreamHandler(this) }
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        methods.setMethodCallHandler(null)
        eventChannel.setStreamHandler(null)
        synchronized(lock) { closed = true }
        for (id in inputs.keys) close(id)
        lexes.values.forEach(Lex::close)
        lexes.clear()
        scope.cancel()
    }

    override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
        sink = events
    }

    override fun onCancel(arguments: Any?) {
        sink = null
    }

    override fun onAttachedToActivity(binding: ActivityPluginBinding) {
        activity = binding.also { it.addRequestPermissionsResultListener(this) }
    }

    override fun onDetachedFromActivityForConfigChanges() = onDetachedFromActivity()

    override fun onReattachedToActivityForConfigChanges(binding: ActivityPluginBinding) = onAttachedToActivity(binding)

    override fun onDetachedFromActivity() {
        activity?.removeRequestPermissionsResultListener(this)
        activity = null
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        val r = Reply(result)
        try {
            when (call.method) {
                "configure" -> configure(call.arg("config")).also { r.ok(null) }
                "mic" -> mic(result)
                // whether the microphone is granted, asking nothing: for tests that grant it from the host
                "micGranted" -> result.success(context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
                "compile" -> compile(call.arg("text"), call.arg("langs"), r)
                "commands" -> commands(call.arg("spec"), call.arg("langs"), r)
                "preload" -> preload(call.id(), call.arg("usage"), call.arg("voiceprint"), call.arg("typedWords"), call.arg("langs"), call.arg("wake"), r)
                "cached" -> scope.launch { r.run { Alkove.cached(context, usage(call.arg("usage")), call.arg("voiceprint"), call.arg("typedWords"), call.arg("langs"), wakeWords(call.arg<String>("wake").ifEmpty { null }?.let(::JSONObject))) } }
                "start" -> start(call.id(), call.arg("kind"), call.arg("options"), r)
                "call" -> call(call.id(), call.arg("method"), call.arg("arg")).also { r.ok(null) }
                "recent" -> recent(call.id(), r)
                "record" -> record(call.id(), call.arg<Number>("seconds").toDouble(), r)
                "stats" -> stats(call.id(), r)
                "close" -> close(call.id()).also { r.ok(null) }
                else -> result.notImplemented()
            }
        } catch (e: Throwable) {
            r.fail(e)
        }
    }

    private fun configure(config: String) {
        val o = JSONObject(config)
        Alkove.configure(modelBaseUrl = o.optString("url").ifEmpty { null }, dir = o.optString("dir").ifEmpty { null }?.let(::File), assets = if (o.has("bundled")) o.getString("bundled") else null)
    }

    // the microphone permission, asked once when it is not granted
    private fun mic(result: MethodChannel.Result) {
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return result.success(true)
        val a: Activity = activity?.activity ?: return result.success(false)
        synchronized(asking) {
            asking.add(result)
            if (asking.size == 1) a.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), MIC_REQUEST)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray): Boolean {
        if (requestCode != MIC_REQUEST) return false
        val granted = grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED
        val waiting = synchronized(asking) { asking.toList().also { asking.clear() } }
        waiting.forEach { it.success(granted) }
        return true
    }

    private suspend fun lex(ls: List<String>): Lex = lexes[ls] ?: Lex(Models.load(context, ls.map { "lex-$it" })).also { lexes[ls] = it }

    private fun compile(text: String, langs: List<String>, r: Reply) = scope.launch {
        r.run {
            val l = lex(langs)
            val word = synchronized(l) { l.compile(text, langs) }
            val warnings = JSONArray(word.warnings.map { JSONObject(mapOf("code" to it.code, "message" to it.message)) })
            JSONObject().put("word", JSONObject(word.toJson())).put("warnings", warnings).toString()
        }
    }

    private fun commands(spec: String, langs: List<String>, r: Reply) = scope.launch {
        r.run {
            val l = lex(langs)
            @Suppress("UNCHECKED_CAST")
            val compiled = synchronized(l) { l.commands(kotlinOf(JSONObject(spec)) as Map<String, Any?>, langs) }
            plain(compiled).toString()
        }
    }

    private fun preload(id: Int, usage: String, voiceprint: Boolean, typedWords: Boolean, langs: List<String>, wake: String, r: Reply) = scope.launch {
        r.run {
            var sent = -1L
            Alkove.preload(context, usage(usage), voiceprint, typedWords, langs, wake = wakeWords(wake.ifEmpty { null }?.let(::JSONObject))) { p ->
                // a hundred crossings at most
                if (sent < 0 || p.loaded >= p.total || p.loaded - sent >= p.total / 100) {
                    sent = p.loaded
                    emit(id, "progress", JSONObject().put("loaded", p.loaded).put("total", p.total).toString())
                }
            }
            null
        }
    }

    private fun start(id: Int, kind: String, options: String, r: Reply) = scope.launch {
        r.run {
            val o = JSONObject(options)
            val input = when (kind) {
                "wake" -> WakeListener.start(context, WakeOptions(strings(o.getJSONArray("words")), o.optString("context", "pause"), voice(o), o.optBoolean("trace"), langs = o.optJSONArray("langs")?.let(::strings).orEmpty()))
                "agent" -> AgentInput.start(context, agentOptions(o), if (o.optBoolean("audio")) { chunk -> emit(id, "audio", JSONObject.quote(base64(chunk))) } else null)
                "align" -> AlignInput.start(context, AlignOptions(o.optString("text"), o.optString("lang")))
                else -> throw IllegalArgumentException("no input $kind")
            }
            if (kind == "agent" && o.optBoolean("utterances", true)) utterances.add(id)
            val job = scope.launch { input.events.collect { runCatching { send(id, it) } } }
            (input as? AlignInput)?.let { a ->
                scope.launch { a.reading.collect { w -> runCatching { emit(id, "reading", JSONObject().put("index", w.index).put("text", w.text).toString()) } } }
                scope.launch { a.words.collect { w -> runCatching { emit(id, "word", JSONObject().put("index", w.index).put("text", w.text).n("start", w.start).n("end", w.end).toString()) } } }
            }
            // the engine detached meanwhile: nobody owns this input any more
            val old = synchronized(lock) { if (closed) null else inputs.put(id, input to job) }
            if (synchronized(lock) { closed }) {
                job.cancel()
                input.close()
                throw AlkoveException("engine.failed", "The plugin was detached while the input opened.")
            }
            old?.let { (o2, j2) ->
                j2.cancel()
                o2.close()
            }
            JSONObject().put("mode", mode(input.mode)).put("status", status(input.status)).toString()
        }
    }

    // a bad argument is ignored, as on iOS
    private fun call(id: Int, method: String, arg: String) {
        val input = inputs[id]?.first ?: return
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
    private fun read(id: Int, input: AlignInput, o: JSONObject) {
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            runCatching { input.setText(o.optString("text"), o.optString("lang")) }.onFailure { e ->
                runCatching { emit(id, "diag", JSONObject().put("code", "worker.error").put("level", "warn").put("on", "setText").put("message", e.message ?: e.toString()).toString()) }
            }
        }
    }

    private fun recent(id: Int, r: Reply) {
        val input = inputs[id]?.first ?: return r.ok("")
        scope.launch { r.run { input.recent()?.let(::base64) ?: "" } }
    }

    private fun record(id: Int, seconds: Double, r: Reply) {
        val input = inputs[id]?.first ?: return r.fail(AlkoveException("engine.failed", "The input is closed."))
        scope.launch { r.run { base64(input.record(seconds)) } }
    }

    private fun stats(id: Int, r: Reply) {
        val input = inputs[id]?.first ?: return r.ok("null")
        scope.launch {
            r.run { input.stats()?.let { JSONObject().n("speechSeconds", it.speechSeconds).n("seconds", it.seconds).n("noiseRemovedDb", it.noiseRemovedDb).toString() } ?: "null" }
        }
    }

    private fun close(id: Int) {
        utterances.remove(id)
        inputs.remove(id)?.let { (input, job) ->
            job.cancel()
            input.close()
        }
    }

    private fun send(id: Int, e: Event) {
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
            is Event.Utterance -> if (id !in utterances) return else "utterance" to level(JSONObject().put("pcm", base64(e.pcm)).n("start", e.start).n("end", e.end), e.level)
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

    private fun emit(id: Int, type: String, json: String) {
        main.post { sink?.success(mapOf("id" to id, "type" to type, "json" to json)) }
    }

    // a reply on the main thread, once
    private inner class Reply(private val result: MethodChannel.Result) {
        fun ok(v: Any?) {
            main.post { result.success(v) }
        }

        fun fail(e: Throwable) {
            main.post { if (e is AlkoveException) result.error(e.code, e.message, null) else result.error("engine.failed", e.message ?: e.toString(), null) }
        }

        inline fun run(block: () -> Any?) = try {
            ok(block())
        } catch (e: Throwable) {
            fail(e)
        }
    }

    companion object {
        private const val MIC_REQUEST = 0x616c6b

        @Suppress("UNCHECKED_CAST")
        private fun <T> MethodCall.arg(k: String): T = argument<Any?>(k) as T

        private fun MethodCall.id(): Int = (argument<Number>("id") ?: 0).toInt()

        private fun usage(s: String) = Usage.valueOf(s.uppercase())

        private fun strings(a: JSONArray) = (0 until a.length()).map { a.getString(it) }

        // an agent's wake words { words, lang, context? }
        private fun wakeWords(w: JSONObject?) = w?.let { WakeWords(strings(it.getJSONArray("words")), it.optJSONArray("lang")?.let(::strings) ?: listOfNotNull(it.optString("lang").ifEmpty { null }), it.optString("context", "pause")) }

        private fun floats(a: JSONArray) = FloatArray(a.length()) { a.getDouble(it).toFloat() }

        private fun base64(b: ByteArray) = Base64.encodeToString(b, Base64.NO_WRAP)

        // little-endian float32, as a Float32List reads it
        private fun f32(a: FloatArray) = base64(ByteBuffer.allocate(4 * a.size).order(ByteOrder.LITTLE_ENDIAN).apply { asFloatBuffer().put(a) }.array())

        // JSONObject throws on NaN and infinities: null instead
        private fun JSONObject.n(k: String, d: Double?) = put(k, if (d != null && d.isFinite()) d else JSONObject.NULL)

        private fun level(o: JSONObject, l: PhraseLevel?) = if (l == null) o else o.put("level", JSONObject().n("voiceDb", l.voiceDb).n("noiseDb", l.noiseDb).n("refDb", l.refDb))

        private fun JSONObject.num(k: String, d: Double) = if (has(k) && !isNull(k)) getDouble(k) else d

        // JSON as the SDK's values: maps, lists, doubles
        private fun kotlinOf(v: Any?): Any? = when (v) {
            null, JSONObject.NULL -> null
            is JSONObject -> v.keys().asSequence().associateWith { kotlinOf(v.get(it)) }
            is JSONArray -> (0 until v.length()).map { kotlinOf(v.get(it)) }
            is Number -> v.toDouble()
            else -> v
        }

        // the core's values as JSON: null for NaN and infinities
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
