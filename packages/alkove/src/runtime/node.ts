import { loadAddon, NodeEngine } from '../core/addon'
import { type CallEngine, WasmEngine } from '../core/engine'
import { Alk } from '../engine/alk'
import { loadFile, loadModel } from '../loader'
import { ENGINE_WASM, type ModelName } from '../manifest'
import { makeCalls } from './calls'

// Node: the platform's native addon when its package is installed, else the browser's wasm engine, in the caller's thread
export class NodeBackend {
  private engine: CallEngine | null = null
  private boot: Promise<void> | null = null
  private bytes = new Map<ModelName, Uint8Array>()
  readonly calls = makeCalls(() => this.engine!)

  async ready(names: ModelName[]): Promise<this> {
    // one engine for calls that start together: handles of one instance mean nothing to another
    await (this.boot ??= (async () => {
      const addon = await loadAddon()
      if (addon) {
        this.engine = new NodeEngine(addon, (name) => this.bytes.get(name))
        return
      }
      const wasm = await loadFile(ENGINE_WASM, undefined, new URL('./alkove-engine.wasm', import.meta.url).href)
      const alk = await Alk.create(await WebAssembly.compile(wasm as Uint8Array<ArrayBuffer>))
      this.engine = new WasmEngine(alk, (name) => this.bytes.get(name)!)
    })().catch((e) => {
      this.boot = null
      throw e
    }))
    for (const n of names) if (!this.bytes.has(n)) this.bytes.set(n, await loadModel(n))
    return this
  }
}
