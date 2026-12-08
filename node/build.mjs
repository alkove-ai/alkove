// node/build.mjs [--target <rust triple>]: the addon for this machine or that target, as its npm package in node/build/<name>
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'
import { execFileSync } from 'node:child_process'

const workspace = join(import.meta.dirname, '..')
const at = process.argv.indexOf('--target')
const target = at > 0 ? process.argv[at + 1] : null
const host = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(/^host: (.+)$/m)[1]
const triple = target ?? host

const arch = { x86_64: 'x64', aarch64: 'arm64' }[triple.split('-')[0]]
const os = triple.includes('apple') ? 'darwin' : triple.includes('windows') ? 'win32' : triple.includes('linux') ? 'linux' : null
if (!arch || !os) throw new Error(`no npm package for ${triple}`)
const libc = os === 'linux' ? (triple.endsWith('musl') ? 'musl' : 'gnu') : null
const name = `node-${os}-${arch}${libc ? `-${libc}` : ''}`

// no home directory in the binary, the same bytes on every machine
const sysroot = execFileSync('rustc', ['--print', 'sysroot'], { encoding: 'utf8' }).trim()
const cargoHome = process.env.CARGO_HOME ?? join(homedir(), '.cargo')
const flags = [`--remap-path-prefix=${sysroot}=/rust`, `--remap-path-prefix=${workspace}=/alkove`, `--remap-path-prefix=${cargoHome}=/cargo`]
execFileSync('cargo', ['build', '--profile', 'node', '-p', 'alkove-node', ...(target ? ['--target', target] : [])], { cwd: workspace, stdio: 'inherit', env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f') } })
const lib = { darwin: 'libalkove_node.dylib', win32: 'alkove_node.dll', linux: 'libalkove_node.so' }[os]

const sdk = JSON.parse(readFileSync(join(workspace, 'packages/alkove/package.json'), 'utf8'))
const out = join(workspace, 'node/build', name)
rmSync(out, { recursive: true, force: true })
mkdirSync(out, { recursive: true })
copyFileSync(join(workspace, 'target', ...(target ? [target] : []), 'node', lib), join(out, 'alkove.node'))
for (const f of ['LICENSE', 'NOTICE']) copyFileSync(join(workspace, f), join(out, f))
writeFileSync(
  join(out, 'package.json'),
  `${JSON.stringify(
    {
      name: `@alkove/${name}`,
      version: sdk.version,
      description: `The native core of alkove for Node on ${os} ${arch}${libc ? ` ${libc}` : ''}: alkove loads it when it is installed, its wasm otherwise.`,
      homepage: sdk.homepage,
      repository: { ...sdk.repository, directory: 'node' },
      author: sdk.author,
      license: sdk.license,
      os: [os],
      cpu: [arch],
      ...(libc ? { libc: [libc === 'gnu' ? 'glibc' : 'musl'] } : {}),
      main: 'alkove.node',
      files: ['alkove.node', 'LICENSE', 'NOTICE'],
    },
    null,
    2,
  )}\n`,
)
writeFileSync(join(out, 'README.md'), `# @alkove/${name}\n\nThe native core of alkove (https://www.npmjs.com/package/alkove) for Node on ${os} ${arch}${libc ? ` (${libc})` : ''}. Install \`alkove\`, not this package: it comes with it as an optional dependency, and alkove runs its wasm where none matches.\n`)
console.log(`node/build/${name}: ${(readFileSync(join(out, 'alkove.node')).length / 1024).toFixed(0)} KB`)
