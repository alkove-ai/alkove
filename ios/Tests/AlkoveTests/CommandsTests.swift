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
}
