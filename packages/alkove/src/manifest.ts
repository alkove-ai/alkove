import { MODELS_JSON } from './models.generated'

export { ENGINE_WASM } from './engine.generated'
export { HF_ORG } from './models.generated'

// Spot is its shared bottom (`spot`), a top per language and its language head (`spot-lang`), Lex a file per language
export type ModelName = 'focus' | 'cue' | 'spot' | 'spot-lang' | 'timbre' | `spot-${Lang}` | `lex-${Lang}`

export interface ModelFile {
  name: string
  file: string
  bytes: number
  sha256: string
  // the Hugging Face commit a model is read at (sha256 checked either way); the wasm has none, it comes with the package
  revision?: string
}

export const RATE = 16000

// from crates/core/models.json, the manifest every SDK reads
export const MODELS: Record<ModelName, ModelFile> = MODELS_JSON

export const FOCUS = {
  chunk: 256,
  print: 192,
  lag: 256,
}

export const CUE = {
  chunk: 480,
  lagSteps: 1,
}

export const SPOT = {
  chunk: 480,
  classes: 66,
  lagSteps: 3,
  speechLagSteps: 1,
  frame: 0.03,
}

// what a print or a word is bound to: a model republished under the same name with other weights does not match
export const modelId = (m: ModelName) => `${MODELS[m].name}@${MODELS[m].sha256.slice(0, 12)}`

export const TIMBRE = {
  model: modelId('timbre'),
  window: 24000,
  min: 1400,
  max: 32000,
  dim: 192,
}

export const LEX = {
  langs: ['fr', 'en', 'es', 'pt', 'it', 'ca', 'ro', 'de', 'nl', 'pl', 'sv'] as const,
  beams: 3,
  bos: 66,
  eos: 67,
  vocab: 68,
  word: 33,
  steps: 39,
}

export type Lang = (typeof LEX.langs)[number]

// Cue's file (Spot reads its speech plan), Spot's bottom, these languages' tops, and the language head for two languages or more
export const spotModels = (langs: readonly Lang[]): ModelName[] => ['cue', 'spot', ...langs.map((l) => `spot-${l}` as const), ...(new Set(langs).size > 1 ? (['spot-lang'] as const) : [])]
export const lexModels = (langs: readonly Lang[]): ModelName[] => langs.map((l) => `lex-${l}` as const)
