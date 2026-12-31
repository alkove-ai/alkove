import { describe, expect, it } from 'vitest'

import { Resampler } from '../src/dsp/resample'

function signal(len: number): Float32Array {
  const out = new Float32Array(len)
  let s = 0x12345678
  for (let i = 0; i < len; i++) {
    s = (s * 1664525 + 1013904223) >>> 0
    out[i] = Math.sin(i * 0.031) * 0.5 + ((s / 2 ** 32) - 0.5) * 0.5
  }
  return out
}

function runSingleShot(pcm: Float32Array, inRate: number, outRate: number, aligned: boolean): Float32Array {
  const r = new Resampler(inRate, outRate, aligned)
  const out: number[] = []
  r.push(pcm, (x) => out.push(x))
  return Float32Array.from(out)
}

function runChunked(pcm: Float32Array, inRate: number, outRate: number, aligned: boolean, chunkSize: number): Float32Array {
  const r = new Resampler(inRate, outRate, aligned)
  const out: number[] = []
  for (let i = 0; i < pcm.length; i += chunkSize) {
    r.push(pcm.subarray(i, Math.min(pcm.length, i + chunkSize)), (x) => out.push(x))
  }
  return Float32Array.from(out)
}

describe('Resampler', () => {
  it('refuses rates outside [1000, 768000] Hz', () => {
    const sample = new Float32Array(16)
    for (const bad of [0, -16000, NaN, Infinity, -Infinity, 999, 768_001]) {
      expect(() => new Resampler(bad, 16000), `inRate=${bad}`).toThrow(RangeError)
      expect(() => new Resampler(bad, 16000), `inRate=${bad}`).toThrow(/audio\.rate/)
      expect(() => new Resampler(16000, bad), `outRate=${bad}`).toThrow(/audio\.rate/)
      expect(() => new Resampler(bad, bad), `both=${bad}`).toThrow(/audio\.rate/)
      expect(() => Resampler.all(sample, bad, 16000), `all inRate=${bad}`).toThrow(/audio\.rate/)
      expect(() => Resampler.all(sample, 16000, bad), `all outRate=${bad}`).toThrow(/audio\.rate/)
      expect(() => Resampler.all(sample, bad, bad), `all both=${bad}`).toThrow(/audio\.rate/)
    }
    expect(new Resampler(1000, 1000).identity).toBe(true)
    expect(new Resampler(768_000, 768_000).identity).toBe(true)
    expect(Resampler.all(sample, 1000, 1000)).toBe(sample)
  })

  it('matches single-shot output across chunks for speech ratios', () => {
    const pcm = signal(4096)
    const pairs = [
      [48000, 16000],
      [16000, 48000],
      [44100, 16000],
    ] as const
    for (const [inRate, outRate] of pairs) {
      for (const aligned of [false, true]) {
        const want = runSingleShot(pcm, inRate, outRate, aligned)
        expect(want.length).toBeGreaterThan(0)
        for (const chunkSize of [1, 10, 137, 1024]) {
          const got = runChunked(pcm, inRate, outRate, aligned, chunkSize)
          const label = `${inRate}->${outRate} aligned=${aligned} chunk=${chunkSize}`
          if (inRate === 16000 && outRate === 48000) {
            // t += 1/3 drifts by ~7e-10 relative to integer `limit`, so the final boundary sample can differ by 1
            expect(Math.abs(got.length - want.length), label).toBeLessThanOrEqual(1)
            const n = Math.min(got.length, want.length)
            expect(got.subarray(0, n), label).toEqual(want.subarray(0, n))
          } else {
            expect(got, label).toEqual(want)
          }
        }
      }
    }
  })

  it('handles keep > total at high downsampling ratios with exact phase continuity', () => {
    const pcm = signal(6000)
    const pairs = [
      [48000, 1600],
      [48000, 1000],
      [48000, 1001],
      [49000, 1960],
      [768_000, 1000],
    ] as const
    for (const [inRate, outRate] of pairs) {
      for (const aligned of [false, true]) {
        const want = runSingleShot(pcm, inRate, outRate, aligned)
        expect(want.length).toBeGreaterThan(0)
        for (const chunkSize of [1, 10, 17, 100]) {
          expect(runChunked(pcm, inRate, outRate, aligned, chunkSize), `${inRate}->${outRate} aligned=${aligned} chunk=${chunkSize}`).toEqual(want)
        }
      }
    }
  })

  it('keeps state exact across empty chunks during skipped spans', () => {
    const pcm = signal(4000)
    for (const aligned of [false, true]) {
      const want = runSingleShot(pcm, 768_000, 1000, aligned)
      const r = new Resampler(768_000, 1000, aligned)
      const got: number[] = []
      const empty = new Float32Array(0)
      for (let i = 0; i < pcm.length; i += 10) {
        r.push(empty, (x) => got.push(x))
        r.push(pcm.subarray(i, Math.min(pcm.length, i + 10)), (x) => got.push(x))
        r.push(empty, (x) => got.push(x))
      }
      expect(Float32Array.from(got)).toEqual(want)
    }
  })

  it('handles Resampler.all on short inputs at high downsampling ratios', () => {
    for (const [inRate, outRate] of [
      [48000, 1000],
      [768_000, 1000],
    ] as const) {
      for (const len of [0, 1, 13, 30]) {
        const pcm = signal(len)
        const out = Resampler.all(pcm, inRate, outRate)
        expect(out.length).toBe(Math.round((len * outRate) / inRate))
      }
    }
  })
})
