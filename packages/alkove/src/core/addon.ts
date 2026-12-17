import { VERSION } from '../engine.generated'
import { AlkoveError } from '../errors'
import type { Lang, ModelName } from '../manifest'
import type { AlignerCore, CallEngine, LearnerCore, ProcessorCore, ProcessorOptions, TimbreCore } from './engine'
import { processorModels } from './engine'
import { type CoreError, decode, encode, type LearnerState, type NativePronunciation, thrown, type Value } from './native'
import { type AlignedWord, searchLangs } from './spot/spot'

type Bytes = Uint8Array
interface AddonModel {
  readonly _model: never
}
interface AddonTimbre {
  embed(pcm: Float32Array, v: Bytes): Bytes
}
interface AddonLearner {
  offer(timbre: AddonTimbre, pcm: Float32Array): Bytes
  state(): Bytes
  voiceprint(raw: boolean): Bytes
  forget(): void
}
interface AddonLex {
  add(model: AddonModel): void
  phonemize(v: Bytes): Bytes
  commands(v: Bytes): Bytes
  transcript(v: Bytes): Bytes
}
interface AddonSpot {
  add(top: AddonModel): string
}
interface AddonProcessor {
  push(pcm: Float32Array): Bytes
  end(): Bytes
  release(): void
}
interface AddonAligner {
  push(pcm: Float32Array): void
  end(): Bytes
}
export interface Addon {
  info(): Bytes
  Model: new (bytes: Bytes) => AddonModel
  Timbre: new (model: AddonModel) => AddonTimbre
  Learner: new (v: Bytes) => AddonLearner
  Lex: new (model: AddonModel) => AddonLex
  Spot: new (cue: AddonModel, bottom: AddonModel) => AddonSpot
  Aligner: new (spot: AddonSpot, v: Bytes) => AddonAligner
  Processor: new (focus: AddonModel | null, cue: AddonModel | null, spot: AddonSpot | null, timbre: AddonModel | null, v: Bytes) => AddonProcessor
  compile(lex: AddonLex | null, v: Bytes): Bytes
  voiceprint(v: Bytes): Bytes
  recordingPrint(focus: AddonModel, cue: AddonModel, timbre: AddonModel, pcm: Float32Array, v: Bytes): Bytes
}

export function addonPackage(): string {
  const { platform, arch } = process
  const report = platform === 'linux' ? (process.report?.getReport() as { header?: { glibcVersionRuntime?: string } } | undefined) : undefined
  const libc = platform !== 'linux' ? '' : report?.header?.glibcVersionRuntime ? '-gnu' : '-musl'
  return `@alkove/node-${platform}-${arch}${libc}`
}

export async function loadAddon(): Promise<Addon | null> {
  const { createRequire } = await import('node:module')
  const require = createRequire(import.meta.url)
  const name = addonPackage()
  try {
    // another release's addon: its core may read these options otherwise
    if ((require(`${name}/package.json`) as { version: string }).version !== VERSION) return null
    return require(name) as Addon
  } catch {
    return null
  }
}

function rethrow(e: unknown): never {
  const m = e instanceof Error ? e.message : ''
  if (m.startsWith('{')) throw thrown(JSON.parse(m) as CoreError)
  throw e
}

function call<T = Value>(f: () => Bytes): T {
  let b: Bytes
  try {
    b = f()
  } catch (e) {
    rethrow(e)
  }
  return decode(b) as T
}

function make<T>(f: () => T): T {
  try {
    return f()
  } catch (e) {
    rethrow(e)
  }
}

class NodeTimbre implements TimbreCore {
  constructor(readonly t: AddonTimbre) {}

  embed(pcm: Float32Array, source: string): Value {
    return call(() => this.t.embed(pcm, encode({ source })))
  }
}

class NodeLearner implements LearnerCore {
  constructor(private l: AddonLearner) {}

  offer(timbre: NodeTimbre, pcm: Float32Array) {
    return call<LearnerState & { accepted: number; rejected: number; restarted: boolean }>(() => this.l.offer(timbre.t, pcm))
  }

  progress(): number {
    return call<LearnerState>(() => this.l.state()).progress
  }

  ready(): boolean {
    return call<LearnerState>(() => this.l.state()).ready
  }

  voiceprint(raw = false): Value {
    return call(() => this.l.voiceprint(raw))
  }

  forget(): void {
    this.l.forget()
  }

  release(): void {}
}

class NodeProcessor implements ProcessorCore {
  constructor(private p: AddonProcessor) {}

  push(pcm: Float32Array): Record<string, unknown> {
    return call(() => this.p.push(pcm))
  }

  end(): Record<string, unknown> {
    return call(() => this.p.end())
  }

  release(): void {
    this.p.release()
  }
}

class NodeAligner implements AlignerCore {
  constructor(private a: AddonAligner) {}

  push(pcm: Float32Array): void {
    make(() => this.a.push(pcm))
  }

  end(): AlignedWord[] {
    return call(() => this.a.end())
  }

  release(): void {}
}

export class NodeEngine implements CallEngine {
  private models = new Map<ModelName, AddonModel>()
  private lexer: AddonLex | null = null
  private bare: { s: AddonSpot; langs: string[] } | null = null
  private voices: NodeTimbre | null = null

  constructor(
    private addon: Addon,
    private bytes: (model: ModelName) => Uint8Array | undefined,
  ) {}

  private model(name: ModelName): AddonModel {
    let m = this.models.get(name)
    if (!m) {
      const b = this.bytes(name)
      if (!b) throw new Error(`${name} was not loaded`)
      this.models.set(name, (m = make(() => new this.addon.Model(b))))
    }
    return m
  }

  private langModel(name: ModelName): AddonModel {
    try {
      return this.model(name)
    } catch (e) {
      throw new AlkoveError('models.missing', `${name} was not loaded: load the languages the words use.`, e)
    }
  }

  processor(options: ProcessorOptions): ProcessorCore {
    const { focus, cue } = processorModels(options)
    const spot = options.spot ? this.bareSpot(searchLangs((options.spot as { words: unknown[] }).words ?? [])) : null
    const m = (on: boolean, name: ModelName) => (on ? this.model(name) : null)
    return new NodeProcessor(make(() => new this.addon.Processor(m(focus, 'focus'), m(cue, 'cue'), spot, m(focus, 'timbre'), encode(options))))
  }

  recordingPrint(pcm: Float32Array, options: Value): number[] | null {
    const p = call<Float32Array | null>(() => this.addon.recordingPrint(this.model('focus'), this.model('cue'), this.model('timbre'), pcm, encode(options)))
    return p ? Array.from(p) : null
  }

  private bareSpot(langs: readonly Lang[]): AddonSpot {
    const b = (this.bare ??= { s: make(() => new this.addon.Spot(this.model('cue'), this.model('spot'))), langs: [] })
    for (const l of langs) if (!b.langs.includes(l)) b.langs.push(make(() => b.s.add(this.langModel(`spot-${l}`))))
    return b.s
  }

  lex(langs: readonly Lang[]): { phonemize(texts: string[], lang: string): NativePronunciation[][] } {
    const lexer = this.lexWith(langs)
    return { phonemize: (texts, lang) => call(() => lexer.phonemize(encode({ texts, lang }))) }
  }

  private lexWith(langs: readonly Lang[]): AddonLex {
    for (const l of langs) {
      const m = this.langModel(`lex-${l}`)
      if (!this.lexer) this.lexer = make(() => new this.addon.Lex(m))
      else make(() => this.lexer!.add(m))
    }
    if (!this.lexer) throw new AlkoveError('models.missing', 'Lex needs a language.')
    return this.lexer
  }

  compile(text: string, lang: string[], chain?: string): { word: Value; warnings: Value[] } {
    const lexer = /^\s*\/.+\/\s*$/.test(text) ? null : this.lexWith(lang as Lang[])
    return call(() => this.addon.compile(lexer, encode({ text, lang, chain })))
  }

  commands(spec: unknown, langs: readonly Lang[]): Value[] {
    const lexer = this.lexWith(langs)
    return call(() => lexer.commands(encode({ spec, langs })))
  }

  transcript(text: string, lang: Lang): Value {
    const lexer = this.lexWith([lang])
    return call(() => lexer.transcript(encode({ text, lang })))
  }

  aligner(transcript: Value, lang: Lang): AlignerCore {
    const spot = this.bareSpot([lang])
    return new NodeAligner(make(() => new this.addon.Aligner(spot, encode(transcript))))
  }

  timbre(): NodeTimbre {
    return (this.voices ??= new NodeTimbre(make(() => new this.addon.Timbre(this.model('timbre')))))
  }

  learner(source: string, start: Value): LearnerCore {
    return new NodeLearner(make(() => new this.addon.Learner(encode({ source, start }))))
  }
}
