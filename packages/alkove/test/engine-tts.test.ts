import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, it } from 'vitest'

const dist = join(import.meta.dirname, '../dist')
const exported = async (wasm: string | URL) => new Set(WebAssembly.Module.exports(await WebAssembly.compile(readFileSync(wasm))).map((e) => e.name))

it('text-to-speech is in the wasm of alkove/engine only', async () => {
  const { engineWasm } = (await import(join(dist, 'engine.js'))) as typeof import('../src/engine')
  const [sdk, tts] = [await exported(join(dist, 'alkove-engine.wasm')), await exported(engineWasm())]
  expect([...tts].filter((n) => !sdk.has(n)).sort()).toEqual(['alk_tts', 'alk_tts_free', 'alk_tts_info', 'alk_tts_speak'])
  expect([...sdk].filter((n) => !tts.has(n))).toEqual([])
})
