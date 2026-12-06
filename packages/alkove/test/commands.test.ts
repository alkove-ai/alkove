import { join } from 'node:path'

import { beforeAll, describe, expect, it } from 'vitest'

import { modelsFor } from '../src/api'
import { Alkove, Spot } from '../src/index'
import { WasmEngine } from '../src/core/engine'
import type { NativePipeline } from '../src/core/native'
import type { CommandSpec, CommandsJSON } from '../src/core/spot/spot'
import { type ModelName, spotModels } from '../src/manifest'
import { engineWasm, loadEngine, modelBytes, wav } from './helpers'

// closed-list commands compiled per language, then heard on speech.wav: « Cet amendement porte sur la composition du Haut conseil. »
const HOP = 256
const SPEC: CommandSpec = {
  commands: [
    { id: 'amend', phrases: { fr: ['cet amendement porte sur la composition du {body}'], en: ['this amendment is about the {body}'] } },
    { id: 'timer', phrases: { fr: ['mets un minuteur de {number} minutes'], en: ['set a timer for {number} minutes'] } },
    { id: 'light', phrases: { fr: ['allume la lumière du {room}'] } },
  ],
  lists: { body: { fr: ['haut conseil', 'gouvernement'], en: ['high council', 'government'] }, room: { fr: ['salon', 'bureau'] } },
}

let engine: WasmEngine
beforeAll(async () => {
  engine = new WasmEngine(await loadEngine(), modelBytes)
  Alkove.configure({ modelBaseUrl: join(import.meta.dirname, '../.cache/models'), models: { engine: new Uint8Array(engineWasm()) } })
})

const silence = (seconds: number) => new Float32Array(Math.round(seconds * 16000))
const concat = (...parts: Float32Array[]) => {
  const out = new Float32Array(parts.reduce((n, p) => n + p.length, 0))
  let o = 0
  for (const p of parts) {
    out.set(p, o)
    o += p.length
  }
  return out
}
const said = () => concat(silence(1), wav('speech.wav'), silence(2))

function feed(p: NativePipeline, audio: Float32Array): Record<string, unknown>[] {
  const events: Record<string, unknown>[] = []
  for (let k = 0; (k + 1) * HOP <= audio.length; k++) {
    p.step(audio.subarray(k * HOP, (k + 1) * HOP), 0)
    for (const o of p.outs()) if (o[0] === 'event' && (o[1].type === 'command' || o[1].type === 'language')) events.push(o[1])
  }
  return events
}

describe('commands compiled', () => {
  it('one value per language that has phrases: the slots expanded, each phrase with its readings, plain JSON', () => {
    const [fr, en, ...rest] = engine.commands(SPEC, ['fr', 'en']) as unknown as CommandsJSON[]
    expect(rest).toEqual([])
    expect([fr!.alkove, fr!.lang, en!.lang]).toEqual(['commands', 'fr', 'en'])
    expect(fr!.commands.map((c) => c.id)).toEqual(['amend', 'timer', 'light'])
    expect(en!.commands.map((c) => c.id)).toEqual(['amend', 'timer'])
    expect(fr!.commands[0]!.phrases.map((p) => p.slots)).toEqual([[{ name: 'body', value: 'haut conseil' }], [{ name: 'body', value: 'gouvernement' }]])
    const timer = fr!.commands[1]!.phrases
    expect(timer).toHaveLength(99)
    expect(timer[5]!.slots).toEqual([{ name: 'number', value: '6', number: 6 }])
    for (const c of [fr!, en!]) for (const cmd of c.commands) for (const p of cmd.phrases) expect(p.readings.length).toBeGreaterThan(0)
    expect(JSON.parse(JSON.stringify(fr))).toEqual(fr)
  })

  it('what the spec gets wrong', () => {
    expect(() => engine.commands({ commands: [{ id: 'x', phrases: ['allume'] }] }, ['fr', 'en'])).toThrow(TypeError)
    expect(() => engine.commands({ commands: [{ id: 'x', phrases: ['allume le {room}'] }] }, ['fr'])).toThrow(/room/)
    expect(() => engine.commands({} as CommandSpec, ['fr'])).toThrow(TypeError)
  })

  it('Spot.commands: the same values through the backend; the languages checked', async () => {
    expect(await Spot.commands(SPEC, { langs: ['fr'] })).toEqual(engine.commands(SPEC, ['fr']))
    await expect(Spot.commands(SPEC, { langs: ['xx' as never] })).rejects.toMatchObject({ code: 'lang.unsupported' })
    await expect(Spot.commands(SPEC, { langs: [] })).rejects.toThrow(TypeError)
  })
})

describe('commands heard in the pipeline', () => {
  it('the language head comes with two languages', () => {
    expect(spotModels(['fr'])).toEqual(['cue', 'spot', 'spot-fr'])
    expect(spotModels(['fr', 'en'])).toEqual(['cue', 'spot', 'spot-fr', 'spot-en', 'spot-lang'])
    // its own engine: the first's Spot already has French
    const e = new WasmEngine(engine.alk, modelBytes)
    expect(e.spot(['fr']).head).toBe(false)
    expect(e.spot(['en']).head).toBe(true)
    const unsent = (n: ModelName) => {
      if (n === 'spot-lang') throw new Error('not sent')
      return modelBytes(n)
    }
    const without = new WasmEngine(engine.alk, unsent)
    expect(without.spot(['fr', 'en']).head).toBe(false)
    e.release()
    without.release()
  })

  it('in one language: the command, its slot, dated on the stream; none once the commands are gone', () => {
    const p = engine.pipeline({ chain: null })
    p.spot(engine.spot(['fr']))
    p.set({ commands: engine.commands(SPEC, ['fr']) })
    const events = feed(p, said())
    expect(events.map((e) => e.type)).toEqual(['command'])
    const c = events[0]!
    expect(c).toMatchObject({ id: 'amend', lang: 'fr', phrase: 'cet amendement porte sur la composition du haut conseil', slots: { body: 'haut conseil' } })
    expect(c.gap as number).toBeGreaterThanOrEqual(0.25)
    // the voice runs from 1.5 s to 5.75 s of this audio
    expect(Math.abs((c.start as number) - 1.5)).toBeLessThan(0.3)
    expect(Math.abs((c.end as number) - 5.75)).toBeLessThan(0.5)
    p.set({ commands: [] })
    expect(feed(p, said()).filter((e) => e.type === 'command')).toEqual([])
    p.release()
  })

  it('in two languages: the language of the utterance, then its command in that language', () => {
    const p = engine.pipeline({ chain: null })
    p.spot(engine.spot(['fr', 'en']))
    p.set({ commands: engine.commands(SPEC, ['fr', 'en']) })
    const events = feed(p, said())
    expect(events.map((e) => e.type)).toEqual(['language', 'command'])
    expect(events[0]!.lang).toBe('fr')
    expect(events[0]!.p as number).toBeGreaterThan(0.5)
    expect(events[1]).toMatchObject({ id: 'amend', lang: 'fr', slots: { body: 'haut conseil' } })
    expect([events[0]!.start, events[0]!.end]).toEqual([events[1]!.start, events[1]!.end])
    p.release()
  })

  it('langs alone: the language of each utterance from the bottom and the head, no top, no word', () => {
    const e = new WasmEngine(engine.alk, modelBytes)
    const p = e.pipeline({ chain: null, langs: ['fr', 'en'] })
    expect(e.spot([]).langs).toEqual([])
    const events = feed(p, said())
    expect(events.map((x) => [x.type, x.lang])).toEqual([['language', 'fr']])
    p.release()
    const one = new WasmEngine(engine.alk, modelBytes)
    const q = one.pipeline({ chain: null, langs: ['fr'] })
    expect(feed(q, said())).toEqual([])
    q.release()
    e.release()
    one.release()
  })

  it('preload and cached count what an input with langs loads: the bottom and the head, no top, from two languages', () => {
    expect(modelsFor('agent', { langs: ['fr', 'en'] })).toEqual(['focus', 'cue', 'timbre', 'spot', 'spot-lang'])
    expect(modelsFor('call', { langs: ['fr'] })).toEqual(['focus', 'cue', 'timbre'])
    expect(modelsFor('wake', { langs: ['fr', 'en'] })).toEqual(['cue', 'spot', 'spot-fr', 'spot-en', 'spot-lang'])
  })

  it("preload and cached count an agent's wake words as the input loads them: their tops, the head from two languages, Lex for a typed word", async () => {
    expect(modelsFor('agent', { wake: { words: ['hey alkove'], lang: 'fr' } })).toEqual(['focus', 'cue', 'timbre', 'spot', 'spot-fr', 'lex-fr'])
    expect(modelsFor('agent', { wake: { words: ['/ɛ alkɔv/'], lang: ['fr', 'en'] } })).toEqual(['focus', 'cue', 'timbre', 'spot', 'spot-fr'])
    expect(modelsFor('agent', { wake: { words: ['hey alkove'], lang: 'fr' }, langs: ['en'] })).toEqual(['focus', 'cue', 'timbre', 'spot', 'spot-fr', 'spot-lang', 'lex-fr'])
    const word = await Spot.compile('hey alkove', { lang: ['fr', 'en'] })
    expect(modelsFor('agent', { wake: { words: [word.toJSON()] } })).toEqual(['focus', 'cue', 'timbre', 'spot', 'spot-fr', 'spot-en', 'spot-lang'])
    expect(modelsFor('call', { wake: { words: ['hey alkove'], lang: 'fr' } })).toEqual(['focus', 'cue', 'timbre'])
  })
})
