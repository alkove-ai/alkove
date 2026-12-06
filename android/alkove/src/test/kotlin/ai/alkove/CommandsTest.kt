package ai.alkove

import ai.alkove.Fixtures.wav
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

// closed-list commands and each utterance's language, on speech.wav (Common Voice, CC0: « Cet amendement porte sur la composition du Haut conseil. »)
class CommandsTest {
    private val models by lazy { Fixtures.load("spot", "lex", langs = listOf("fr", "en")) }
    private val lex by lazy { Lex(models) }

    private val spec =
        mapOf(
            "commands" to listOf(
                mapOf("id" to "amend", "phrases" to mapOf("fr" to listOf("cet amendement porte sur la composition du haut conseil"), "en" to listOf("this amendment is about the high council"))),
                mapOf("id" to "timer", "phrases" to mapOf("fr" to listOf("mets un minuteur de {number} minutes"), "en" to listOf("set a timer for {number} minutes"))),
                mapOf("id" to "light", "phrases" to mapOf("fr" to listOf("allume la lumière du {room}"))),
            ),
            "lists" to mapOf("room" to mapOf("fr" to listOf("salon", "bureau"))),
        )

    @Test
    fun commandsCompilePerLanguageWithTheirSlots() {
        val (fr, en) = lex.commands(spec, listOf("fr", "en"))
        assertEquals(listOf("fr", "en"), listOf(fr["lang"], en["lang"]))
        assertEquals(listOf("amend", "timer", "light"), fr["commands"].arr().map { it.obj()["id"] })
        assertEquals(listOf("amend", "timer"), en["commands"].arr().map { it.obj()["id"] })
        val timer = fr["commands"].arr()[1].obj()["phrases"].arr()
        assertEquals(99, timer.size)
        assertEquals(6.0, (timer[5].obj()["slots"].arr()[0].obj()["number"] as Number).toDouble(), 0.0)
    }

    @Test
    fun theInputsEventsOfCommandsAndLanguages() {
        val c = eventOf(mapOf("type" to "command", "id" to "timer", "phrase" to "mets un minuteur de 6 minutes", "slots" to mapOf("number" to 6.0), "score" to -1.1, "gap" to 0.4, "lang" to "fr", "start" to 1.0, "end" to 3.5))
        assertEquals(Event.Command("timer", "mets un minuteur de 6 minutes", mapOf("number" to 6.0), -1.1, 0.4, "fr", 1.0, 3.5), c)
        assertEquals(Event.Language("fr", 0.98, 1.0, 3.5), eventOf(mapOf("type" to "language", "lang" to "fr", "p" to 0.98, "start" to 1.0, "end" to 3.5)))
        assertEquals(listOf("cue", "spot", "spot-fr"), spotNames(listOf("fr")))
        assertEquals(listOf("cue", "spot", "spot-fr", "spot-en", "spot-lang"), spotNames(listOf("fr", "en")))
    }

    @Test
    fun anUtteranceGivesItsLanguageAndItsCommand() {
        Listener(models, emptyList(), commands = lex.commands(spec, listOf("fr"))).use { l ->
            l.push(wav("speech.wav") + FloatArray(32000))
            val events = l.events()
            assertEquals(listOf("language", "command"), events.map { it["type"] })
            assertEquals("fr", events[0]["lang"])
            assertEquals("amend", events[1]["id"])
            assertTrue(l.events().isEmpty())
        }
    }

    @Test
    fun theLanguageHeadAloneGivesEachUtterancesLanguage() {
        assertEquals(listOf("cue", "spot", "spot-lang"), Models.expand(listOf("spot-lang"), listOf("fr", "en")))
        Listener(Fixtures.load("spot-lang", langs = listOf("fr", "en")), emptyList()).use { l ->
            l.push(wav("speech.wav") + FloatArray(32000))
            assertEquals(listOf("language" to "fr"), l.events().map { it["type"] to it["lang"] })
        }
    }

    @Test
    fun preloadAndCachedCountWhatAnInputWithLangsLoads() {
        assertEquals(listOf("focus", "cue", "timbre", "spot", "spot-lang"), Usage.AGENT.names(false, false, listOf("fr", "en")))
        assertEquals(listOf("focus", "cue", "timbre"), Usage.AGENT.names(false, false, listOf("fr")))
    }

    @Test
    fun preloadAndCachedCountAnAgentsWakeWordsAsTheInputLoadsThem() {
        assertEquals(listOf("focus", "cue", "timbre", "spot", "spot-fr", "lex-fr"), Usage.AGENT.names(false, false, wake = WakeWords(listOf("hey alkove"), "fr")))
        assertEquals(listOf("focus", "cue", "timbre", "spot", "spot-fr", "spot-lang", "lex-fr"), Usage.AGENT.names(false, false, listOf("en"), WakeWords(listOf("hey alkove"), "fr")))
        val word = lex.let { compile("hey alkove", listOf("fr", "en"), it) }
        assertEquals(listOf("focus", "cue", "timbre", "spot", "spot-fr", "spot-en", "spot-lang"), Usage.AGENT.names(false, false, wake = WakeWords(listOf(word))))
    }
}
