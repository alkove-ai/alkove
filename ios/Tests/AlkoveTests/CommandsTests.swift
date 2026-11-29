@testable import Alkove
import Foundation
import XCTest

// closed-list commands and each utterance's language, on speech.wav (Common Voice, CC0: « Cet amendement porte sur la composition du Haut conseil. »)
final class CommandsTests: XCTestCase {
    private static var shared: (Models, Lex)?

    private func models() throws -> (Models, Lex) {
        if let s = CommandsTests.shared { return s }
        let m = try Fixtures.load("spot", "lex", langs: ["fr", "en"])
        let s = (m, try Lex(models: m))
        CommandsTests.shared = s
        return s
    }

    private let spec = Value.obj([
        ("commands", .arr([
            .obj([("id", .str("amend")), ("phrases", .obj([("fr", .arr([.str("cet amendement porte sur la composition du haut conseil")])), ("en", .arr([.str("this amendment is about the high council")]))]))]),
            .obj([("id", .str("timer")), ("phrases", .obj([("fr", .arr([.str("mets un minuteur de {number} minutes")])), ("en", .arr([.str("set a timer for {number} minutes")]))]))]),
            .obj([("id", .str("light")), ("phrases", .obj([("fr", .arr([.str("allume la lumière du {room}")]))]))]),
        ])),
        ("lists", .obj([("room", .obj([("fr", .arr([.str("salon"), .str("bureau")]))]))])),
    ])

    func testCommandsCompilePerLanguageWithTheirSlots() throws {
        let lex = try models().1
        let c = try lex.commands(spec, langs: ["fr", "en"])
        XCTAssertEqual(c.map { $0["lang"]?.str }, ["fr", "en"])
        XCTAssertEqual(c[0]["commands"]?.arr.map { $0["id"]?.str }, ["amend", "timer", "light"])
        XCTAssertEqual(c[1]["commands"]?.arr.map { $0["id"]?.str }, ["amend", "timer"])
        let timer = c[0]["commands"]?.arr[1]["phrases"]?.arr ?? []
        XCTAssertEqual(timer.count, 99)
        XCTAssertEqual(timer[5]["slots"]?.arr[0]["number"]?.num, 6)
    }

    func testTheInputsEventsOfCommandsAndLanguages() throws {
        let v = Value.obj([("type", .str("command")), ("id", .str("timer")), ("phrase", .str("mets un minuteur de 6 minutes")), ("slots", .obj([("number", .num(6))])), ("score", .num(-1.1)), ("gap", .num(0.4)), ("lang", .str("fr")), ("start", .num(1)), ("end", .num(3.5))])
        guard case let .command(c)? = eventOf(v) else { return XCTFail("a command") }
        XCTAssertEqual([c.id, c.phrase, c.lang], ["timer", "mets un minuteur de 6 minutes", "fr"])
        XCTAssertEqual(c.slots["number"]?.num, 6)
        XCTAssertEqual([c.gap, c.start, c.end], [0.4, 1, 3.5])
        guard case let .language(l)? = eventOf(.obj([("type", .str("language")), ("lang", .str("fr")), ("p", .num(0.98)), ("start", .num(1)), ("end", .num(3.5))])) else { return XCTFail("a language") }
        XCTAssertEqual(l, LanguageEvent(lang: "fr", p: 0.98, start: 1, end: 3.5))
        XCTAssertEqual(spotNames(["fr"]), ["cue", "spot", "spot-fr"])
        XCTAssertEqual(spotNames(["fr", "en"]), ["cue", "spot", "spot-fr", "spot-en", "spot-lang"])
    }

    func testAnUtteranceGivesItsLanguageAndItsCommand() throws {
        let (m, lex) = try models()
        let l = try Listener(models: m, words: [], commands: try lex.commands(spec, langs: ["fr"]))
        _ = try l.push(Fixtures.wav("speech.wav") + [Float](repeating: 0, count: 32000))
        let events = try l.events()
        XCTAssertEqual(events.map { $0["type"]?.str }, ["language", "command"])
        XCTAssertEqual(events[0]["lang"]?.str, "fr")
        XCTAssertEqual(events[1]["id"]?.str, "amend")
        XCTAssertTrue(try l.events().isEmpty)
    }

    func testTheLanguageHeadAloneGivesEachUtterancesLanguage() throws {
        XCTAssertEqual(try Models.expand(["spot-lang"], langs: ["fr", "en"]), ["cue", "spot", "spot-lang"])
        let l = try Listener(models: try Fixtures.load("spot-lang", langs: ["fr", "en"]), words: [])
        _ = try l.push(Fixtures.wav("speech.wav") + [Float](repeating: 0, count: 32000))
        XCTAssertEqual(try l.events().map { [$0["type"]?.str, $0["lang"]?.str] }, [["language", "fr"]])
    }

    func testPreloadAndCachedCountWhatAnInputWithLangsLoads() {
        XCTAssertEqual(Usage.agent.names(voiceprint: false, typedWords: false, langs: ["fr", "en"]), ["focus", "cue", "timbre", "spot", "spot-lang"])
        XCTAssertEqual(Usage.call.names(voiceprint: false, typedWords: false, langs: ["fr"]), ["focus", "cue", "timbre"])
    }

    func testPreloadAndCachedCountAnAgentsWakeWordsAsTheInputLoadsThem() throws {
        XCTAssertEqual(Usage.agent.names(voiceprint: false, typedWords: false, wake: WakeWords(words: ["hey alkove"], lang: "fr")), ["focus", "cue", "timbre", "spot", "spot-fr", "lex-fr"])
        XCTAssertEqual(Usage.agent.names(voiceprint: false, typedWords: false, wake: WakeWords(words: ["/ɛ alkɔv/"], lang: ["fr", "en"])), ["focus", "cue", "timbre", "spot", "spot-fr"])
        XCTAssertEqual(Usage.agent.names(voiceprint: false, typedWords: false, langs: ["en"], wake: WakeWords(words: ["hey alkove"], lang: "fr")), ["focus", "cue", "timbre", "spot", "spot-fr", "spot-lang", "lex-fr"])
        let word = try compile("hey alkove", lang: ["fr", "en"], lex: try models().1)
        XCTAssertEqual(Usage.agent.names(voiceprint: false, typedWords: false, wake: WakeWords(words: [word])), ["focus", "cue", "timbre", "spot", "spot-fr", "spot-en", "spot-lang"])
    }
}
