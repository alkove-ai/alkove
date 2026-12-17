package ai.alkove

import ai.alkove.Fixtures.wav
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

// a given text aligned on the voice that says it, on speech.wav (Common Voice, CC0)
class AlignTest {
    private val models by lazy { Fixtures.load("spot", "lex", langs = listOf("fr")) }
    private val text = "Cet amendement porte sur la composition du Haut conseil."

    @Test
    fun aRecordingGivesEveryWordWithItsTimes() {
        val pcm = wav("speech.wav")
        val words = align(models, pcm, text, "fr")
        assertEquals(text.split(" "), words.map { it.text })
        assertEquals((0..8).toList(), words.map { it.index })
        assertTrue(words.all { it.start < it.end && it.end <= pcm.size / 16000.0 })
        assertEquals(words.map { it.start }.sorted(), words.map { it.start })
        val again = align(models, resample(pcm, 16000, 48000), text, "fr", 48000)
        assertTrue(words.zip(again).all { (a, b) -> kotlin.math.abs(a.start - b.start) < 0.1 })
    }

    @Test
    fun theVoiceAlignedLiveThenAnotherText() {
        val audio = FloatArray(16000) + wav("speech.wav") + FloatArray(32000)
        Aligner(models, text, "fr").use { a ->
            val hear = { (audio.indices step 320).flatMap { a.push(audio.copyOfRange(it, minOf(it + 320, audio.size))) } }
            assertEquals(text.split(" "), hear().map { it.text })
            a.setText("Les enfants jouent dans le jardin avec un ballon rouge et bleu.")
            assertTrue(hear().size < 3)
            a.setText(text)
            val again = hear()
            assertEquals(text.split(" "), again.map { it.text })
            assertTrue(again[0].start > 2 * audio.size / 16000.0)
        }
    }

    @Test
    fun theWordBeingSaidBeforeItIsTold() {
        val audio = FloatArray(16000) + wav("speech.wav") + FloatArray(32000)
        Aligner(models, text, "fr").use { a ->
            assertNull(a.reading)
            val seen = mutableListOf<Reading>()
            for (i in audio.indices step 320) {
                val told = a.push(audio.copyOfRange(i, minOf(i + 320, audio.size)))
                a.reading?.let { if (it != seen.lastOrNull()) seen.add(it) }
                assertTrue(told.all { it.index <= a.reading!!.index })
            }
            assertEquals(seen.map { it.index }.distinct().sorted(), seen.map { it.index })
            assertEquals(Reading(8, "conseil."), seen.last())
        }
    }

    @Test
    fun whatAnAlignmentRefusesAndLoads() {
        assertEquals("lang.unsupported", assertThrows(AlkoveException::class.java) { align(models, FloatArray(16000), text, "xx") }.code)
        assertThrows(IllegalArgumentException::class.java) { Aligner(models, text, "en") }
        assertThrows(IllegalArgumentException::class.java) { AlignOptions(" … ", "fr") }
        assertEquals(listOf("cue", "spot", "spot-fr", "lex-fr"), Usage.ALIGN.names(false, false, listOf("fr")))
    }
}
