@testable import Alkove
import XCTest

final class NativeTests: XCTestCase {
    func testInfo() {
        XCTAssertEqual(Alkove.version.split(separator: ".").prefix(2), (Alkove.info["version"]?.str ?? "").split(separator: ".").prefix(2), "the core's minor")
        let langs = ["fr", "en", "es", "pt", "it", "ca", "ro", "de", "nl", "pl", "sv"]
        XCTAssertEqual(Models.all, ["focus", "cue", "spot"] + langs.map { "spot-\($0)" } + ["spot-lang", "timbre"] + langs.map { "lex-\($0)" })
        XCTAssertEqual(try Models.expand(["spot", "lex", "cue"], langs: ["fr", "de"]), ["cue", "spot", "spot-fr", "spot-de", "spot-lang", "lex-fr", "lex-de"])
    }

    func testErrorsReachSwift() {
        XCTAssertThrowsError(try Json.parse("{\"a\":")) { e in
            XCTAssertEqual(e as? AlkoveError, AlkoveError(.argument, "", "JSON: unexpected end"))
        }
    }

    func testValuesRoundTrip() throws {
        let v: Value = .obj([("a", 1.5), ("b", .arr(["x", nil, true])), ("f", .floats([0.25, -1])), ("d", .bytes(Data([1, 2, 3])))])
        XCTAssertEqual(try Value.decode(v.encoded()), v)
    }

    func testEachNameOnceInItsFirstPlace() {
        XCTAssertEqual(Models.unique(["focus", "cue", "focus", "spot", "cue"]), ["focus", "cue", "spot", "timbre"])
    }
}
