package ai.alkove

import android.content.Context
import android.media.AudioDeviceInfo
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow

/** A word of a given text and when it was said, in seconds; [index] counts the text's pieces between spaces. */
data class AlignedWord(val index: Int, val text: String, val start: Double, val end: Double) {
    internal companion object {
        fun of(v: Map<String, Any?>) = AlignedWord((v["index"] as Number).toInt(), v.str("text"), (v["start"] as Number).toDouble(), (v["end"] as Number).toDouble())

        fun all(bytes: ByteArray) = Values.decode(bytes).arr().map { of(it.obj()) }
    }
}

/** The word of a given text being said; [index] counts the text's pieces between spaces. */
data class Reading(val index: Int, val text: String) {
    internal companion object {
        fun of(v: Map<String, Any?>) = Reading((v["index"] as Number).toInt(), v.str("text"))
    }
}

// the text as Spot reads it
internal fun transcript(models: Models, text: String, lang: String): Map<String, Any?> {
    checkLangs(listOf(lang))
    return Lex(models).use { Values.decode(Native.transcript(it.ptr, Values.encode(mapOf("text" to text, "lang" to lang)))).obj() }
}

private fun needs(models: Models, lang: String) =
    require("spot-$lang" in models && "lex-$lang" in models) { "$lang not loaded: Models.load(context, listOf(\"spot\", \"lex\"), langs = listOf(\"$lang\"))" }

/** A whole recording and the text said in it, in its order: when each word was said. `models`: `Models.load(context, listOf("spot", "lex"), langs = listOf(lang))`. */
@JvmOverloads
fun align(models: Models, pcm: FloatArray, text: String, lang: String, rate: Int = Alkove.RATE): List<AlignedWord> {
    checkLangs(listOf(lang))
    needs(models, lang)
    val t = Values.encode(transcript(models, text, lang))
    val x = if (rate != Alkove.RATE) resample(pcm, rate, Alkove.RATE) else pcm
    val spot = models.spotPtr()
    return AlignedWord.all(models.pinned { Native.align(spot, x, x.size, t) })
}

/**
 * The voice aligned as it comes on the text it reads, on 16 kHz audio of any block size: each word told once it was said. It follows a reader who skips, repeats
 * or starts again, and says nothing on other speech. [AlignInput] does it on the microphone.
 */
class Aligner(private val models: Models, text: String, private val lang: String) : AutoCloseable {
    private val handle: Handle

    init {
        checkLangs(listOf(lang))
        needs(models, lang)
        val a = Values.encode(mapOf("words" to emptyList<Any>(), "transcript" to transcript(models, text, lang)))
        val spot = models.spotPtr()
        handle = models.pinned { Handle(Native.listenerNew(spot, a), Native::listenerFree) }
    }

    /** The words this audio completes, in seconds of audio pushed. */
    @Synchronized
    @JvmOverloads
    fun push(pcm: FloatArray, n: Int = pcm.size): List<AlignedWord> {
        Native.listenerPush(handle.value, pcm, n)
        return AlignedWord.all(Native.listenerSaid(handle.value))
    }

    fun push(pcm: ShortArray): List<AlignedWord> = push(samples(pcm))

    /** The word being said, as soon as its first sounds are heard: the one to show. It stays there when the reader stops; null before the first one. */
    val reading: Reading?
        @Synchronized get() = (Values.decode(Native.listenerReading(handle.value)) as Map<*, *>?)?.let { Reading.of(it.obj()) }

    /** Another text in the same language, or the same from its beginning, from the next frame on. */
    @Synchronized
    fun setText(text: String) = Native.listenerTranscript(handle.value, Values.encode(transcript(models, text, lang)))

    @Synchronized
    override fun close() = handle.close()

    protected fun finalize() = handle.close()
}

/** What an [AlignInput] aligns the voice on: the text the user reads, in one of Lex's languages. */
data class AlignOptions @JvmOverloads constructor(val text: String, val lang: String, val device: AudioDeviceInfo? = null) {
    init {
        check(text, lang)
    }

    internal companion object {
        fun check(text: String, lang: String) {
            if (Alkove.supported) checkLangs(listOf(lang))
            require(text.any(Char::isLetterOrDigit)) { "align.text: no word to align in this text" }
        }
    }
}

/** The microphone aligned on a text: the word being said on [reading], each one once it was said on [words]; [events] gives the mode, the status and the diagnostics. */
class AlignInput private constructor(context: Context, private val opts: AlignOptions) : AlkoveInput(context, false, opts.device) {
    private val channel = Channel<AlignedWord>(1024, BufferOverflow.DROP_OLDEST)

    /** The words said, in seconds from the start. Collect them once; they wait for you, up to a thousand. */
    val words: Flow<AlignedWord> = channel.receiveAsFlow()

    private val now = Channel<Reading>(Channel.CONFLATED)

    /** The word being said, as soon as its first sounds are heard: the one to show. It stays there when the reader stops. Collect it once; the last one waits for you. */
    val reading: Flow<Reading> = now.receiveAsFlow()

    private val asked = AtomicInteger()

    @Volatile
    private var lang = opts.lang

    override fun models() = listOf("spot")

    override fun spotLangs() = listOf(lang)

    override fun spots() = true

    override fun pipelineOptions() = mapOf("chain" to null)

    override suspend fun startWords() = mapOf("transcript" to read(opts.text, opts.lang))

    private suspend fun read(text: String, lang: String) = Alkove.models(app, listOf("lex-$lang")).use { transcript(it, text, lang) }

    override fun aligned(w: AlignedWord) {
        channel.trySend(w)
    }

    override fun reads(r: Reading) {
        now.trySend(r)
    }

    /** Another text, or the same from its beginning: the words said from now on are its own. */
    @JvmOverloads
    suspend fun setText(text: String, lang: String = this.lang) {
        AlignOptions.check(text, lang)
        val n = asked.incrementAndGet()
        val t = read(text, lang)
        // a later setText() already took over
        if (n != asked.get()) return
        this.lang = lang
        alignOn(t)
    }

    override fun close() {
        super.close()
        channel.close()
        now.close()
    }

    companion object {
        /** Opens the microphone (RECORD_AUDIO granted first) and starts; the models load in the background. */
        @JvmStatic
        fun start(context: Context, options: AlignOptions): AlignInput = AlignInput(context, options).also { it.start() }
    }
}
