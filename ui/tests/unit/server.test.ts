import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import type { LocalServer } from '@/api'

const api = vi.hoisted(() => ({
  remoteList: vi.fn(),
  serverLocalList: vi.fn(),
  serverLocalAdopt: vi.fn(),
  serverLocalInfo: vi.fn(),
  serverLocalRemove: vi.fn(),
  serverLocalDiscover: vi.fn(),
  authRun: vi.fn(),
  serverLocalSetup: vi.fn(),
  serverLocalStart: vi.fn(),
  serverLocalStop: vi.fn(),
  serverLocalLog: vi.fn(),
  serverLocalSetNetwork: vi.fn(),
  serverStorageTest: vi.fn(),
  serverWhoami: vi.fn(),
  serverLogin: vi.fn(),
  serverUsers: vi.fn(),
  serverUserCreate: vi.fn(),
  serverUserSetRole: vi.fn(),
  serverUserDisable: vi.fn(),
  serverUserEnable: vi.fn(),
  serverUserResetPassword: vi.fn(),
  serverGrantSet: vi.fn(),
  serverUserGrants: vi.fn(),
  serverRepoAccess: vi.fn(),
  serverGrantRemove: vi.fn(),
  serverKeys: vi.fn(),
  serverKeyCreate: vi.fn(),
  serverKeyRevoke: vi.fn(),
  serverRepos: vi.fn(),
  serverRepoCreate: vi.fn(),
  serverRepoDelete: vi.fn(),
}))
vi.mock('@/api', async (orig) => ({ ...(await orig<typeof import('@/api')>()), api }))

import { useToast } from '@/components/useToast'
import { LOCAL_SERVER_LIMIT, NEW, originOf, useServerStore } from '@/stores/server'

const URL_ = 'http://127.0.0.1:4100'
const status = (over: Partial<LocalServer> = {}): LocalServer => ({
  id: 'a1',
  name: 'Studio',
  state: 'running',
  url: URL_,
  port: 4100,
  pid: 42,
  data_dir: '/data/server',
  log_path: '/data/server/server.log',
  lan: false,
  ...over,
})
const who = (role: string | null, auth = true) => ({
  action: 'status',
  server: URL_,
  auth_enabled: auth,
  logged_in: role !== null,
  credential_tier: null,
  identity: role ? { username: 'root', email: 'r@x.io', role, grants: [] } : null,
  removed: null,
})

beforeEach(() => {
  localStorage.clear()
  setActivePinia(createPinia())
  Object.values(api).forEach((f) => f.mockReset())
  api.remoteList.mockResolvedValue({ remotes: [] })
  api.serverLocalLog.mockResolvedValue('')
  useToast().items.value.forEach((t) => useToast().dismiss(t.id))
})

describe('originOf', () => {
  it('keeps http(s) origins and drops paths and junk', () => {
    expect(originOf('https://takewhale.studio.example/hero-film')).toBe('https://takewhale.studio.example')
    expect(originOf('http://10.0.0.5:3000/x/y')).toBe('http://10.0.0.5:3000')
    expect(originOf('/repos/local')).toBeNull()
    expect(originOf('ssh://host/x')).toBeNull()
    expect(originOf('')).toBeNull()
  })
})

describe('targets', () => {
  it('lists local servers by name first, then the always-present new entry, then the open repository remotes and saved servers, once each', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' })])
    const repo = (await import('@/stores/repo')).useRepoStore()
    repo.path = '/repos/hero'
    api.remoteList.mockResolvedValue({ remotes: [{ name: 'origin', url: 'https://a.example/hero' }, { name: 'b', url: 'https://a.example/other' }] })
    const s = useServerStore()
    await s.init()
    expect(s.addServer('https://b.example/whatever')).toBe(true)
    expect(s.addServer('https://a.example')).toBe(true)
    expect(s.targets.map((t) => t.id)).toEqual(['local:a1', NEW, 'https://a.example', 'https://b.example'])
    expect(JSON.parse(localStorage.getItem('mg.servers')!)).toEqual(['https://b.example'])
    expect(s.addServer('not a url')).toBe(false)
  })

  it('local has no address to talk to unless a server is up', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' })])
    const s = useServerStore()
    await s.init()
    expect(s.url).toBeNull()
    expect(api.serverWhoami).not.toHaveBeenCalled()
  })
})

describe('local server', () => {
  it('new server: sets up, starts, selects it, then signs the admin in; the password is only an argument', async () => {
    api.serverLocalList.mockResolvedValue([])
    const s = useServerStore()
    await s.init()
    expect(s.selected).toBe(NEW)
    api.serverLocalSetup.mockResolvedValue(status({ state: 'stopped' }))
    api.serverLocalStart.mockResolvedValue(status())
    api.serverLogin.mockResolvedValue(who('admin'))
    api.serverWhoami.mockResolvedValue(who('admin'))
    api.serverLocalList.mockResolvedValue([status()])
    expect(await s.setUp('Studio', undefined, 'root', 'r@x.io', 'pw-1')).toBe(true)
    expect(api.serverLocalSetup).toHaveBeenCalledWith('Studio', undefined, 'root', 'r@x.io', 'pw-1', undefined)
    expect(api.serverLocalStart).toHaveBeenCalledWith('a1')
    expect(api.serverLogin).toHaveBeenCalledWith(URL_, 'root', 'pw-1')
    expect(s.selected).toBe('local:a1')
    expect(s.access).toBe('admin')
    expect(JSON.stringify(s.$state)).not.toContain('pw-1')
  })

  it('cloud storage: options go to setup in one call; no secret stays in the store', async () => {
    api.serverLocalList.mockResolvedValue([])
    const s = useServerStore()
    await s.init()
    api.serverLocalSetup.mockResolvedValue(status({ state: 'stopped' }))
    api.serverLocalStart.mockResolvedValue(status())
    api.serverLogin.mockResolvedValue(who('admin'))
    api.serverWhoami.mockResolvedValue(who('admin'))
    api.serverLocalList.mockResolvedValue([status()])
    const storage = { kind: 's3' as const, bucket: 'media', access_key_id: 'AKIA-secret-id', secret_access_key: 'sk-very-secret' }
    expect(await s.setUp('Studio', '/media/srv', 'root', 'r@x.io', 'pw-1', storage)).toBe(true)
    expect(api.serverLocalSetup).toHaveBeenCalledWith('Studio', '/media/srv', 'root', 'r@x.io', 'pw-1', storage)
    expect(JSON.stringify(s.$state)).not.toMatch(/sk-very-secret|AKIA-secret-id/)
  })

  it('a refused setup (name taken, limit) returns false and keeps the reason for the form', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    const s = useServerStore()
    await s.init()
    api.serverLocalSetup.mockRejectedValue({ code: 'name_taken', message: 'another server has that name' })
    expect(await s.setUp('Studio', undefined, 'root', 'r@x.io', 'pw-1')).toBe(false)
    expect(s.actionError?.code).toBe('name_taken')
    expect(api.serverLocalStart).not.toHaveBeenCalled()
  })

  it('a start that fails after setup keeps the new server and says why', async () => {
    api.serverLocalList.mockResolvedValue([])
    const s = useServerStore()
    await s.init()
    api.serverLocalSetup.mockResolvedValue(status({ state: 'stopped' }))
    api.serverLocalStart.mockRejectedValue({ code: 'port_in_use', message: 'port 4100 is used by another program' })
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' })])
    expect(await s.setUp('Studio', undefined, 'root', 'r@x.io', 'pw-1')).toBe(true)
    expect(s.selected).toBe('local:a1')
    expect(s.actionError?.code).toBe('port_in_use')
  })

  it('storage test never throws: a failure comes back as ok:false with the reason', async () => {
    const s = useServerStore()
    api.serverStorageTest.mockResolvedValueOnce({ ok: true })
    expect(await s.testStorage({ kind: 's3', bucket: 'b' })).toEqual({ ok: true })
    api.serverStorageTest.mockRejectedValueOnce({ code: 'storage_test_timeout', message: 'the storage did not answer in time' })
    expect(await s.testStorage({ kind: 's3', bucket: 'b' })).toEqual({ ok: false, error: 'the storage did not answer in time' })
  })

  it('a failed start keeps the server stopped and shows the reason', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' })])
    const s = useServerStore()
    await s.init()
    api.serverLocalStart.mockRejectedValue({ code: 'port_in_use', message: 'port 4100 is used by another program' })
    await s.start()
    expect(s.actionError?.code).toBe('port_in_use')
    expect(s.local?.state).toBe('stopped')
    expect(s.busy).toBe(false)
  })

  it('stop forgets who you were', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    api.serverWhoami.mockResolvedValue(who('admin'))
    const s = useServerStore()
    await s.init()
    expect(s.access).toBe('admin')
    api.serverLocalStop.mockResolvedValue(status({ state: 'stopped', pid: null }))
    await s.stop()
    expect(s.local?.state).toBe('stopped')
    expect(s.me).toBeNull()
    expect(s.url).toBeNull()
  })

  it('network access is a plain setting call', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' })])
    const s = useServerStore()
    await s.init()
    api.serverLocalSetNetwork.mockResolvedValue(status({ state: 'stopped', lan: true }))
    await s.setNetwork(true)
    expect(s.local?.lan).toBe(true)
  })
})

describe('access', () => {
  const cases: [string, ReturnType<typeof who>, string][] = [
    ['admin', who('admin'), 'admin'],
    ['non-admin', who('write'), 'member'],
    ['signed out', who(null), 'signed_out'],
    ['no accounts', who(null, false), 'no_accounts'],
  ]
  it.each(cases)('%s', async (_n, report, expected) => {
    api.serverLocalList.mockResolvedValue([status()])
    api.serverWhoami.mockResolvedValue(report)
    const s = useServerStore()
    await s.init()
    expect(s.access).toBe(expected)
  })

  it('a server that cannot be reached is an error, not a permission state', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    api.serverWhoami.mockRejectedValue({ code: 'error', message: 'failed to reach server' })
    const s = useServerStore()
    await s.init()
    expect(s.meError?.message).toContain('reach')
    expect(s.access).toBe('unknown')
  })

  it('switching server drops the old one’s lists', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    api.serverWhoami.mockResolvedValue(who('admin'))
    api.serverUsers.mockResolvedValue({ users: [{ id: '1', username: 'ana', role: 'write' }] })
    const s = useServerStore()
    await s.init()
    await s.loadUsers()
    expect(s.users.data).toHaveLength(1)
    s.addServer('https://other.example')
    await vi.waitFor(() => expect(s.users.data).toHaveLength(0))
    expect(s.url).toBe('https://other.example')
  })
})

describe('writes', () => {
  async function admin() {
    api.serverLocalList.mockResolvedValue([status()])
    api.serverWhoami.mockResolvedValue(who('admin'))
    const s = useServerStore()
    await s.init()
    return s
  }

  it('adds a person and refreshes the list; no password is kept', async () => {
    const s = await admin()
    api.serverUserCreate.mockResolvedValue({})
    api.serverUsers.mockResolvedValue({ users: [{ id: '2', username: 'ana', role: 'write' }] })
    await s.createUser('ana', 'a@x.io', 'write', 'pw-2')
    expect(api.serverUserCreate).toHaveBeenCalledWith(URL_, 'ana', 'a@x.io', 'write', 'pw-2')
    expect(s.users.data[0]?.username).toBe('ana')
    expect(JSON.stringify(s.$state)).not.toContain('pw-2')
  })

  it('disable and enable reload the list so the state shown is what the server reports', async () => {
    const s = await admin()
    api.serverUserDisable.mockResolvedValue({})
    api.serverUserEnable.mockResolvedValue({})
    api.serverUsers.mockResolvedValue({ users: [{ id: '2', username: 'ana', role: 'write', disabled: true }] })
    await s.disableUser('ana')
    expect(api.serverUserDisable).toHaveBeenCalledWith(URL_, 'ana')
    expect(s.users.data[0]?.disabled).toBe(true)
    api.serverUsers.mockResolvedValue({ users: [{ id: '2', username: 'ana', role: 'write', disabled: false }] })
    await s.enableUser('ana')
    expect(api.serverUserEnable).toHaveBeenCalledWith(URL_, 'ana')
    expect(s.users.data[0]?.disabled).toBe(false)
  })

  it('a failed write surfaces the error and still reloads', async () => {
    const s = await admin()
    api.serverUserSetRole.mockRejectedValue({ code: 'error', message: 'forbidden' })
    api.serverUsers.mockResolvedValue({ users: [] })
    expect(await s.setRole('ana', 'admin')).toBeNull()
    expect(s.actionError?.message).toBe('forbidden')
    expect(api.serverUsers).toHaveBeenCalled()
  })

  it('granting reloads the person and repository lists being shown', async () => {
    const s = await admin()
    api.serverUserGrants.mockResolvedValue({ grants: [] })
    api.serverRepoAccess.mockResolvedValue({ access: [] })
    await s.loadUserGrants('ana')
    await s.loadRepoAccess('film')
    api.serverGrantSet.mockResolvedValue({})
    api.serverUserGrants.mockResolvedValue({ grants: [{ repo: 'film', level: 'write' }] })
    api.serverRepoAccess.mockResolvedValue({ access: [{ user_id: '2', username: 'ana', level: 'write' }] })
    await s.grant('ana', 'film', 'write')
    expect(s.userGrants.data).toEqual([{ repo: 'film', level: 'write' }])
    expect(s.repoAccess.data[0]?.username).toBe('ana')
  })

  it('a new key is held once and cleared on dismiss', async () => {
    const s = await admin()
    api.serverKeyCreate.mockResolvedValue({ key: 'mgk_abc', keys: [] })
    api.serverKeys.mockResolvedValue({ keys: [{ id: 'k1', name: 'ci', created_at: 1 }] })
    await s.createKey('ci')
    expect(s.newKey).toEqual({ name: 'ci', key: 'mgk_abc' })
    expect(s.keys.data).toHaveLength(1)
    s.dismissKey()
    expect(s.newKey).toBeNull()
  })

  it('deleting a repository whose bucket keeps the data raises the retained note', async () => {
    const s = await admin()
    api.serverRepoDelete.mockResolvedValue({ deleted: true, storage_retained: true, backend: 's3' })
    api.serverRepos.mockResolvedValue({ repos: [] })
    await s.deleteRepo('film', 'film', false)
    expect(api.serverRepoDelete).toHaveBeenCalledWith(URL_, 'film', 'film', false)
    expect(s.retainedNote).toEqual({ name: 'film', backend: 's3' })
  })

  it('a clean delete does not', async () => {
    const s = await admin()
    api.serverRepoDelete.mockResolvedValue({ deleted: true, storage_retained: false, backend: 'local' })
    api.serverRepos.mockResolvedValue({ repos: [] })
    await s.deleteRepo('film', 'film', true)
    expect(s.retainedNote).toBeNull()
  })

  it('does nothing while another write runs', async () => {
    const s = await admin()
    let done!: () => void
    api.serverRepoCreate.mockReturnValue(new Promise((r) => (done = () => r({}))))
    api.serverRepos.mockResolvedValue({ repos: [] })
    const first = s.createRepo('a')
    expect(await s.createRepo('b')).toBeNull()
    done()
    await first
    expect(api.serverRepoCreate).toHaveBeenCalledTimes(1)
  })
})

describe('several local servers (T11)', () => {
  const second = (over: Partial<LocalServer> = {}) => status({ id: 'b2', name: 'Archive', url: 'http://127.0.0.1:4101', port: 4101, pid: 43, data_dir: '/data/archive', ...over })

  it('two local servers are two targets, each named, ahead of the remote ones', async () => {
    api.serverLocalList.mockResolvedValue([status(), second()])
    const s = useServerStore()
    await s.init()
    s.addServer('https://a.example')
    expect(s.targets.map((t) => [t.id, t.label])).toEqual([
      ['local:a1', 'Studio'],
      ['local:b2', 'Archive'],
      [NEW, 'New local server'],
      ['https://a.example', 'a.example'],
    ])
  })

  it('switching between two local servers talks to each one’s own address and id', async () => {
    api.serverLocalList.mockResolvedValue([status(), second({ state: 'stopped', pid: null })])
    api.serverWhoami.mockResolvedValue(who('admin'))
    const s = useServerStore()
    await s.init()
    expect(s.url).toBe(URL_)
    await s.select('local:b2')
    expect(s.local?.name).toBe('Archive')
    expect(s.url).toBeNull()
    api.serverLocalStart.mockResolvedValue(second())
    await s.start()
    expect(api.serverLocalStart).toHaveBeenCalledWith('b2')
    expect(s.url).toBe('http://127.0.0.1:4101')
    await s.stop()
    expect(api.serverLocalStop).toHaveBeenCalledWith('b2')
    await vi.waitFor(() => expect(api.serverLocalLog).toHaveBeenLastCalledWith('b2', 40))
  })

  it('a stale saved target (the old single "local") lands on the first local server', async () => {
    localStorage.setItem('mg.server.target', JSON.stringify('local'))
    api.serverLocalList.mockResolvedValue([second(), status()])
    const s = useServerStore()
    await s.init()
    expect(s.selected).toBe('local:b2')
    expect(s.target.label).toBe('Archive')
  })

  it('an empty list lands on the always-present "New local server" entry and talks to nothing', async () => {
    localStorage.setItem('mg.server.target', JSON.stringify('local'))
    api.serverLocalList.mockResolvedValue([])
    const s = useServerStore()
    await s.init()
    expect(s.selected).toBe(NEW)
    expect(s.isNew).toBe(true)
    expect(s.local).toBeNull()
    expect(s.url).toBeNull()
    expect(s.listed).toBe(true)
    expect(api.serverWhoami).not.toHaveBeenCalled()
  })

  it('a list that cannot be read is an error, not an empty list', async () => {
    api.serverLocalList.mockRejectedValue({ code: 'list_unreadable', message: 'cannot read servers.json' })
    const s = useServerStore()
    await s.init()
    expect(s.localError?.code).toBe('list_unreadable')
    expect(s.listed).toBe(false)
  })

  it('a remote address that is one of our own servers is that server, not a second entry', async () => {
    localStorage.setItem('mg.server.target', JSON.stringify('http://127.0.0.1:4101'))
    localStorage.setItem('mg.servers', JSON.stringify(['http://127.0.0.1:4100']))
    api.serverLocalList.mockResolvedValue([status(), second({ state: 'stopped', url: null, pid: null })])
    const s = useServerStore()
    await s.init()
    expect(s.selected).toBe('local:b2')
    expect(s.targets.filter((t) => t.url?.startsWith('http://127.0.0.1')).map((t) => t.id)).toEqual(['local:a1', 'local:b2'])
    expect(s.addServer('http://127.0.0.1:4100/anything')).toBe(true)
    expect(s.targets).toHaveLength(3)
    await vi.waitFor(() => expect(s.selected).toBe('local:a1'))
  })

  it('five servers is the limit', async () => {
    api.serverLocalList.mockResolvedValue(Array.from({ length: LOCAL_SERVER_LIMIT }, (_, i) => status({ id: `s${i}`, name: `S${i}`, port: 4100 + i })))
    const s = useServerStore()
    await s.init()
    expect(s.atLimit).toBe(true)
    api.serverLocalList.mockResolvedValue([status()])
    await s.refreshLocal()
    expect(s.atLimit).toBe(false)
  })

  it('adopt lists the folder and selects it; a refusal keeps the code', async () => {
    api.serverLocalList.mockResolvedValue([])
    const s = useServerStore()
    await s.init()
    api.serverLocalAdopt.mockRejectedValueOnce({ code: 'not_server_folder', message: 'no takewhale-server.toml' })
    expect(await s.adopt('/x', 'X')).toBe(false)
    expect(s.actionError?.code).toBe('not_server_folder')
    api.serverLocalAdopt.mockResolvedValueOnce(second())
    api.serverWhoami.mockResolvedValue(who('admin'))
    expect(await s.adopt('/data/archive', 'Archive')).toBe(true)
    expect(api.serverLocalAdopt).toHaveBeenLastCalledWith('/data/archive', 'Archive')
    expect(s.selected).toBe('local:b2')
  })

  it('discover: results, none, and a failure', async () => {
    const s = useServerStore()
    api.serverLocalDiscover.mockResolvedValueOnce([{ port: 8080, url: 'http://127.0.0.1:8080', version: '0.9.0' }])
    await s.discover()
    expect(s.found).toEqual([{ port: 8080, url: 'http://127.0.0.1:8080', version: '0.9.0' }])
    expect(s.finding).toBe(false)
    api.serverLocalDiscover.mockResolvedValueOnce([])
    await s.discover()
    expect(s.found).toEqual([])
    api.serverLocalDiscover.mockRejectedValueOnce({ code: 'error', message: 'no' })
    await s.discover()
    expect(s.found).toBeNull()
    expect(s.findError?.code).toBe('error')
  })

  it('remove: calls the backend for the selected server, drops it, signs out its address, lands on the next', async () => {
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' }), second({ state: 'stopped', pid: null })])
    api.authRun.mockResolvedValue({})
    const s = useServerStore()
    await s.init()
    api.serverLocalRemove.mockResolvedValue({ deleted: true, kept: [], outside: [] })
    expect(await s.remove(true, 'Studio')).toEqual({ deleted: true, kept: [], outside: [] })
    expect(api.serverLocalRemove).toHaveBeenCalledWith('a1', true, 'Studio')
    expect(api.authRun).toHaveBeenCalledWith(null, 'logout', URL_)
    expect(s.servers?.map((x) => x.id)).toEqual(['b2'])
    expect(s.selected).toBe('local:b2')
  })

  it('remove also forgets the saved address, so it does not come back as a remote entry', async () => {
    localStorage.setItem('mg.servers', JSON.stringify([URL_, 'https://a.example']))
    api.serverLocalList.mockResolvedValue([status({ state: 'stopped' }), second({ state: 'stopped', pid: null })])
    api.authRun.mockResolvedValue({})
    const s = useServerStore()
    await s.init()
    api.serverLocalRemove.mockResolvedValue({ deleted: false, kept: [], outside: [] })
    await s.remove(false, '')
    expect(JSON.parse(localStorage.getItem('mg.servers')!)).toEqual(['https://a.example'])
    expect(s.targets.map((t) => t.id)).toEqual(['local:b2', NEW, 'https://a.example'])
  })

  it('remove refused (running) keeps the server listed and the reason', async () => {
    api.serverLocalList.mockResolvedValue([status()])
    api.serverWhoami.mockResolvedValue(who('admin'))
    const s = useServerStore()
    await s.init()
    api.serverLocalRemove.mockRejectedValue({ code: 'running', message: 'stop it first' })
    expect(await s.remove(false, '')).toBeNull()
    expect(s.actionError?.code).toBe('running')
    expect(s.servers).toHaveLength(1)
    expect(api.authRun).not.toHaveBeenCalled()
  })

  it('reposUsing: only known repositories with a remote on that address', async () => {
    const repo = (await import('@/stores/repo')).useRepoStore()
    repo.path = '/repos/hero'
    localStorage.setItem('mg.recent', JSON.stringify([{ path: '/repos/trailer', name: 'trailer', openedAt: 1 }, { path: '/repos/other', name: 'other', openedAt: 1 }]))
    api.remoteList.mockImplementation(async (p: string) => ({ remotes: [{ name: 'origin', url: p === '/repos/other' ? 'https://x.example/o' : `${URL_}/${p.split('/').pop()}` }] }))
    const s = useServerStore()
    expect((await s.reposUsing(URL_)).sort()).toEqual(['/repos/hero', '/repos/trailer'])
    expect(await s.reposUsing(null)).toEqual([])
  })
})
