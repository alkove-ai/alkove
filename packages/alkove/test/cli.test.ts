import { createHash } from 'node:crypto'
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { afterEach, describe, expect, it } from 'vitest'

import { copyModels, modelsFor } from '../src/copy-models'
import { LEX, MODELS } from '../src/manifest'
import { modelBytes } from './helpers'

const dirs: string[] = []
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true })
})

describe('alkove models', () => {
  it('spot brings Cue, the bottom, every top and the language head; lex every language', () => {
    expect(modelsFor(['spot', 'lex'])).toEqual(['cue', 'spot', ...LEX.langs.map((l) => `spot-${l}`), 'spot-lang', ...LEX.langs.map((l) => `lex-${l}`)])
  })

  it('a language alone, and Focus with Timbre', () => {
    expect(modelsFor(['spot-fr', 'lex-fr'])).toEqual(['cue', 'spot', 'spot-fr', 'lex-fr'])
    expect(modelsFor(['spot-fr', 'spot-en'])).toEqual(['cue', 'spot', 'spot-fr', 'spot-en', 'spot-lang'])
    expect(modelsFor(['focus'])).toEqual(['focus', 'timbre'])
    expect(modelsFor([]).sort()).toEqual(Object.keys(MODELS).sort())
    expect(() => modelsFor(['spot-xx'])).toThrow('unknown model spot-xx')
  })

  it('writes spot lex as the manifest names them', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'alkove-models-'))
    dirs.push(dir)
    const names = modelsFor(['spot', 'lex'])
    await copyModels(dir, names, async (n) => modelBytes(n), () => {})
    expect(readdirSync(dir).sort()).toEqual(names.map((n) => MODELS[n].file).sort())
    for (const n of names) expect(createHash('sha256').update(readFileSync(join(dir, MODELS[n].file))).digest('hex')).toBe(MODELS[n].sha256)
  })
})
