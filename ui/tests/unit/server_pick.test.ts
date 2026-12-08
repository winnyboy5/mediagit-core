import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import type { LocalServer } from '@/api'

const api = vi.hoisted(() => ({
  remoteList: vi.fn(),
  remoteSetUrl: vi.fn(),
  remotePing: vi.fn(),
  push: vi.fn(),
  pull: vi.fn(),
  fetch: vi.fn(),
  serverLocalList: vi.fn(),
  serverLocalSetup: vi.fn(),
  serverLocalAdopt: vi.fn(),
  serverLocalStart: vi.fn(),
  serverLocalSetPort: vi.fn(),
  serverLocalRemove: vi.fn(),
  serverLocalLog: vi.fn(),
  serverWhoami: vi.fn(),
  serverLogin: vi.fn(),
  serverRepos: vi.fn(),
  authRun: vi.fn(),
}))
vi.mock('@/api', async (orig) => ({ ...(await orig<typeof import('@/api')>()), api }))

import { LOCAL_SERVER_LIMIT, localTarget, useServerStore } from '@/stores/server'

const URL_ = 'http://127.0.0.1:4100'
const status = (over: Partial<LocalServer> = {}): LocalServer => ({
  id: 'a1',
  name: 'Studio',
  state: 'running',
  url: URL_,
  port: 4100,
  pid: 42,
  data_dir: '/d',
  log_path: '/d/log',
  lan: false,
  ...over,
})

beforeEach(() => {
  localStorage.clear()
  setActivePinia(createPinia())
  vi.useRealTimers()
  Object.values(api).forEach((f) => f.mockReset())
  api.remoteList.mockResolvedValue({ remotes: [] })
  api.serverLocalLog.mockResolvedValue('')
  api.serverWhoami.mockResolvedValue({ auth_enabled: false, logged_in: false, identity: null })
  api.authRun.mockResolvedValue(null)
  api.remotePing.mockResolvedValue({ reachable: true, status: 200 })
})

describe('default server', () => {
  it('first add is checked, later ones are not; the star changes it', async () => {
    api.serverLocalList.mockResolvedValue([])
    const s = useServerStore()
    expect(s.defaultServer).toBeNull()
    api.serverLocalAdopt.mockResolvedValue(status())
    await s.adopt('/f', 'Studio', true)
    expect(s.defaultServer).toBe('local:a1')
    expect(JSON.parse(localStorage.getItem('mg.defaultServer')!)).toBe('local:a1')
    expect(s.addServer('https://b.example', false)).toBe(true)
    expect(s.defaultServer).toBe('local:a1')
    s.setDefault('https://b.example')
    expect(s.defaultServer).toBe('https://b.example')
  })

  it('add by an address that is a local server stores local:<id>, so a port change keeps it', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    const s = useServerStore()
    await s.init()
    s.addServer('http://localhost:4100/x', true)
    expect(s.defaultServer).toBe('local:a1')
  })

  it('removing the default clears it, with no replacement; the removed record keeps the name', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' }), status({ id: 'b2', name: 'Other', port: 4101, url: 'http://127.0.0.1:4101' })])
    api.serverLocalRemove.mockResolvedValue({ deleted: false, kept: [], outside: [] })
    const s = useServerStore()
    await s.init()
    s.setDefault('local:a1')
    await s.select('local:a1')
    await s.remove(false, '')
    expect(s.defaultServer).toBeNull()
    expect(localStorage.getItem('mg.defaultServer')).toBe('null')
    expect(s.removedServers).toEqual([{ name: 'Studio', origin: URL_ }])
    expect(JSON.parse(localStorage.getItem('mg.removedServers')!)).toEqual([{ name: 'Studio', origin: URL_ }])
  })

  it('forgetting an address default clears it', () => {
    const s = useServerStore()
    s.addServer('https://b.example', true)
    s.forgetServer('https://b.example')
    expect(s.defaultServer).toBeNull()
  })
})

describe('limit', () => {
  it('is 3, but five listed servers still load', async () => {
    api.serverLocalList.mockResolvedValue(Array.from({ length: 5 }, (_, i) => status({ id: `s${i}`, name: `S${i}`, port: 4100 + i })))
    const s = useServerStore()
    await s.init()
    expect(LOCAL_SERVER_LIMIT).toBe(3)
    expect(s.servers).toHaveLength(5)
    expect(s.atLimit).toBe(true)
  })
})

describe('health cache', () => {
  it('one probe in flight per origin; fresh for 30 s; then asks again', async () => {
    vi.useFakeTimers()
    let done!: (v: unknown) => void
    api.remotePing.mockReturnValue(new Promise((r) => (done = r)))
    const s = useServerStore()
    const a = s.checkHealth('https://s.example')
    const b = s.checkHealth('https://s.example')
    expect(api.remotePing).toHaveBeenCalledTimes(1)
    done({ reachable: true, status: 200 })
    await Promise.all([a, b])
    await s.checkHealth('https://s.example')
    expect(api.remotePing).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(31_000)
    await s.checkHealth('https://s.example')
    expect(api.remotePing).toHaveBeenCalledTimes(2)
    await s.checkHealth('https://s.example', true)
    expect(api.remotePing).toHaveBeenCalledTimes(3)
  })

  it('401 is reachable; refused is unreachable', async () => {
    const s = useServerStore()
    api.remotePing.mockResolvedValueOnce({ reachable: true, status: 401 })
    expect((await s.checkHealth('https://a.example')).reachable).toBe(true)
    api.remotePing.mockResolvedValueOnce({ reachable: false, reason: 'refused' })
    expect((await s.checkHealth('https://b.example')).reachable).toBe(false)
  })

  it('a ping that throws counts as unreachable (never as fine)', async () => {
    api.remotePing.mockRejectedValue({ code: 'spawn_failed', message: 'x' })
    expect((await useServerStore().checkHealth('https://a.example')).reachable).toBe(false)
  })
})

describe('stateOf (what the top bar chip shows)', () => {
  it('local running / stopped, external reachable / unreachable, removed, unlisted, folder, none', async () => {
    api.serverLocalList.mockResolvedValue([status(), status({ id: 'b2', name: 'Other', state: 'stopped', url: null, port: 4101 })])
    const s = useServerStore()
    await s.init()
    s.removedServers.push({ name: 'Old', origin: 'http://127.0.0.1:4300' })
    expect(s.stateOf('http://127.0.0.1:4100/x')).toMatchObject({ state: 'running', label: 'Studio' })
    expect(s.stateOf('http://127.0.0.1:4101/x')).toMatchObject({ state: 'stopped', label: 'Other' })
    expect(s.stateOf('http://localhost:4300/x')).toMatchObject({ state: 'removed', label: 'Old' })
    expect(s.stateOf('http://127.0.0.1:4999/x')).toMatchObject({ state: 'unlisted' })
    expect(s.stateOf('D:\\x')).toMatchObject({ state: 'folder' })
    expect(s.stateOf(null)).toMatchObject({ state: 'none' })
    expect(s.stateOf('https://ext.example/x').state).toBe('checking')
    await s.checkHealth('https://ext.example')
    expect(s.stateOf('https://ext.example/x')).toMatchObject({ state: 'running', label: 'ext.example' })
    await s.checkHealth('https://down.example')
    api.remotePing.mockResolvedValueOnce({ reachable: false, reason: 'timeout' })
    await s.checkHealth('https://down.example', true)
    expect(s.stateOf('https://down.example/x').state).toBe('unreachable')
  })
})

describe('before Send / Get latest', () => {
  it('a running local server and folder remotes go straight through', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    const s = useServerStore()
    await s.init()
    expect(await s.preflight('http://127.0.0.1:4100/x', 'send')).toEqual({ ok: true })
    expect(await s.preflight('/srv/remote', 'send')).toEqual({ ok: true })
    expect(await s.preflight(null, 'send')).toEqual({ ok: true })
  })

  it('stopped local server: asks; Start starts it and the buttons stay locked until done', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    let up!: (v: LocalServer) => void
    api.serverLocalStart.mockReturnValue(new Promise((r) => (up = r)))
    const s = useServerStore()
    await s.init()
    const p = s.preflight('http://127.0.0.1:4100/x', 'send')
    await vi.waitFor(() => expect(s.startPrompt).toMatchObject({ name: 'Studio', verb: 'send' }))
    expect(s.gating).toBe(true)
    s.answerStart(true, false)
    await vi.waitFor(() => expect(api.serverLocalStart).toHaveBeenCalledWith('a1'))
    expect(s.gating).toBe(true)
    up(status())
    expect(await p).toEqual({ ok: true })
    expect(s.gating).toBe(false)
    expect(localStorage.getItem('mg.autoStartLocal')).toBeNull()
  })

  it('Cancel runs nothing; the checkbox is kept only with Start', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    const s = useServerStore()
    await s.init()
    const p = s.preflight('http://127.0.0.1:4100/x', 'get')
    await vi.waitFor(() => expect(s.startPrompt).not.toBeNull())
    s.answerStart(false, true)
    expect(await p).toEqual({ ok: false, reason: 'cancelled' })
    expect(api.serverLocalStart).not.toHaveBeenCalled()
    expect(s.autoStart).toBe(false)
  })

  it('"Start local servers without asking" starts silently', async () => {
    localStorage.setItem('mg.autoStartLocal', 'true')
    setActivePinia(createPinia())
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    api.serverLocalStart.mockResolvedValue(status())
    const s = useServerStore()
    await s.init()
    expect(await s.preflight('http://127.0.0.1:4100/x', 'send')).toEqual({ ok: true })
    expect(s.startPrompt).toBeNull()
    expect(api.serverLocalStart).toHaveBeenCalledTimes(1)
  })

  it('a start that fails on a busy port stops the sync with the port problem', async () => {
    localStorage.setItem('mg.autoStartLocal', 'true')
    setActivePinia(createPinia())
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    api.serverLocalStart.mockRejectedValue({ code: 'port_in_use', message: 'raw' })
    const s = useServerStore()
    await s.init()
    const r = await s.preflight('http://127.0.0.1:4100/x', 'send')
    expect(r).toMatchObject({ ok: false, reason: 'failed' })
    expect(r.ok === false && r.error?.code).toBe('port_in_use')
    expect(s.gating).toBe(false)
  })

  it('external server that does not answer: plain message, no sync, no start offer', async () => {
    api.remotePing.mockResolvedValue({ reachable: false, reason: 'refused' })
    const s = useServerStore()
    const r = await s.preflight('https://down.example/x', 'send')
    expect(r).toMatchObject({ ok: false, reason: 'unreachable' })
    expect(r.ok === false && r.error?.message).toMatch(/down\.example/)
    expect(s.startPrompt).toBeNull()
  })

  it('external server answering 401 goes through', async () => {
    api.remotePing.mockResolvedValue({ reachable: true, status: 401 })
    expect(await useServerStore().preflight('https://ext.example/x', 'get')).toEqual({ ok: true })
  })
})

describe('port change', () => {
  it('writes the port, then finds the repos that used the old address and re-points them', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    api.serverLocalSetPort.mockResolvedValue(status({ state: 'stopped', url: null, port: 4200 }))
    const repo = (await import('@/stores/repo')).useRepoStore()
    repo.path = '/repos/hero'
    api.remoteList.mockImplementation(async (p: string) =>
      p === '/repos/hero' ? { remotes: [{ name: 'origin', url: 'http://localhost:4100/team/hero' }, { name: 'other', url: 'https://x.example/y' }] } : { remotes: [] },
    )
    const s = useServerStore()
    await s.init()
    const r = await s.changePort('a1', 4200)
    expect(api.serverLocalSetPort).toHaveBeenCalledWith('a1', 4200)
    expect(r).toEqual({ ok: true, repos: ['/repos/hero'], from: URL_, to: 'http://127.0.0.1:4200' })
    expect(await s.retarget(['/repos/hero'], r.ok ? r.from : '', r.ok ? r.to : '')).toBe(1)
    expect(api.remoteSetUrl).toHaveBeenCalledTimes(1)
    expect(api.remoteSetUrl).toHaveBeenCalledWith('/repos/hero', 'origin', 'http://127.0.0.1:4200/team/hero', false)
  })

  it('a refused port keeps the reason', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    api.serverLocalSetPort.mockRejectedValue({ code: 'port_taken', message: 'raw' })
    const s = useServerStore()
    await s.init()
    const r = await s.changePort('a1', 4101)
    expect(r.ok).toBe(false)
    expect(s.actionError?.code).toBe('port_taken')
  })
})

describe('picker data', () => {
  it('repo list per origin: signed out asks to sign in; signed in lists; no accounts lists', async () => {
    const s = useServerStore()
    api.serverWhoami.mockResolvedValueOnce({ auth_enabled: true, logged_in: false, identity: null })
    expect(await s.reposOn('https://s.example')).toEqual({ state: 'signin' })
    api.serverWhoami.mockResolvedValueOnce({ auth_enabled: true, logged_in: true, identity: { role: 'member' } })
    api.serverRepos.mockResolvedValue({ repos: [{ name: 'hero' }] })
    expect(await s.reposOn('https://s.example')).toEqual({ state: 'ok', names: ['hero'] })
  })
  it('local targets come before remote ones', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    const s = useServerStore()
    await s.init()
    s.addServer('https://b.example', false)
    expect(s.pickable.map((t) => t.id)).toEqual([localTarget('a1'), 'https://b.example'])
  })
})

describe('review fixes', () => {
  it('retarget also rewrites a matching push address, with the push flag', async () => {
    api.remoteList.mockResolvedValue({ remotes: [{ name: 'origin', url: 'http://localhost:4100/t/h', push_url: 'http://127.0.0.1:4100/t/h' }] })
    const s = useServerStore()
    await s.retarget(['/r'], URL_, 'http://127.0.0.1:4200')
    expect(api.remoteSetUrl).toHaveBeenCalledWith('/r', 'origin', 'http://127.0.0.1:4200/t/h', false)
    expect(api.remoteSetUrl).toHaveBeenCalledWith('/r', 'origin', 'http://127.0.0.1:4200/t/h', true)
  })

  it('preflight loads the server list first when it has not loaded', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null })])
    const s = useServerStore()
    const p = s.preflight('http://127.0.0.1:4100/x', 'send')
    await vi.waitFor(() => expect(s.startPrompt).not.toBeNull())
    s.answerStart(false, false)
    expect(await p).toEqual({ ok: false, reason: 'cancelled' })
  })

  it('Send checks the send address, Get latest the fetch address', async () => {
    const { useRepoStore } = await import('@/stores/repo')
    const { useSyncStore } = await import('@/stores/sync')
    useRepoStore().path = '/r'
    api.remoteList.mockResolvedValue({ remotes: [{ name: 'origin', url: 'https://up.example/h', push_url: 'https://down.example/h' }] })
    api.remotePing.mockImplementation(async (u: string) => (u.includes('down') ? { reachable: false, reason: 'refused' } : { reachable: true }))
    api.pull.mockResolvedValue({ remote: 'origin', result: 'up_to_date', objects_received: 0, bytes_downloaded: 0 })
    const sy = useSyncStore()
    await sy.refresh()
    expect(sy.sendUrl).toBe('https://down.example/h')
    await sy.run('push')
    expect(sy.actionError?.message).toMatch(/down\.example/)
    expect(api.push).not.toHaveBeenCalled()
    sy.actionError = null
    await sy.run('pull')
    expect(api.remotePing).toHaveBeenLastCalledWith('https://up.example')
  })

  it('a busy port names the port, from the message or the failing server', async () => {
    const { toApiError } = await import('@/api')
    expect(toApiError({ code: 'port_in_use', message: 'port 4100 is used by another program' }).message).toBe('Port 4100 is used by another program. Use Change port to pick another one.')
    localStorage.setItem('mg.autoStartLocal', 'true')
    setActivePinia(createPinia())
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped', url: null, port: 4377 })])
    api.serverLocalStart.mockRejectedValue({ code: 'port_in_use', message: 'raw' })
    const s = useServerStore()
    await s.init()
    const r = await s.preflight('http://127.0.0.1:4377/x', 'send')
    expect(r.ok === false && r.error?.message).toMatch(/^Port 4377 is used/)
  })
})
