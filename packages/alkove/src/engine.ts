// the engine and the core's text-to-speech, for an app that brings its own voice model: no worker, nothing downloaded
export { Alk } from './engine/alk'
export type { Model } from './engine/alk'
export { NativeTts } from './core/native'

// the wasm beside this file, which a bundler copies when it sees this form
export const engineWasm = (): URL => new URL('./alkove-engine.wasm', import.meta.url)
