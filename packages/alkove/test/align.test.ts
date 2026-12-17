import { join } from 'node:path'

import { beforeAll, describe, expect, it } from 'vitest'

import { modelsFor } from '../src/api'
import { WasmEngine } from '../src/core/engine'
import type { NativePipeline, Value } from '../src/core/native'
import type { AlignedWord, TranscriptJSON } from '../src/core/spot/spot'
import { Alkove } from '../src/index'
import { engineWasm, loadEngine, modelBytes, wav } from './helpers'

// speech.wav aligned on what is said in it, whole then live
const HOP = 256
const TEXT = 'Cet amendement porte sur la composition du Haut conseil.'
const WORDS = TEXT.split(' ')

let engine: WasmEngine
let speech: Float32Array
beforeAll(async () => {
  engine = new WasmEngine(await loadEngine(), modelBytes)
  Alkove.configure({ modelBaseUrl: join(import.meta.dirname, '../.cache/models'), models: { engine: new Uint8Array(engineWasm()) } })
  speech = wav('speech.wav')
})

const concat = (...parts: Float32Array[]) => Float32Array.from(parts.flatMap((p) => Array.from(p)))
const silence = (seconds: number) => new Float32Array(Math.round(seconds * 16000))

// the words told, and when each one was, in seconds of audio
function feed(p: NativePipeline, audio: Float32Array, from = 0): (AlignedWord & { told: number })[] {
  const said: (AlignedWord & { told: number })[] = []
  for (let k = 0; (k + 1) * HOP <= audio.length; k++) {
    p.step(audio.subarray(k * HOP, (k + 1) * HOP), 0)
    for (const o of p.outs()) if (o[0] === 'event' && o[1].type === 'word') said.push({ ...(o[1] as unknown as AlignedWord), told: from + ((k + 1) * HOP) / 16000 })
  }
  return said
}

describe('a recording aligned on its transcript', () => {
  it('every word, in order, inside the recording', async () => {
    const said = await Alkove.align({ pcm: speech, rate: 16000 }, { text: TEXT, lang: 'fr' })
    expect(said.map((w) => w.text)).toEqual(WORDS)
    expect(said.map((w) => w.index)).toEqual(WORDS.map((_, i) => i))
    for (const [i, w] of said.entries()) {
      expect(w.end).toBeGreaterThan(w.start)
      expect(w.end).toBeLessThanOrEqual(speech.length / 16000)
      if (i) expect(w.start).toBeGreaterThanOrEqual(said[i - 1]!.start)
    }
  })

  it('the same words later in a recording that starts with silence', async () => {
    const at = await Alkove.align({ pcm: speech, rate: 16000 }, { text: TEXT, lang: 'fr' })
    const late = await Alkove.align({ pcm: concat(silence(1.5), speech), rate: 16000 }, { text: TEXT, lang: 'fr' })
    for (const [i, w] of late.entries()) expect(Math.abs(w.start - 1.5 - at[i]!.start)).toBeLessThan(0.1)
  })

  it('punctuation on its own is no word; pieces said as one share their times', async () => {
    const said = await Alkove.align({ pcm: speech, rate: 16000 }, { text: '« Cet amendement porte sur la composition du Haut conseil » !', lang: 'fr' })
    expect(said.map((w) => w.index)).toEqual(WORDS.map((_, i) => i + 1))
    const t = engine.transcript('il en reste 10 € ici', 'fr') as unknown as TranscriptJSON
    expect(t.said.some(([a, b]) => a === 3 && b === 4)).toBe(true)
  })

  it('progress, an abort, what the options get wrong', async () => {
    const seen: number[] = []
    await Alkove.align({ pcm: speech, rate: 16000 }, { text: TEXT, lang: 'fr', onProgress: (p) => seen.push(p.done) })
    expect(seen.at(-1)).toBe(speech.length)
    await expect(Alkove.align({ pcm: speech, rate: 16000 }, { text: TEXT, lang: 'xx' as never })).rejects.toMatchObject({ code: 'lang.unsupported' })
    await expect(Alkove.align({ pcm: speech, rate: 16000 }, { text: ' … ', lang: 'fr' })).rejects.toThrow(/align.text/)
    await expect(Alkove.align({ pcm: speech, rate: 16000 }, { text: TEXT, lang: 'fr', signal: AbortSignal.abort() })).rejects.toThrow()
  })

  it('the models an alignment loads', () => {
    expect(modelsFor('align', { langs: ['fr'] })).toEqual(['cue', 'spot', 'spot-fr', 'lex-fr'])
    expect(modelsFor('align', { langs: ['fr', 'en'] })).not.toContain('spot-lang')
  })
})

describe('the voice aligned live', () => {
  const pipeline = (text: string) => engine.pipeline({ chain: null, transcript: engine.transcript(text, 'fr') })

  it('each word once, in order, told soon after it was said', () => {
    const said = feed(pipeline(TEXT), concat(silence(1), speech, silence(2)))
    expect(said.map((w) => w.text)).toEqual(WORDS)
    for (const w of said) expect(w.told - w.end).toBeLessThan(2)
  })

  it('the word being said, each one before it is told', () => {
    const p = pipeline(TEXT)
    const audio = concat(silence(1), speech, silence(2))
    const reading: number[] = []
    const ahead: boolean[] = []
    for (let i = 0; i + 256 <= audio.length; i += 256) {
      p.step(audio.subarray(i, i + 256), 0)
      for (const o of p.outs()) {
        if (o[0] !== 'event') continue
        const e = o[1] as { type: string; index: number }
        if (e.type === 'reading') reading.push(e.index)
        if (e.type === 'word') ahead.push(reading.at(-1)! >= e.index)
      }
    }
    expect(reading).toEqual([...new Set(reading)].sort((a, b) => a - b))
    expect(reading.at(-1)).toBe(WORDS.length - 1)
    expect(ahead.every(Boolean)).toBe(true)
  })

  it('a voice already reading when the sound starts', () => {
    for (const cut of [2, 2.2, 2.4]) {
      const said = feed(pipeline(TEXT), concat(speech.subarray(cut * 16000), silence(2)))
      expect(said[0]?.told, `from ${cut} s`).toBeLessThan(1.15)
    }
  })

  it('nothing on a voice that says something else', () => {
    expect(feed(pipeline('Les enfants jouent dans le jardin avec un ballon rouge et bleu.'), concat(silence(1), speech, silence(2))).length).toBeLessThan(3)
  })

  it('another text while it runs, then none: the clock goes on', () => {
    const p = pipeline('Les enfants jouent dans le jardin.')
    feed(p, silence(2))
    p.set({ transcript: engine.transcript(TEXT, 'fr') as Value })
    const said = feed(p, concat(silence(0.5), speech, silence(2)), 2)
    expect(said.map((w) => w.text)).toEqual(WORDS)
    expect(said[0]!.start).toBeGreaterThan(2.4)
    p.set({ transcript: null })
    expect(feed(p, concat(speech, silence(1)))).toEqual([])
  })

  it('beside wake words, set on a pipeline that had no transcript', () => {
    const word = engine.compile('amendement', ['fr']).word
    const p = engine.pipeline({ chain: null, words: [word], context: 'anywhere' })
    p.set({ transcript: engine.transcript(TEXT, 'fr') as Value })
    expect(feed(p, concat(silence(1), speech, silence(2))).map((w) => w.text)).toEqual(WORDS)
  })
})
