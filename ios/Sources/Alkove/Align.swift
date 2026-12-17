import AlkoveFFI
import Foundation

/// A word of a given text and when it was said, in seconds; `index` counts the text's pieces between spaces.
public struct AlignedWord: Equatable, Sendable {
    public let index: Int
    public let text: String
    public let start: Double
    public let end: Double

    public init(index: Int, text: String, start: Double, end: Double) {
        self.index = index
        self.text = text
        self.start = start
        self.end = end
    }

    init(_ v: Value) {
        self.init(index: Int(v["index"]?.num ?? 0), text: v["text"]?.str ?? "", start: v["start"]?.num ?? 0, end: v["end"]?.num ?? 0)
    }
}

/// The word of a given text being said; `index` counts the text's pieces between spaces.
public struct Reading: Equatable, Sendable {
    public let index: Int
    public let text: String

    public init(index: Int, text: String) {
        self.index = index
        self.text = text
    }

    init(_ v: Value) {
        self.init(index: Int(v["index"]?.num ?? 0), text: v["text"]?.str ?? "")
    }
}

// the text as Spot reads it
func transcript(_ models: Models, _ text: String, _ lang: String) throws -> Value {
    try checkLangs([lang])
    let lex = try Lex(models: models)
    return try lex.lock { try Native.value(.obj([("text", .str(text)), ("lang", .str(lang))])) { p, n, e in alk_transcript(lex.handle.ptr, p, n, e) } } ?? .null
}

private func need(_ models: Models, _ lang: String) throws {
    try checkLangs([lang])
    if !models.contains("spot-\(lang)") || !models.contains("lex-\(lang)") {
        throw AlkoveError(.argument, "", "\(lang) not loaded: Models.load([\"spot\", \"lex\"], langs: [\"\(lang)\"])")
    }
}

/// A whole recording and the text said in it, in its order: when each word was said. `models`: `Models.load(["spot", "lex"], langs: [lang])`.
public func align(models: Models, pcm: [Float], text: String, lang: String, rate: Int = Alkove.rate) throws -> [AlignedWord] {
    try need(models, lang)
    let t = try transcript(models, text, lang).encoded()
    let x = rate != Alkove.rate ? try resample(pcm, from: rate, to: Alkove.rate) : pcm
    let spot = try models.spotPtr()
    return try models.pinned {
        try Native.floats(x) { xp, xn in try Native.bytes(t) { p, n in try Native.needed(Native.call { alk_align(spot, xp, xn, p, n, $0) }) } }.arr.map(AlignedWord.init)
    }
}

/// The voice aligned as it comes on the text it reads, on 16 kHz audio of any block size: each word told once it was said. It follows a reader who skips, repeats or starts again, and says nothing on other speech. `AlignInput` does it on the microphone.
public final class Aligner: @unchecked Sendable {
    private let handle: Handle
    private let models: Models
    private let lang: String
    private let lock = Lock()

    /// `models`: `Models.load(["spot", "lex"], langs: [lang])`.
    public init(models: Models, text: String, lang: String) throws {
        try need(models, lang)
        self.models = models
        self.lang = lang
        let a = Value.obj([("words", .arr([])), ("transcript", try transcript(models, text, lang))])
        let spot = try models.spotPtr()
        handle = try models.pinned {
            try Handle(Native.bytes(a.encoded()) { p, n in try Native.call { alk_listener_new(spot, p, n, $0) } }) { alk_listener_free($0) }
        }
    }

    /// The words this audio completes, in seconds of audio pushed.
    public func push(_ pcm: [Float]) throws -> [AlignedWord] {
        try lock {
            _ = try Native.floats(pcm) { p, n in try Native.needed(Native.call { alk_listener_push(handle.ptr, p, n, $0) }) }
            return try Native.needed(Native.call { alk_listener_said(handle.ptr, $0) }).arr.map(AlignedWord.init)
        }
    }

    public func push(_ pcm: [Int16]) throws -> [AlignedWord] { try push(samples(pcm)) }

    /// The word being said, as soon as its first sounds are heard: the one to show. It stays there when the reader stops; nil before the first one.
    public var reading: Reading? {
        let v = lock { try? Native.needed(Native.call { alk_listener_reading(handle.ptr, $0) }) }
        return v.flatMap { $0.isNull ? nil : Reading($0) }
    }

    /// Another text in the same language, or the same from its beginning, from the next frame on.
    public func setText(_ text: String) throws {
        let t = try transcript(models, text, lang).encoded()
        try lock { try Native.bytes(t) { p, n in try Native.call { alk_listener_transcript(handle.ptr, p, n, $0) } } }
    }
}

/// What an `AlignInput` aligns the voice on: the text the user reads, in one of Lex's languages.
public struct AlignOptions: Sendable {
    public var text: String
    public var lang: String

    public init(text: String, lang: String) {
        self.text = text
        self.lang = lang
    }

    static func read(_ text: String, _ lang: String) async throws -> Value {
        try checkLangs([lang])
        return try transcript(try await Alkove.models(["lex-\(lang)"]), text, lang)
    }
}

/// The microphone aligned on a text: the word being said on `reading`, each one once it was said on `words`; `events` gives the mode, the status and the diagnostics.
public final class AlignInput: AlkoveInput, @unchecked Sendable {
    /// The words said, in seconds from the start, for one consumer: they wait for it, up to a thousand.
    public let words: AsyncStream<AlignedWord>
    /// The word being said, as soon as its first sounds are heard: the one to show, for one consumer. It stays there when the reader stops; the last one waits for it.
    public let reading: AsyncStream<Reading>
    private let said: AsyncStream<AlignedWord>.Continuation
    private let now: AsyncStream<Reading>.Continuation
    private let mine = Lock()
    private var lang: String
    private var asked = 0

    init(transcript: Value, source: AudioSource) {
        lang = transcript["lang"]?.str ?? ""
        var c: AsyncStream<AlignedWord>.Continuation!
        words = AsyncStream(bufferingPolicy: .bufferingNewest(1024)) { c = $0 }
        said = c
        var r: AsyncStream<Reading>.Continuation!
        reading = AsyncStream(bufferingPolicy: .bufferingNewest(1)) { r = $0 }
        now = r
        super.init(source: source)
        startTranscript(transcript)
    }

    override func models() -> [String] { ["spot"] }
    override func spotLangs() -> [String] { [mine { lang }] }
    override func spots() -> Bool { true }
    override func pipelineOptions() -> Value { .obj([("chain", nil)]) }
    override func aligned(_ w: AlignedWord) { said.yield(w) }
    override func reads(_ r: Reading) { now.yield(r) }

    /// Another text, or the same from its beginning: the words said from now on are its own.
    public func setText(_ text: String, lang: String? = nil) async throws {
        let (n, l) = mine { () -> (Int, String) in
            asked += 1
            return (asked, lang ?? self.lang)
        }
        let t = try await AlignOptions.read(text, l)
        // a later setText() already took over
        let mineStill = mine { () -> Bool in
            if n == asked { self.lang = l }
            return n == asked
        }
        if mineStill { alignOn(t) }
    }

    override public func close() {
        super.close()
        said.finish()
        now.finish()
    }

    /// Opens the microphone (asking for it the first time) and starts; the models load in the background.
    public static func start(_ options: AlignOptions) async throws -> AlignInput {
        let t = try await AlignOptions.read(options.text, options.lang)
        guard await Mic.permission() else { throw AlkoveError(code: "mic.denied", message: "The microphone is not allowed: NSMicrophoneUsageDescription, and the user's yes.") }
        return try start(transcript: t, source: Mic(echoCancellation: false))
    }

    static func start(transcript: Value, source: AudioSource) throws -> AlignInput {
        let i = AlignInput(transcript: transcript, source: source)
        try i.start()
        return i
    }
}
