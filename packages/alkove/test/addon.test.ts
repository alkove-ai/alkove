import { existsSync } from 'node:fs'
import { join } from 'node:path'
import { beforeAll, describe, expect, it } from 'vitest'
import { type Addon, loadAddon, NodeEngine } from '../src/core/addon'
import { WasmEngine } from '../src/core/engine'
import type { Value } from '../src/core/native'
import { Voiceprint } from '../src/core/timbre'
import type { ProcessOptions } from '../src/process'
import { makeCalls } from '../src/runtime/calls'
import { loadEngine, modelBytes, noise, wav, workspace } from './helpers'

const lib = join(workspace, 'target/node', { darwin: 'libalkove_node.dylib', win32: 'alkove_node.dll' }[process.platform as string] ?? 'libalkove_node.so')

// floats as their bits, so that -0, NaN and the last bit count
const bits = (v: unknown): unknown =>
  v instanceof Float32Array ? Array.from(new Uint32Array(Float32Array.from(v).buffer)) : Array.isArray(v) ? v.map(bits) : v && typeof v === 'object' ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, bits(x)])) : v

const rng = (seed: number) => {
  let s = seed >>> 0
  return () => (s = (s * 1664525 + 1013904223) >>> 0) / 2 ** 32
}

describe.skipIf(!existsSync(lib) && !process.env.ALKOVE_ADDON_REQUIRED)('the Node addon gives what the wasm gives', () => {
  let wasm: ReturnType<typeof makeCalls>
  let native: ReturnType<typeof makeCalls>
  let engine: NodeEngine
  beforeAll(async () => {
    // the platform's package when installed, as alkove loads it (release.yml), else the workspace's build
    const installed = await loadAddon()
    const m = { exports: installed ?? {} }
    if (!installed) process.dlopen(m, lib)
    engine = new NodeEngine(m.exports as Addon, modelBytes)
    native = makeCalls(() => engine)
    const w = new WasmEngine(await loadEngine(), modelBytes)
    wasm = makeCalls(() => w)
  }, 300_000)

  const mix = () => wav('mix.wav')
  const print = () => Voiceprint.fromJSON(wasm.embed(wav('enroll.wav'), 'raw'))!
  const word = () => wasm.compile('amendement', { lang: 'fr' }) as Value
  const cases: [string, () => Float32Array, () => Omit<ProcessOptions, 'onProgress' | 'signal'>][] = [
    ['focus and cue, the print learned from the recording', mix, () => ({ focus: true, cue: true })],
    ['focus with a print, normalize, trace, other speech settings', mix, () => ({ focus: { voiceprint: print(), strength: 0.7 }, cue: { confidence: 0.4, startSecs: 0.1 }, normalize: true, trace: true })],
    ['focus alone: a print, cue false', mix, () => ({ focus: { voiceprint: print() }, cue: false })],
    ['focus without speech', () => noise(16000 * 6, 3), () => ({ focus: true, cue: false })],
    ['cue and spot, traced', () => wav('speech.wav'), () => ({ cue: { stopSecs: 1 }, spot: { words: [word() as never] }, trace: true })],
    ['nothing chosen', () => noise(16000 * 2, 4), () => ({})],
  ]
  for (const [name, pcm, opts] of cases)
    it(`process: ${name}`, () => {
      const a = wasm.process(pcm(), opts())
      expect(bits(native.process(pcm(), opts()))).toEqual(bits(a))
    }, 120_000)

  it('stream: blocks of any size, the same parts', () => {
    const pcm = mix()
    const opts = { focus: { voiceprint: print() }, cue: true, trace: true }
    wasm.streamOpen(1, opts)
    native.streamOpen(1, opts)
    const r = rng(11)
    for (let i = 0; i < pcm.length; ) {
      const block = pcm.subarray(i, i + 1 + Math.floor(r() * 5000))
      expect(bits(native.streamPush(1, block))).toEqual(bits(wasm.streamPush(1, block)))
      i += block.length
    }
    expect(bits(native.streamEnd(1))).toEqual(bits(wasm.streamEnd(1)))
  }, 120_000)

  it('align: the same words at the same times', () => {
    const text = 'Cet amendement porte sur la composition du Haut conseil.'
    expect(bits(native.transcript(text, 'fr'))).toEqual(bits(wasm.transcript(text, 'fr')))
    const said = wasm.align(wav('speech.wav'), text, 'fr')
    expect(said).toHaveLength(9)
    expect(bits(native.align(wav('speech.wav'), text, 'fr'))).toEqual(bits(said))
  }, 120_000)

  it('Timbre and the learner: the same prints', () => {
    const pcm = wav('enroll.wav')
    expect(bits(native.embed(pcm, 'raw'))).toEqual(bits(wasm.embed(pcm, 'raw')))
    expect(bits(native.learnerOpen(1, null))).toEqual(bits(wasm.learnerOpen(1, null)))
    for (let i = 0; i < pcm.length; i += 24000) expect(bits(native.learnerOffer(1, pcm.subarray(i, i + 24000)))).toEqual(bits(wasm.learnerOffer(1, pcm.subarray(i, i + 24000))))
    native.learnerForget(1)
    wasm.learnerForget(1)
    expect(bits(native.learnerOffer(1, pcm))).toEqual(bits(wasm.learnerOffer(1, pcm)))
    native.learnerClose(1)
    wasm.learnerClose(1)
  }, 120_000)

  it('Lex, a typed word and commands', () => {
    expect(native.phonemize(['bonjour', 'amendement'], 'fr')).toEqual(wasm.phonemize(['bonjour', 'amendement'], 'fr'))
    expect(native.compile('amendement', { lang: 'fr' })).toEqual(wasm.compile('amendement', { lang: 'fr' }))
    expect(native.compile('/a m ɑ̃ d/', { lang: 'fr' })).toEqual(wasm.compile('/a m ɑ̃ d/', { lang: 'fr' }))
    const spec = { commands: [{ id: 'light', phrases: { fr: ['allume la lumière du {room}'], en: ['turn on the {room} light'] } }], lists: { room: { fr: ['salon'], en: ['kitchen'] } } }
    expect(native.compileCommands(spec, ['fr', 'en'])).toEqual(wasm.compileCommands(spec, ['fr', 'en']))
  }, 120_000)

  it('errors: the same kinds, codes and messages', () => {
    const thrown = (f: () => unknown) => {
      try {
        f()
      } catch (e) {
        return { name: (e as Error).name, code: (e as { code?: string }).code, message: (e as Error).message }
      }
      throw new Error('no error')
    }
    const missing = (calls: typeof wasm) => () => calls.compile('word', { lang: 'xx' as never })
    expect(thrown(missing(native))).toEqual(thrown(missing(wasm)))
    const bad = (calls: typeof wasm) => () => calls.compileCommands({ commands: [{ id: 'x', phrases: ['allume'] }] }, ['fr', 'en'])
    expect(thrown(bad(native))).toEqual(thrown(bad(wasm)))
    expect(() => native.streamPush(9, new Float32Array(10))).toThrow(/stream 9 is closed/)
  })
})
