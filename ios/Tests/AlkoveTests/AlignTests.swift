@testable import Alkove
import Foundation
import XCTest

// a given text aligned on the voice that says it, on speech.wav (Common Voice, CC0)
final class AlignTests: XCTestCase {
    private let text = "Cet amendement porte sur la composition du Haut conseil."
    private var said: [String] { text.split(separator: " ").map(String.init) }
    private func models() throws -> Models { try Fixtures.load("spot", "lex", langs: ["fr"]) }

    func testARecordingGivesEveryWordWithItsTimes() throws {
        let (m, pcm) = (try models(), Fixtures.wav("speech.wav"))
        let words = try align(models: m, pcm: pcm, text: text, lang: "fr")
        XCTAssertEqual(words.map(\.text), said)
        XCTAssertEqual(words.map(\.index), Array(0 ... 8))
        XCTAssertTrue(words.allSatisfy { $0.start < $0.end && $0.end <= Double(pcm.count) / 16000 })
        XCTAssertEqual(words.map(\.start), words.map(\.start).sorted())
        let again = try align(models: m, pcm: try resample(pcm, from: 16000, to: 48000), text: text, lang: "fr", rate: 48000)
        XCTAssertEqual(again.count, 9)
        XCTAssertTrue(zip(words, again).allSatisfy { abs($0.start - $1.start) < 0.1 })
    }

    func testTheVoiceAlignedLiveThenAnotherText() throws {
        let audio = [Float](repeating: 0, count: 16000) + Fixtures.wav("speech.wav") + [Float](repeating: 0, count: 32000)
        let a = try Aligner(models: try models(), text: text, lang: "fr")
        let hear = { try stride(from: 0, to: audio.count, by: 320).flatMap { try a.push(Array(audio[$0 ..< min($0 + 320, audio.count)])) } }
        XCTAssertEqual(try hear().map(\.text), said)
        try a.setText("Les enfants jouent dans le jardin avec un ballon rouge et bleu.")
        XCTAssertLessThan(try hear().count, 3)
        try a.setText(text)
        let again = try hear()
        XCTAssertEqual(again.map(\.text), said)
        XCTAssertGreaterThan(again.first?.start ?? 0, 2 * Double(audio.count) / 16000)
    }

    func testTheWordBeingSaidBeforeItIsTold() throws {
        let audio = [Float](repeating: 0, count: 16000) + Fixtures.wav("speech.wav") + [Float](repeating: 0, count: 32000)
        let a = try Aligner(models: try models(), text: text, lang: "fr")
        XCTAssertNil(a.reading)
        var seen: [Reading] = []
        for i in stride(from: 0, to: audio.count, by: 320) {
            let told = try a.push(Array(audio[i ..< min(i + 320, audio.count)]))
            if let r = a.reading, r != seen.last { seen.append(r) }
            XCTAssertTrue(told.allSatisfy { $0.index <= seen.last?.index ?? -1 })
        }
        XCTAssertEqual(seen.map(\.index), Set(seen.map(\.index)).sorted())
        XCTAssertEqual(seen.last, Reading(index: 8, text: "conseil."))
    }

    func testWhatAnAlignmentRefusesAndLoads() throws {
        let m = try models()
        XCTAssertThrowsError(try align(models: m, pcm: [], text: text, lang: "xx")) { XCTAssertEqual(($0 as? AlkoveError)?.code, "lang.unsupported") }
        XCTAssertThrowsError(try Aligner(models: m, text: text, lang: "en"))
        XCTAssertThrowsError(try Aligner(models: m, text: " … ", lang: "fr"))
        XCTAssertEqual(Usage.align.names(voiceprint: false, typedWords: false, langs: ["fr"]), ["cue", "spot", "spot-fr", "lex-fr"])
    }
}
