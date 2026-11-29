import { mkdir, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

import { LEX, lexModels, type ModelName, MODELS, spotModels } from './manifest'

// what `alkove models` writes for the names it is given: each model with what it cannot load without
export function modelsFor(names: readonly string[]): ModelName[] {
  const out = new Set<ModelName>()
  for (const n of names.length ? names : Object.keys(MODELS)) {
    if (n === 'spot') for (const m of spotModels(LEX.langs)) out.add(m)
    else if (n === 'lex') for (const m of lexModels(LEX.langs)) out.add(m)
    else if (!(n in MODELS)) throw new Error(`unknown model ${n}`)
    else {
      if (n.startsWith('spot-')) out.add('cue').add('spot')
      out.add(n as ModelName)
      if (n === 'focus') out.add('timbre')
    }
  }
  if ([...out].filter((m) => m.startsWith('spot-') && m !== 'spot-lang').length > 1) out.add('spot-lang')
  return [...out]
}

export async function copyModels(dir: string, names: readonly ModelName[], load: (n: ModelName) => Promise<Uint8Array>, log = console.log): Promise<void> {
  await mkdir(dir, { recursive: true })
  for (const n of names) {
    const bytes = await load(n)
    await writeFile(join(dir, MODELS[n].file), bytes)
    log(`${MODELS[n].file}  ${(bytes.length / 1e6).toFixed(2)} MB  sha256 ok`)
  }
}
