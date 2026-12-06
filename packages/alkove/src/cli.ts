import { copyFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

import { copyModels, modelsFor } from './copy-models'
import { configure, loadModel } from './loader'
import { ENGINE_WASM } from './manifest'

const USAGE = `alkove models <dir> [focus cue spot timbre lex | spot-<lang> lex-<lang>]

Copies what the installed version of alkove loads into <dir>, for self-hosting:
the models (downloaded from Hugging Face at the pinned revision, sha256 checked),
alkove-engine.wasm, alkove-worker.js and alkove-worklet.js. spot brings Cue and
every language's top, lex every language; spot-fr brings Cue, Spot's bottom and
French only, a second spot-<lang> the language head, focus brings Timbre.

Then: Alkove.configure({ modelBaseUrl: '/<dir>/', assetBaseUrl: '/<dir>/' })`

async function main(argv: string[]): Promise<void> {
  const [command, dir, ...names] = argv
  if (command !== 'models' || !dir) {
    console.log(USAGE)
    process.exitCode = command ? 1 : 0
    return
  }
  const wanted = modelsFor(names)
  configure({})
  await copyModels(dir, wanted, loadModel)
  const here = dirname(fileURLToPath(import.meta.url))
  for (const f of [ENGINE_WASM.file, 'alkove-worker.js', 'alkove-worklet.js']) {
    await copyFile(join(here, f), join(dir, f))
    console.log(f)
  }
}

main(process.argv.slice(2)).catch((e) => {
  console.error(String(e?.message ?? e))
  process.exitCode = 1
})
