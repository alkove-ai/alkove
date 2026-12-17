import type { Alk, Model, Session, Tensor } from '../engine/alk'
import { AlkoveError } from '../errors'
import type { Lang, ModelName } from '../manifest'
import { type AlignedWord, searchLangs } from './spot/spot'
import { Chain, type ChainOptions } from './chain'
import { compileCommandsNative, compileNative, type LearnerState, NativeAligner, NativeCoach, NativeEnroller, NativeLearner, NativeLex, NativeListener, NativePipeline, type NativePronunciation, NativeProcessor, NativeSpot, NativeTimbre, recordingPrint, transcriptNative, type Value, voiceprintOp } from './native'

export type StreamModel = 'focus' | 'cue'

export interface StreamNet {
  f32(name: string): Float32Array
  run(): void
  reset(): void
  release(): void
}

export interface Net {
  run(feeds: Record<string, Tensor>, wanted?: string[]): Record<string, Tensor>
  reset(): void
}

export type ProcessorOptions = { focus: { print?: unknown; sample?: unknown } | null; cue: boolean | null; normalize?: boolean; spot: unknown }

// kept in step with the core's `alone` (process.rs)
export function processorModels(options: ProcessorOptions): { focus: boolean; cue: boolean } {
  const focus = !!options.focus
  const alone = options.cue === false && !options.normalize && !!(options.focus?.print || options.focus?.sample)
  return { focus, cue: !alone && (focus || !!options.cue) }
}

export interface ProcessorCore {
  push(pcm: Float32Array): Record<string, unknown>
  end(): Record<string, unknown>
  release(): void
}

export interface TimbreCore {
  embed(pcm: Float32Array, source: string): Value
}

export interface LearnerCore {
  offer(timbre: TimbreCore, pcm: Float32Array): LearnerState & { accepted: number; rejected: number; restarted: boolean }
  progress(): number
  ready(): boolean
  voiceprint(raw?: boolean): Value
  forget(): void
  release(): void
}

export interface AlignerCore {
  push(pcm: Float32Array): void
  end(): AlignedWord[]
  release(): void
}

export interface CallEngine {
  processor(options: ProcessorOptions): ProcessorCore
  recordingPrint(pcm: Float32Array, options: Value): number[] | null
  lex(langs: readonly Lang[]): { phonemize(texts: string[], lang: string): NativePronunciation[][] }
  compile(text: string, lang: string[], chain?: string): { word: Value; warnings: Value[] }
  commands(spec: unknown, langs: readonly Lang[]): Value[]
  transcript(text: string, lang: Lang): Value
  aligner(transcript: Value, lang: Lang): AlignerCore
  timbre(): TimbreCore
  learner(source: string, start: Value): LearnerCore
}

// what the primitives run on: the wasm engine
export interface Engine {
  stream(model: StreamModel): StreamNet
  net(model: 'timbre', plan?: string): Net
  chain(opts?: ChainOptions): Chain
  // the core's processor, on the models its options need
  processor(options: ProcessorOptions): NativeProcessor
  recordingPrint(pcm: Float32Array, options: Value): number[] | null
  listener(words: Value[], context: string): NativeListener
  enroller(word: Value, takes: number, chain: string): NativeEnroller
  lex(langs: readonly Lang[]): NativeLex
  // Spot's bottom with these languages' tops, and languages its head chooses among without one
  spot(langs: readonly Lang[], heard?: readonly Lang[]): NativeSpot
  // a typed word with Lex, phonemes between slashes without
  compile(text: string, lang: string[], chain?: string): { word: Value; warnings: Value[] }
  // an app's commands, one compiled value per language
  commands(spec: unknown, langs: readonly Lang[]): Value[]
  // a text as Spot reads it, and a recording aligned on it
  transcript(text: string, lang: Lang): Value
  aligner(transcript: Value, lang: Lang): NativeAligner
  timbre(): NativeTimbre
  learner(source: string, start: Value): NativeLearner
  pipeline(options: { chain: unknown; words?: unknown[]; enroll?: unknown; [k: string]: unknown }): NativePipeline
  coach(reference: Value): NativeCoach
  voiceprint(op: Record<string, unknown>): Value
}

// one model per name (weights unpacked once), one session per stream: each keeps its own state
export class WasmEngine implements Engine, CallEngine {
  private models = new Map<ModelName, Model>()
  private calls = new Map<string, Session>()
  private lexer: NativeLex | null = null
  private spotter: NativeSpot | null = null
  private bare: NativeSpot | null = null
  private voices: NativeTimbre | null = null

  constructor(
    readonly alk: Alk,
    private bytes: (model: ModelName) => Uint8Array,
  ) {}

  has(model: ModelName): boolean {
    return this.models.has(model)
  }

  model(name: ModelName): Model {
    let m = this.models.get(name)
    if (!m) this.models.set(name, (m = this.alk.model(this.bytes(name))))
    return m
  }

  // a language's file, or models.missing: the caller loads the languages its words use
  private langModel(name: ModelName): Model {
    try {
      return this.model(name)
    } catch (e) {
      throw new AlkoveError('models.missing', `${name} was not loaded: load the languages the words use.`, e)
    }
  }

  stream(model: StreamModel): StreamNet {
    return this.model(model).session()
  }

  chain(opts?: ChainOptions): Chain {
    return new Chain(this.alk, this.model('focus'), this.model('cue'), opts)
  }

  processor(options: ProcessorOptions): NativeProcessor {
    const { focus, cue } = processorModels(options)
    const spot = options.spot ? this.bareSpot(searchLangs((options.spot as { words: unknown[] }).words ?? [])) : undefined
    const models = { focus: focus ? this.model('focus') : undefined, cue: cue ? this.model('cue') : undefined, spot, timbre: focus ? this.model('timbre') : undefined }
    return new NativeProcessor(this.alk, models, options as Value)
  }

  // the print Focus learns from a whole recording at 16 kHz, before running over it; null without enough speech
  recordingPrint(pcm: Float32Array, options: Value): number[] | null {
    return recordingPrint(this.alk, this.model('focus'), this.model('cue'), this.model('timbre'), pcm, options)
  }

  listener(words: Value[], context: string): NativeListener {
    return new NativeListener(this.alk, this.bareSpot(searchLangs(words)), words, context)
  }

  enroller(word: Value, takes: number, chain: string): NativeEnroller {
    return new NativeEnroller(this.alk, this.bareSpot(searchLangs([word])), word, takes, chain)
  }

  // one per engine, its languages added as they are asked for: its sessions are reused from word to word
  lex(langs: readonly Lang[]): NativeLex {
    for (const l of langs) {
      if (!this.lexer) this.lexer = new NativeLex(this.alk, this.langModel(`lex-${l}`))
      else this.lexer.add(this.langModel(`lex-${l}`))
    }
    if (!this.lexer) throw new AlkoveError('models.missing', 'Lex needs a language.')
    return this.lexer
  }

  // one per engine, as Lex: the core runs only the tops the words use; the language head joins once two languages are loaded and its file was sent
  spot(langs: readonly Lang[], heard: readonly Lang[] = []): NativeSpot {
    const s = this.tops((this.spotter ??= new NativeSpot(this.alk, this.model('cue'), this.model('spot'))), langs)
    s.addLangs(heard)
    if (!s.head && s.all.length > 1) {
      const head = this.sent('spot-lang')
      if (head) s.setLang(head)
    }
    return s
  }

  // without the language head: a processor, a listener or an enroller never takes the utterances it would keep
  private bareSpot(langs: readonly Lang[]): NativeSpot {
    return this.tops((this.bare ??= new NativeSpot(this.alk, this.model('cue'), this.model('spot'))), langs)
  }

  private tops(s: NativeSpot, langs: readonly Lang[]): NativeSpot {
    for (const l of langs) if (!s.langs.includes(l)) s.add(this.langModel(`spot-${l}`))
    return s
  }

  // a model the caller may not have sent: null then
  private sent(name: ModelName): Model | null {
    try {
      return this.model(name)
    } catch {
      return null
    }
  }

  // one per engine, as Lex
  timbre(): NativeTimbre {
    return (this.voices ??= new NativeTimbre(this.alk, this.model('timbre')))
  }

  learner(source: string, start: Value): NativeLearner {
    return new NativeLearner(this.alk, source, start)
  }

  // Spot comes with the options when they need it, else later through `pipeline.spot()`
  pipeline(options: { chain: unknown; words?: unknown[]; enroll?: unknown; [k: string]: unknown }): NativePipeline {
    const chain = !!options.chain
    const words = [...(options.words ?? []), ...(options.enroll ? [(options.enroll as { word: unknown }).word] : [])]
    const heard = (options.langs ?? []) as Lang[]
    const text = options.transcript as { lang: Lang } | null | undefined
    const tops = [...searchLangs(words), ...(text ? [text.lang] : [])]
    const spot = tops.length || heard.length ? this.spot(tops, heard) : undefined
    const p = new NativePipeline(this.alk, { focus: chain ? this.model('focus') : undefined, cue: chain || options.whispers ? this.model('cue') : undefined, spot }, options as Value)
    if (chain) p.timbre(this.model('timbre'))
    return p
  }

  coach(reference: Value): NativeCoach {
    return new NativeCoach(this.alk, reference)
  }

  voiceprint(op: Record<string, unknown>): Value {
    return voiceprintOp(this.alk, op)
  }

  compile(text: string, lang: string[], chain?: string): { word: Value; warnings: Value[] } {
    return compileNative(this.alk, /^\s*\/.+\/\s*$/.test(text) ? null : this.lex(lang as Lang[]), text, lang, chain)
  }

  commands(spec: unknown, langs: readonly Lang[]): Value[] {
    return compileCommandsNative(this.alk, this.lex(langs), spec, [...langs])
  }

  transcript(text: string, lang: Lang): Value {
    return transcriptNative(this.alk, this.lex([lang]), text, lang)
  }

  aligner(transcript: Value, lang: Lang): NativeAligner {
    return new NativeAligner(this.alk, this.bareSpot([lang]), transcript)
  }

  net(model: 'timbre', plan?: string): Net {
    const key = `${model} ${plan ?? ''}`
    let s = this.calls.get(key)
    if (!s) this.calls.set(key, (s = this.model(model).session(plan)))
    const session = s
    return { run: (feeds, wanted) => session.call(feeds, wanted), reset: () => session.reset() }
  }

  release(): void {
    this.lexer?.release()
    this.spotter?.release()
    this.bare?.release()
    this.voices?.release()
    this.lexer = null
    this.spotter = null
    this.bare = null
    this.voices = null
    for (const s of this.calls.values()) s.release()
    for (const m of this.models.values()) m.release()
    this.calls.clear()
    this.models.clear()
  }
}
