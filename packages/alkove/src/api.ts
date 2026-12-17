import { Lex as LexCore, type Pronunciation } from './core/lex'
import { type AlignedWord, type Chain, type CommandSpec, type CommandsJSON, type CompileOptions, searchLangs, type TranscriptJSON, type Word, type WordJSON, wordOf } from './core/spot/spot'
import { Enrollment, type EnrollTarget } from './recipes/enroll'
import { type CommonOptions, createEnrollInput } from './recipes/input'
import { type Center, type Level, type Source, Timbre as TimbreCore, Voiceprint, type VoiceprintJSON } from './core/timbre'
import { Resampler } from './dsp/resample'
import { decodeWav, encodeWav } from './dsp/wav'
import { AlkoveError } from './errors'
import { configure, isCached, onDiag, type Progress } from './loader'
import { ENGINE_WASM, type Lang, lexModels, type ModelName, MODELS, RATE, spotModels } from './manifest'
import { printOf, type ProcessOptions, type ProcessPart, type ProcessResult, type VoiceprintInput, withVoice } from './process'
import { micPermission, supported } from './recipes/mic'
import type { CallName } from './runtime/calls'
import { Host } from './runtime/host'

const isNode = () => typeof process !== 'undefined' && !!process.versions?.node && typeof window === 'undefined'

interface Backend {
  call<T>(name: CallName, args: unknown[], transfer?: Transferable[], onProgress?: (p: { done: number; total: number }) => void): Promise<T>
  // keeps the worker that holds a learner's or a stream's state; what it returns lets it go
  hold(): () => void
}

let ids = 0

let node: Promise<import('./runtime/node').NodeBackend> | null = null

// the background worker in a browser, the caller's thread in Node
async function backend(models: ModelName[], onProgress?: (p: Progress) => void): Promise<Backend> {
  if (isNode()) {
    const nb = await (node ??= import('./runtime/node').then((m) => new m.NodeBackend()))
    await nb.ready(models)
    return { call: async <T>(name: CallName, args: unknown[], _t?: Transferable[], progress?: (p: { done: number; total: number }) => void) => (nb.calls[name] as (...a: unknown[]) => T)(...args, progress), hold: () => () => {} }
  }
  const host = Host.get()
  await host.models('background', models, onProgress)
  // asked again at each call: the worker is closed once no input is left, and comes back on the next call
  return { call: async <T>(name: CallName, args: unknown[], transfer: Transferable[] = [], progress?: (p: { done: number; total: number }) => void) => (await host.models('background', models)).call<T>(name, args, transfer, progress), hold: () => host.hold() }
}

export type Usage = 'call' | 'agent' | 'wake' | 'align' | 'whisper'

export interface UsageOptions {
  voiceprint?: boolean
  typedWords?: boolean
  // a wake listener's: the languages of its words, Spot's top for each; an aligner's: its text's, with Lex; an agent's or a call's: its `langs`, Spot's bottom and language head for two or more; Lex for each with typedWords
  langs?: Lang[]
  // an agent's wake words, as createAgentInput takes them: their tops, the head with two languages, Lex for a typed word
  wake?: { words: readonly (Word | WordJSON | string)[]; lang?: Lang | Lang[] }
}

// the tops an agent's wake words are searched in, and the Lex its typed words are compiled with, as the input loads them
function wakeLangs(wake: NonNullable<UsageOptions['wake']>): { tops: Lang[]; lex: Lang[] } {
  const langs = wake.lang === undefined ? [] : typeof wake.lang === 'string' ? [wake.lang] : [...wake.lang]
  const tops = new Set<Lang>()
  let lexed = false
  for (const w of wake.words) {
    if (typeof w !== 'string' || w.trimStart().startsWith('{')) for (const l of searchLangs([wordOf(w).toJSON()])) tops.add(l)
    else if (/^\s*\/.+\/\s*$/.test(w)) langs.slice(0, 1).forEach((l) => tops.add(l))
    else {
      lexed = true
      langs.forEach((l) => tops.add(l))
    }
  }
  return { tops: [...tops], lex: lexed ? langs : [] }
}

export function modelsFor(usage: Usage, o: UsageOptions = {}): ModelName[] {
  // one text, one language at a time: no language head
  if (usage === 'align') return [...spotModels(o.langs ?? []).filter((n) => n !== 'spot-lang'), ...lexModels(o.langs ?? [])]
  if (usage === 'whisper') return ['cue']
  if (usage === 'wake') {
    const m: ModelName[] = spotModels(o.langs ?? [])
    if (o.voiceprint) m.push('timbre')
    if (o.typedWords) m.push(...lexModels(o.langs ?? []))
    return m
  }
  const w = usage === 'agent' && o.wake ? wakeLangs(o.wake) : { tops: [], lex: [] }
  const langs = o.langs ?? []
  const two = new Set([...w.tops, ...langs]).size > 1
  const m: ModelName[] = ['focus', 'cue', 'timbre', ...(w.tops.length || (langs.length && two) ? spotModels(w.tops) : []), ...(two ? (['spot-lang'] as const) : [])]
  if (o.typedWords) m.push(...lexModels(langs))
  m.push(...lexModels(w.lex))
  return [...new Set(m)]
}

export type ProcessInput = Blob | ArrayBuffer | Uint8Array | AudioBuffer | { pcm: Float32Array; rate: number }

async function decode(input: ProcessInput): Promise<Float32Array> {
  if ('pcm' in input && 'rate' in input) return Resampler.all(input.pcm, input.rate, RATE)
  if (typeof AudioBuffer !== 'undefined' && input instanceof AudioBuffer) return Resampler.all(mono(input), input.sampleRate, RATE)
  const bytes = typeof Blob !== 'undefined' && input instanceof Blob ? new Uint8Array(await input.arrayBuffer()) : input instanceof Uint8Array ? input : new Uint8Array(input as ArrayBuffer)
  if (String.fromCharCode(...bytes.subarray(0, 4)) === 'RIFF') {
    const { pcm, rate } = decodeWav(bytes)
    return Resampler.all(pcm, rate, RATE)
  }
  if (typeof OfflineAudioContext === 'undefined') throw new AlkoveError('browser.unsupported', 'Outside a browser only WAV is decoded: decode the file and pass { pcm, rate }.')
  const ctx = new OfflineAudioContext(1, 1, 44100)
  const buf = await ctx.decodeAudioData(bytes.slice().buffer)
  return Resampler.all(mono(buf), buf.sampleRate, RATE)
}

function mono(buf: AudioBuffer): Float32Array {
  if (buf.numberOfChannels === 1) return buf.getChannelData(0).slice()
  const out = new Float32Array(buf.length)
  for (let c = 0; c < buf.numberOfChannels; c++) {
    const d = buf.getChannelData(c)
    for (let i = 0; i < out.length; i++) out[i]! += d[i]! / buf.numberOfChannels
  }
  return out
}

export interface AlignOptions {
  // what is said in the recording, in its order; a word's `index` counts the pieces between spaces
  text: string
  lang: Lang
  onProgress?: (p: { done: number; total: number }) => void
  signal?: AbortSignal
}

export const Alkove = {
  configure,
  stream,
  supported,
  micPermission,
  onDiag,

  // a settings or onboarding screen: everything a usage needs, downloaded and compiled ahead
  async preload(usage: Usage, opts: UsageOptions & { onProgress?: (p: Progress) => void } = {}): Promise<void> {
    const names = modelsFor(usage, opts)
    if (isNode()) {
      await backend(names)
      return
    }
    const host = Host.get()
    const rt = names.filter((n) => n !== 'timbre' && !n.startsWith('lex-'))
    const bg = names.filter((n) => n === 'timbre' || n.startsWith('lex-'))
    const parts = [{ loaded: 0, total: 0 }, { loaded: 0, total: 0 }]
    const part = (i: number) => (p: Progress) => {
      parts[i] = p
      opts.onProgress?.({ loaded: parts[0]!.loaded + parts[1]!.loaded, total: parts[0]!.total + parts[1]!.total })
    }
    await Promise.all([host.models('realtime', rt, part(0)), bg.length ? host.models('background', bg, part(1)) : null])
  },

  // true when everything is already here: works offline
  async cached(usage: Usage, opts: UsageOptions = {}): Promise<boolean> {
    const files = [ENGINE_WASM, ...modelsFor(usage, opts).map((n) => MODELS[n])]
    return (await Promise.all(files.map(isCached))).every(Boolean)
  },

  // a file, faster than real time, in the background worker: the same output as the real time for the same 16 kHz audio
  async process(input: ProcessInput, opts: ProcessOptions = {}): Promise<ProcessResult> {
    opts = await withVoice(opts)
    const pcm = await decode(input)
    opts.signal?.throwIfAborted()
    const b = await backend(modelsOf(opts))
    const r = await b.call<Omit<ProcessResult, 'toWav'>>('process', [pcm, wireOf(opts)], [], opts.onProgress)
    return {
      ...r,
      toWav(which = 'audio') {
        return encodeWav(which === 'both' ? [r.raw, r.audio] : [which === 'raw' ? r.raw : r.audio], RATE)
      },
    }
  },

  // a recording and the text said in it: when each word was said
  async align(input: ProcessInput, opts: AlignOptions): Promise<AlignedWord[]> {
    checkLang(opts.lang)
    const pcm = await decode(input)
    opts.signal?.throwIfAborted()
    const b = await backend(modelsFor('align', { langs: [opts.lang] }))
    return b.call<AlignedWord[]>('align', [pcm, opts.text, opts.lang], [], opts.onProgress)
  },
}

// a text as Lex reads it, for an aligner
export async function compileTranscript(text: string, lang: Lang): Promise<TranscriptJSON> {
  checkLang(lang)
  return (await backend(lexModels([lang]))).call<TranscriptJSON>('transcript', [text, lang])
}

function checkLang(lang: Lang): void {
  if (!LexCore.langs.includes(lang)) throw new AlkoveError('lang.unsupported', `No ${lang}: ${LexCore.langs.join(', ')} only.`)
}

function modelsOf(opts: ProcessOptions): ModelName[] {
  const names: ModelName[] = []
  // on the parsed print, as the core's `alone`: another Timbre's print is none
  const f = typeof opts.focus === 'object' ? (opts.focus as { voiceprint?: VoiceprintInput; sample?: Float32Array }) : null
  const alone = opts.cue === false && !opts.normalize && !!(printOf(f?.voiceprint) || f?.sample)
  if (opts.focus) names.push('focus', ...(alone ? [] : (['cue'] as const)), 'timbre')
  else if (opts.cue) names.push('cue')
  // a processor runs no language head
  if (opts.spot?.words.length) names.push(...spotModels(searchLangs(opts.spot.words)).filter((n) => n !== 'spot-lang'))
  return [...new Set(names)]
}

// what crosses to the worker: words and prints as JSON
function wireOf(opts: ProcessOptions) {
  const { onProgress: _p, signal: _s, ...rest } = opts
  return {
    ...rest,
    focus: typeof opts.focus === 'object' ? { ...opts.focus, voiceprint: opts.focus.voiceprint instanceof Voiceprint ? opts.focus.voiceprint.toJSON() : opts.focus.voiceprint } : opts.focus,
    spot: opts.spot ? { ...opts.spot, words: opts.spot.words.map((w) => wordOf(w).toJSON()) } : undefined,
  }
}

export type StreamSource = AsyncIterable<Float32Array> | ReadableStream<Float32Array>

// long files (an hour) without keeping them in memory: blocks in, parts out, the same as process() on the whole
async function* stream(source: StreamSource, opts: ProcessOptions & { rate?: number } = {}): AsyncGenerator<ProcessPart> {
  opts = await withVoice(opts)
  const b = await backend(modelsOf(opts))
  const id = ++ids
  const release = b.hold()
  await b.call('streamOpen', [id, wireOf(opts)]).catch((e) => {
    release()
    throw e
  })
  const rate = opts.rate ?? RATE
  const resampler = new Resampler(rate, RATE, true)
  let given = 0
  let taken = 0
  const iter: AsyncIterable<Float32Array> = Symbol.asyncIterator in source ? (source as AsyncIterable<Float32Array>) : readable(source as ReadableStream<Float32Array>)
  try {
    for await (const chunk of iter) {
      opts.signal?.throwIfAborted()
      const out: number[] = []
      given += chunk.length
      resampler.push(chunk, (x) => out.push(x))
      taken += out.length
      if (out.length) yield await b.call<ProcessPart>('streamPush', [id, Float32Array.from(out)])
    }
    // the last half window, up to the length the input had
    const tail: number[] = []
    const want = Math.round((given * RATE) / rate) - taken
    if (want > 0) resampler.push(new Float32Array(Resampler.HALF * 2 + 8), (x) => tail.length < want && tail.push(x))
    if (tail.length) yield await b.call<ProcessPart>('streamPush', [id, Float32Array.from(tail)])
  } finally {
    try {
      yield await b.call<ProcessPart>('streamEnd', [id])
    } finally {
      release()
    }
  }
}

async function* readable(s: ReadableStream<Float32Array>): AsyncIterable<Float32Array> {
  const reader = s.getReader()
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) return
      yield value
    }
  } finally {
    reader.releaseLock()
  }
}

export class Timbre {
  private constructor(private b: Backend) {}

  static async create(): Promise<Timbre> {
    return new Timbre(await backend(['timbre']))
  }

  // 1.5 s or more advised: windows of 1.5 s, mean without the 10 % least alike
  async embed(pcm: Float32Array): Promise<Voiceprint> {
    return embedAs(pcm, 'raw', this.b)
  }

  verify(a: Voiceprint, b: Voiceprint, opts: { level?: Level } = {}): { same: boolean; score: number } {
    return TimbreCore.verify(a, b, opts)
  }

  async identify(voice: Float32Array | Voiceprint, known: Record<string, Voiceprint>, opts: { level?: Level } = {}): Promise<{ who: string; score: number } | null> {
    const v = voice instanceof Voiceprint ? voice : await this.embed(voice)
    return TimbreCore.identify(v, known, opts)
  }
}

export class Lex {
  static readonly inventory = LexCore.inventory
  static readonly langs = LexCore.langs
  static readonly distance = LexCore.distance

  private constructor() {}

  // each language's Lex comes with its first phonemize, or ahead with `langs`
  static async create(opts: { langs?: Lang[] } = {}): Promise<Lex> {
    await backend(lexModels(opts.langs ?? []))
    return new Lex()
  }

  phonemize(text: string, lang: Lang): Promise<Omit<Pronunciation, 'ids'>[]>
  phonemize(texts: string[], lang: Lang): Promise<Omit<Pronunciation, 'ids'>[][]>
  async phonemize(text: string | string[], lang: Lang): Promise<unknown> {
    checkLang(lang)
    const all = await (await backend(lexModels([lang]))).call<Pronunciation[][]>('phonemize', [Array.isArray(text) ? text : [text], lang])
    const out = all.map((ps) => ps.map(({ ipa, p }) => ({ ipa, p })))
    return Array.isArray(text) ? out : out[0]
  }
}

// the print of the takes of a word, labelled with the audio it came from (the enrollments')
export async function embedAs(pcm: Float32Array, source: Source, b?: Backend): Promise<Voiceprint> {
  return Voiceprint.fromJSON(await (b ?? (await backend(['timbre']))).call<VoiceprintJSON>('embed', [pcm, source]))!
}

// a word for the raw mic, or for Focus's output (enrollWord)
export async function compileWord(text: string, lang: CompileOptions['lang'], chain?: Chain): Promise<Word> {
  for (const l of [lang ?? []].flat()) checkLang(l)
  const typed = /^\s*\/.+\/\s*$/.test(text)
  const b = await backend(typed ? [] : lexModels([lang ?? []].flat()))
  return wordOf(await b.call<WordJSON>('compile', [text, { lang, chain }]))
}

// an app's closed list of commands, compiled per language with Lex
export async function compileCommands(spec: CommandSpec, opts: { langs: readonly Lang[] }): Promise<CommandsJSON[]> {
  const langs = [...new Set(opts?.langs ?? [])]
  if (!langs.length) throw new TypeError('Spot.commands: langs names the languages to compile')
  for (const l of langs) checkLang(l)
  return (await backend(lexModels(langs))).call<CommandsJSON[]>('compileCommands', [spec, langs])
}

export const Spot = {
  // a typed word (Lex), or phonemes between slashes (no Lex)
  compile(text: string, opts: CompileOptions = {}): Promise<Word> {
    return compileWord(text, opts.lang)
  },

  // one value per language that has phrases, for input.setCommands()
  commands(spec: CommandSpec, opts: { langs: readonly Lang[] }): Promise<CommandsJSON[]> {
    return compileCommands(spec, opts)
  },

  // the user says the word three times: thresholds set from these takes and from what is heard between them
  enroll(text: string, opts: CompileOptions & CommonOptions = {}): Enrollment {
    return new Enrollment({
      compile: () => Spot.compile(text, opts),
      open: async (word) => {
        const input = await createEnrollInput(opts, word)
        return { on: input.on.bind(input) as EnrollTarget['on'], stop: () => input.dispose(), source: 'raw' }
      },
      embed: (pcm, source) => embedAs(pcm, source),
    })
  },
}

// an enrollment screen (« read this sentence »): the same rules as the inputs' learning, run in the background worker
type LearnerState = { progress: number; ready: boolean; voiceprint: RawPrint | null }
type RawPrint = { source: Voiceprint['source']; model: string; centers: Center[]; windows: Center[] }

const fromRaw = (p: RawPrint | null) => (p ? new Voiceprint(p.centers, p.source, p.model, p.windows) : null)
const toRaw = (p: Voiceprint) => ({ alkove: 'voiceprint', model: p.model, source: p.source, centers: p.centers, windows: p.windows })
const closing = typeof FinalizationRegistry === 'undefined' ? null : new FinalizationRegistry<() => void>((close) => close())

export class VoiceprintLearner {
  private state: { progress: number; ready: boolean; voiceprint: Voiceprint | null }

  private constructor(
    private b: Backend,
    private id: number,
    s: LearnerState,
    release: () => void,
  ) {
    this.state = { progress: s.progress, ready: s.ready, voiceprint: fromRaw(s.voiceprint) }
    closing?.register(this, () => void b.call('learnerClose', [id]).catch(() => {}).finally(release))
  }

  static async create(opts: { voiceprint?: Voiceprint | null } = {}): Promise<VoiceprintLearner> {
    const b = await backend(['timbre'])
    const id = ++ids
    const release = b.hold()
    try {
      const s = await b.call<LearnerState>('learnerOpen', [id, opts.voiceprint ? toRaw(opts.voiceprint) : null])
      return new VoiceprintLearner(b, id, s, release)
    } catch (e) {
      release()
      throw e
    }
  }

  get progress(): number {
    return this.state.progress
  }

  get ready(): boolean {
    return this.state.ready
  }

  get voiceprint(): Voiceprint | null {
    return this.state.voiceprint
  }

  async offer(pcm: Float32Array): Promise<{ accepted: number; rejected: number; progress: number; ready: boolean }> {
    const r = await this.b.call<LearnerState & { accepted: number; rejected: number }>('learnerOffer', [this.id, pcm])
    this.state = { progress: r.progress, ready: r.ready, voiceprint: fromRaw(r.voiceprint) }
    return { accepted: r.accepted, rejected: r.rejected, progress: r.progress, ready: r.ready }
  }

  forget(): void {
    this.state = { progress: 0, ready: false, voiceprint: null }
    void this.b.call('learnerForget', [this.id])
  }
}
