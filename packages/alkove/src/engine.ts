// the engine and the core's text-to-speech, for an app that brings its own voice model: no worker, nothing downloaded
export { Alk } from './engine/alk'
export type { Model } from './engine/alk'
export { NativeTts } from './core/native'
export type { SpokenPart } from './core/native'

// the wasm beside this file, the SDK's with text-to-speech; a bundler copies it when it sees this form
export const engineWasm = (): URL => new URL('./alkove-engine-tts.wasm', import.meta.url)
