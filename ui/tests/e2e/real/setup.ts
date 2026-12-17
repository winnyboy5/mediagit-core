import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

// Global setup for the real-app suite. Returns the teardown (Playwright runs a function
// returned from globalSetup after the run). Specs read the JSON state file named by
// TW_E2E_STATE; teardown stops exactly the PIDs this file spawned, as process trees.

export interface E2EState {
  root: string
  repo: string // the fixture repo the app opens
  clone2: string // path for the second clone (created by the spec)
  locked: string // encrypted fixture repo (W3 security tests)
  passphrase: string // its passphrase: a test value
  remoteUrl: string
  cli: string
  cdpPort: number
  serverPort: number
  pids: number[]
  tempDirs: string[]
  env: Record<string, string>
}

const uiDir = resolve(import.meta.dirname, '..', '..', '..')
const repoRoot = resolve(uiDir, '..')
const AUTHOR = { TAKEWHALE_AUTHOR_NAME: 'E2E Tester', TAKEWHALE_AUTHOR_EMAIL: 'e2e@example.test' }

export function readState(): E2EState {
  const p = process.env.TW_E2E_STATE
  if (!p) throw new Error('TW_E2E_STATE not set: run through playwright.real.config.ts')
  return JSON.parse(readFileSync(p, 'utf8')) as E2EState
}

function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer()
    s.once('error', fail)
    s.listen(0, '127.0.0.1', () => {
      const port = (s.address() as { port: number }).port
      s.close(() => ok(port))
    })
  })
}

// A probe throws this to abort waitFor at once (e.g. the process it waits on has died).
class FatalProbeError extends Error {}

async function waitFor(what: string, ms: number, probe: () => Promise<boolean>) {
  const end = Date.now() + ms
  let last = ''
  while (Date.now() < end) {
    try {
      if (await probe()) return
    } catch (e) {
      if (e instanceof FatalProbeError) throw e
      last = String(e)
    }
    await new Promise((r) => setTimeout(r, 500))
  }
  throw new Error(`timed out after ${ms / 1000}s waiting for ${what}${last ? ` (${last})` : ''}`)
}

const up = async (url: string) => (await fetch(url)).ok

function killTree(pid: number) {
  try {
    execFileSync('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' })
  } catch {
    // already gone
  }
}

export default async function globalSetup() {
  const exe = process.env.TW_E2E_DESKTOP_EXE ?? join(repoRoot, 'target', 'debug', 'takewhale-desktop.exe')
  const cli = process.env.TW_E2E_CLI ?? join(repoRoot, 'target', 'debug', 'takewhale.exe')
  const server = process.env.TW_E2E_SERVER ?? join(repoRoot, 'target', 'debug', 'takewhale-server.exe')
  const cdpPort = Number(process.env.TW_E2E_CDP_PORT ?? 9333)
  for (const [k, p] of [['desktop exe', exe], ['cli', cli], ['server', server]] as const) {
    if (!existsSync(p)) throw new Error(`${k} not found: ${p} (build the debug binaries or set TW_E2E_*)`)
  }

  const root = mkdtempSync(join(tmpdir(), 'tw-e2e-'))
  const logs = join(root, 'logs')
  mkdirSync(logs)
  const state: E2EState = {
    root, repo: join(root, 'hero-film'), clone2: join(root, 'second-clone'), locked: join(root, 'locked-film'), passphrase: 'e2e-Correct-Horse-9', remoteUrl: '', cli, cdpPort,
    serverPort: 0, pids: [], tempDirs: [root], env: { ...AUTHOR },
  }
  const statePath = join(root, 'state.json')
  process.env.TW_E2E_STATE = statePath
  const save = () => writeFileSync(statePath, JSON.stringify(state, null, 2))
  const env = { ...process.env, ...AUTHOR, TAKEWHALE_CDC_SEED: '20260716' }
  const tw = (cwd: string, ...args: string[]) => execFileSync(cli, args, { cwd, env, encoding: 'utf8' })

  // Machine mode with the passphrase as one stdin line, the way the desktop app drives the CLI.
  const twIn = (cwd: string, input: string, ...args: string[]) =>
    execFileSync(cli, ['--machine', '--secret-stdin', ...args], { cwd, env, encoding: 'utf8', input: `${input}\n` })

  const teardown = async () => {
    for (const pid of [...state.pids].reverse()) killTree(pid)
    await new Promise((r) => setTimeout(r, 1000))
    if (process.env.TW_E2E_KEEP === '1') return
    for (const d of state.tempDirs) rmSync(d, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 })
  }
  const start = (cmd: string, args: string[], name: string, extra: Record<string, string> = {}, shell = false, hide = true): ChildProcess => {
    const out = openSync(join(logs, `${name}.log`), 'a')
    const p = spawn(cmd, args, { env: { ...env, ...extra }, stdio: ['ignore', out, out], shell, windowsHide: hide })
    if (!p.pid) throw new Error(`could not start ${name}`)
    state.pids.push(p.pid)
    save()
    return p
  }

  let app: ChildProcess | undefined
  const wvData = join(root, 'webview2')
  let appExit = 'desktop app not started'
  try {
    // --- local server: a bare repo dir with a filesystem backend, as the QA suite does ---
    const srvDir = join(root, 'server')
    const repoName = 'hero-film'
    const srvRepo = join(srvDir, 'repos', repoName)
    mkdirSync(srvRepo, { recursive: true })
    tw(root, 'init', '--bare', srvRepo)
    const fwd = (p: string) => p.replace(/\\/g, '/')
    writeFileSync(join(srvRepo, '.takewhale', 'config.toml'), `[storage]\nbackend = "filesystem"\nbase_path = "${fwd(join(srvDir, 'storage'))}"\n`)
    // a second server repo for the encrypted fixture
    const lockedSrv = join(srvDir, 'repos', 'locked-film')
    mkdirSync(lockedSrv, { recursive: true })
    tw(root, 'init', '--bare', lockedSrv)
    writeFileSync(join(lockedSrv, '.takewhale', 'config.toml'), `[storage]\nbackend = "filesystem"\nbase_path = "${fwd(join(srvDir, 'storage-locked'))}"\n`)
    state.serverPort = await freePort()
    writeFileSync(join(srvDir, 'server.toml'), `port = ${state.serverPort}\nhost = "127.0.0.1"\nrepos_dir = "${fwd(join(srvDir, 'repos'))}"\nenable_rate_limiting = true\n\n[encryption]\nenabled = true\nmaster_key_path = "${fwd(join(srvDir, 'master.key'))}"\n`)
    writeFileSync(join(srvDir, 'master.key'), '00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff') // test-only server master key
    start(server, ['--config', join(srvDir, 'server.toml')], 'server')
    const base = `http://127.0.0.1:${state.serverPort}`
    await waitFor('takewhale-server health', 60_000, () => up(`${base}/health`))
    state.remoteUrl = `${base}/${repoName}`

    // --- fixture repo via the real CLI ---
    mkdirSync(state.repo)
    tw(state.repo, 'init')
    writeFileSync(join(state.repo, 'notes.txt'), 'first draft\n')
    mkdirSync(join(state.repo, 'art'))
    // ~6 MB deterministic pseudo-random bytes (a binary-ish asset worth locking)
    const bin = Buffer.alloc(6 * 1024 * 1024)
    let x = 0x9e3779b9
    for (let i = 0; i < bin.length; i++) {
      x = (Math.imul(x, 1664525) + 1013904223) >>> 0
      bin[i] = x >>> 24
    }
    writeFileSync(join(state.repo, 'art', 'hero.bin'), bin)
    writeFileSync(join(state.repo, 'README.md'), '# hero-film\n')
    tw(state.repo, 'add', '.')
    tw(state.repo, 'commit', '-m', 'Initial fixture')
    tw(state.repo, 'remote', 'add', 'origin', state.remoteUrl)
    tw(state.repo, 'push', '-u', 'origin', 'main')

    // --- encrypted fixture repo: key init and every later read take the passphrase on stdin ---
    mkdirSync(state.locked)
    tw(state.locked, 'init')
    twIn(state.locked, state.passphrase, 'key', 'init')
    writeFileSync(join(state.locked, 'secret.txt'), 'classified storyboard\n')
    twIn(state.locked, state.passphrase, 'add', '.')
    twIn(state.locked, state.passphrase, 'commit', '-m', 'Encrypted initial')
    tw(state.locked, 'remote', 'add', 'origin', `${base}/locked-film`)

    // --- Vite dev server (the debug desktop build loads http://localhost:5173) ---
    const devUp = await up('http://localhost:5173').catch(() => false)
    if (!devUp) {
      start('pnpm', ['dev', '--port', '5173', '--strictPort'], 'vite', {}, true)
      await waitFor('vite on :5173', 90_000, () => up('http://localhost:5173'))
    }

    // --- desktop app with a CDP port on its WebView2 ---
    // windowsHide: false matches qa-live/env.ts; a hidden window may keep WebView2 from opening CDP.
    app = start(exe, [], 'desktop', {
      TAKEWHALE_DESKTOP_CLI: cli,
      // W5: the app starts its own local server from an isolated data folder.
      TAKEWHALE_DESKTOP_SERVER: server,
      TAKEWHALE_DESKTOP_SERVER_DIR: join(root, 'app-server'),
      // R-03: the app's last-repo record, kept out of the user's app data.
      TAKEWHALE_DESKTOP_STATE_DIR: join(root, 'app-state'),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort}`,
      WEBVIEW2_USER_DATA_FOLDER: wvData,
    }, false, false)
    appExit = 'desktop app still running'
    app.once('exit', (c, s) => {
      // Code 0 right after start is usually the single-instance plugin handing off to a
      // Takewhale desktop that is already open (it focuses that window and exits).
      const hint = c === 0 ? ' (another takewhale-desktop already running? single-instance hands off and exits)' : ''
      appExit = `desktop app exited (code ${c ?? s})${hint}`
    })
    await waitFor(`CDP on :${cdpPort} (is another app already using it?)`, 60_000, async () => {
      if (app!.exitCode !== null || app!.signalCode !== null) throw new FatalProbeError(`${appExit}; see desktop.log tail above`)
      return up(`http://127.0.0.1:${cdpPort}/json/version`)
    })
    save()
  } catch (e) {
    // Diagnostics before teardown deletes the logs; each step is guarded so it cannot mask `e`.
    try {
      for (const f of readdirSync(logs)) {
        try {
          const tail = readFileSync(join(logs, f), 'utf8').split(/\r?\n/).slice(-80).join('\n')
          console.error(`--- ${f} (tail) ---\n${tail}`)
        } catch (re) {
          console.error(`--- ${f}: unreadable (${re}) ---`)
        }
      }
      console.error(`desktop pid ${app?.pid} alive=${app ? app.exitCode === null && app.signalCode === null : false}; ${appExit}`)
    } catch {
      // diagnostics are best-effort
    }
    if (process.platform === 'win32') {
      // CDP never answered: show who runs WebView2, where it wrote its port file, and what listens.
      const ps = `
$ErrorActionPreference = 'Continue'
$wv = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'"
Write-Output '--- msedgewebview2 processes ---'
$wv | ForEach-Object { $c = [string]$_.CommandLine; "$($_.ProcessId) parent=$($_.ParentProcessId) $c" }
Write-Output '--- DevToolsActivePort files ---'
foreach ($d in @($env:TW_DIAG_WV, (Join-Path $env:LOCALAPPDATA 'com.takewhale.desktop'))) {
  if ($d -and (Test-Path $d)) { Get-ChildItem $d -Recurse -Filter DevToolsActivePort -Force -ErrorAction SilentlyContinue | ForEach-Object { "$($_.FullName): $((Get-Content $_.FullName -Raw))" } }
}
Write-Output '--- Edge / WebView2 policies (a policy can drop --remote-debugging-port) ---'
foreach ($k in 'HKLM:\\SOFTWARE\\Policies\\Microsoft\\Edge', 'HKCU:\\Software\\Policies\\Microsoft\\Edge', 'HKLM:\\SOFTWARE\\WOW6432Node\\Policies\\Microsoft\\Edge') {
  if (Test-Path $k) { @(Get-Item $k) + @(Get-ChildItem $k -Recurse -ErrorAction SilentlyContinue) | ForEach-Object { $key = $_; "$($key.Name): " + (($key.GetValueNames() | ForEach-Object { "$_=$($key.GetValue($_))" }) -join '; ') } } else { "$k : (none)" }
}
Write-Output '--- listening sockets of desktop + webview2 ---'
$pids = @([int]$env:TW_DIAG_PID) + @($wv | ForEach-Object { [int]$_.ProcessId })
Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { $pids -contains $_.OwningProcess } | ForEach-Object { "$($_.LocalAddress):$($_.LocalPort) pid=$($_.OwningProcess)" }
`
      try {
        const out = execFileSync('powershell', ['-NoProfile', '-Command', ps], {
          encoding: 'utf8', timeout: 30_000, env: { ...process.env, TW_DIAG_WV: wvData, TW_DIAG_PID: String(app?.pid ?? 0) },
        })
        console.error(out)
      } catch (de) {
        console.error(`webview2 diagnostics failed: ${de}`)
      }
    }
    await teardown()
    throw e
  }
  return teardown
}
