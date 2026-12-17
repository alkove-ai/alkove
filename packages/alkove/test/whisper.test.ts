import { beforeAll, describe, expect, it } from 'vitest'

import { modelsFor } from '../src/api'
import { WasmEngine } from '../src/core/engine'
import type { NativePipeline } from '../src/core/native'
import { loadEngine, modelBytes, wav } from './helpers'

// the whisper listener: whisper.wav and voices through Cue alone, no Focus nor Timbre
const HOP = 256

let engine: WasmEngine
let whisper: Float32Array
let speech: Float32Array
beforeAll(async () => {
  engine = new WasmEngine(await loadEngine(), modelBytes)
  whisper = wav('whisper.wav')
  speech = wav('speech.wav')
})

const concat = (...parts: Float32Array[]) => Float32Array.from(parts.flatMap((p) => Array.from(p)))
const silence = (seconds: number) => new Float32Array(Math.round(seconds * 16000))

type Told = { type: 'whisperstart' | 'whisperend'; start: number; end?: number; at: number }

function feed(p: NativePipeline, audio: Float32Array): Told[] {
  const told: Told[] = []
  for (let k = 0; (k + 1) * HOP <= audio.length; k++) {
    p.step(audio.subarray(k * HOP, (k + 1) * HOP), 0)
    for (const o of p.outs()) if (o[0] === 'event') told.push(o[1] as unknown as Told)
  }
  return told
}

describe('whispers, Cue alone', () => {
  it('needs Cue and nothing else', () => {
    expect(modelsFor('whisper')).toEqual(['cue'])
  })

  it('a whisper, from its first sound to its last, told while it goes on', () => {
    const told = feed(engine.pipeline({ chain: null, whispers: true }), concat(silence(1), whisper, silence(2)))
    const [start, ...rest] = told
    expect(start!.type).toBe('whisperstart')
    expect(start!.start).toBeGreaterThan(0.9)
    expect(start!.start).toBeLessThan(1.5)
    expect(start!.at - start!.start).toBeGreaterThanOrEqual(0.5)
    expect(start!.at).toBeLessThan(1 + whisper.length / 16000)
    expect(rest[0]).toMatchObject({ type: 'whisperend', start: start!.start })
    const last = told.at(-1)!
    expect(last.type).toBe('whisperend')
    expect(last.end!).toBeGreaterThan(start!.start)
    expect(last.end!).toBeLessThan(1 + whisper.length / 16000 + 0.3)
  })

  it('nothing from a voice, nor from silence', () => {
    expect(feed(engine.pipeline({ chain: null, whispers: true }), concat(silence(1), speech, silence(2)))).toEqual([])
  })

  it('over where a voice takes over', () => {
    const told = feed(engine.pipeline({ chain: null, whispers: true }), concat(silence(1), whisper, speech, silence(1)))
    expect(told.length).toBeGreaterThanOrEqual(2)
    const last = told.at(-1)!
    expect(last.type).toBe('whisperend')
    expect(last.end!).toBeLessThan(1 + whisper.length / 16000 + 0.6)
  })
})
