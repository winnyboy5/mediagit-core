import { defineStore } from 'pinia'
import { computed, ref, shallowRef, type Ref } from 'vue'
import {
  api,
  toApiError,
  type ApiError,
  type AuthReport,
  type FoundServer,
  type HostedRepo,
  type LocalServer,
  type LocalServerInfo,
  type LocalServerRemoved,
  type StorageOpts,
  type ServerKey,
  type ServerUser,
} from '@/api'
import { useToast } from '@/components/useToast'
import { load, save } from '@/lib/persist'
import { portBusy, repoNameError } from '@/lib/errorText'
import { LOCAL_SERVER_LIMIT, matchServer, originOf, originOfLocal, repoNameOf, swapOrigin, type RemovedServer } from '@/lib/servers'
import { useRecentStore } from './recent'
import { useRepoStore } from './repo'

export { LOCAL_SERVER_LIMIT, originOf }

/** A local server's target id is `local:<id>`; `NEW` is the always-present "make one" entry. */
export const NEW = 'local:new'
export const localTarget = (id: string) => `local:${id}`
/** A health answer is trusted this long. */
export const HEALTH_STALE_MS = 30_000

export interface Target {
  id: string
  label: string
  /** Where the CLI talks to it; null for a local server without an address and for the NEW entry. */
  url: string | null
}

/** What the top bar chip shows for a remote address. */
export interface ServerState {
  state: 'none' | 'folder' | 'removed' | 'unlisted' | 'running' | 'stopped' | 'unreachable' | 'checking'
  label: string
}
interface Health {
  reachable: boolean
  at: number
  reason?: string
}
export type Preflight = { ok: true } | { ok: false; reason: 'cancelled' | 'unreachable' | 'failed'; error?: ApiError }

/** What the signed-in person may do on the selected server. */
export type Access = 'unknown' | 'signed_out' | 'no_accounts' | 'member' | 'admin'

interface Slice<T> {
  data: T
  loading: boolean
  error: ApiError | null
}
const empty = <T>(data: T): Slice<T> => ({ data, loading: false, error: null })

/**
 * The Server view: the local server's lifecycle, plus people, access, API keys and hosted
 * repositories on any server. Passwords are arguments of one call and are never kept here;
 * the only secret held is a freshly made API key, until the person confirms they saved it.
 */
export const useServerStore = defineStore('server', () => {
  const repo = useRepoStore()
  const toast = useToast()

  /** Every local server; null until the list has loaded. */
  const servers = ref<LocalServer[] | null>(null)
  const localError = ref<ApiError | null>(null)
  const log = ref('')
  const saved = ref<string[]>(load<string[]>('mg.servers', []))
  const remotes = ref<string[]>([])
  const selected = ref<string>(load<string>('mg.server.target', NEW))
  /** Servers answering on this computer that are not listed; null until a search has run. */
  const found = ref<FoundServer[] | null>(null)
  const finding = ref(false)
  const findError = ref<ApiError | null>(null)

  const me = shallowRef<AuthReport | null>(null)
  const meError = ref<ApiError | null>(null)
  const users = ref<Slice<ServerUser[]>>(empty([]))
  const keys = ref<Slice<ServerKey[]>>(empty([]))
  const repos = ref<Slice<HostedRepo[]>>(empty([]))
  const userGrants = ref<Slice<{ repo: string; level: string }[]>>(empty([]))
  const repoAccess = ref<Slice<{ user_id: string; username: string; level: string }[]>>(empty([]))
  /** The person and repository the Access lists are showing, so a write can reload them. */
  let lastUser: string | null = null
  let lastRepo: string | null = null

  const busy = ref(false)
  const actionError = ref<ApiError | null>(null)
  /** A new API key, shown once. */
  const newKey = ref<{ name: string; key: string } | null>(null)
  /** A hosted repository was removed but the storage bucket kept its data. */
  const retainedNote = ref<{ name: string; backend: string | null } | null>(null)

  const listed = computed(() => servers.value !== null)
  const atLimit = computed(() => (servers.value?.length ?? 0) >= LOCAL_SERVER_LIMIT)
  const localFor = (origin: string) => {
    const m = matchServer(origin, servers.value, [])
    return m.kind === 'local' ? m.local : undefined
  }

  // -- default server, removed servers, start preference ------------------------------
  /** `local:<id>` or an address: where new repos and clones start. */
  const defaultServer = ref<string | null>(load<string | null>('mg.defaultServer', null))
  const removedServers = ref<RemovedServer[]>(load<RemovedServer[]>('mg.removedServers', []))
  const autoStart = ref<boolean>(load<boolean>('mg.autoStartLocal', false))
  function setDefault(id: string | null) {
    defaultServer.value = id
    save('mg.defaultServer', id)
  }
  function setAutoStart(on: boolean) {
    autoStart.value = on
    save('mg.autoStartLocal', on)
  }

  const targets = computed<Target[]>(() => {
    const out: Target[] = (servers.value ?? []).map((s) => ({ id: localTarget(s.id), label: s.name, url: originOfLocal(s) }))
    out.push({ id: NEW, label: 'New local server', url: null })
    for (const url of [...remotes.value, ...saved.value]) {
      // A remote address that is one of our own servers is that server, not a second entry.
      if (!out.some((t) => t.id === url) && !localFor(url)) out.push({ id: url, label: url.replace(/^https?:\/\//, ''), url })
    }
    return out
  })
  /** Servers a repo can use: local ones first, then the rest (no "make one" entry). */
  const pickable = computed(() => targets.value.filter((t) => t.id !== NEW))
  /** The default server as a target, or null when none is set or it is gone. */
  const defaultTarget = computed(() => pickable.value.find((t) => t.id === defaultServer.value) ?? null)
  const target = computed(() => targets.value.find((t) => t.id === selected.value) ?? targets.value[0]!)
  const isLocal = computed(() => target.value.id.startsWith('local:'))
  const isNew = computed(() => target.value.id === NEW)
  /** The selected local server, if one is selected. */
  const local = computed(() => (isLocal.value && !isNew.value ? (servers.value?.find((s) => localTarget(s.id) === target.value.id) ?? null) : null))
  /** The address admin calls go to; null until there is a server to talk to. */
  const url = computed(() => (isLocal.value && local.value?.state !== 'running' && local.value?.state !== 'elsewhere' ? null : target.value.url))
  /** Where to land when the saved choice no longer exists: the first local server, else the "new" entry. */
  const fallback = () => (servers.value?.[0] ? localTarget(servers.value[0].id) : NEW)
  const upsert = (s: LocalServer) => {
    const list = servers.value ?? []
    servers.value = list.some((x) => x.id === s.id) ? list.map((x) => (x.id === s.id ? s : x)) : [...list, s]
  }

  const access = computed<Access>(() => {
    const m = me.value
    if (!m) return 'unknown'
    if (!m.auth_enabled) return 'no_accounts'
    if (!m.logged_in || !m.identity) return 'signed_out'
    return m.identity.role === 'admin' ? 'admin' : 'member'
  })

  let token = 0

  async function run<T>(fn: () => Promise<T>, ok?: (r: T) => string | undefined): Promise<T | null> {
    if (busy.value) return null
    busy.value = true
    actionError.value = null
    try {
      const r = await fn()
      const msg = ok?.(r)
      if (msg) toast.push({ kind: 'success', title: msg })
      return r
    } catch (e) {
      actionError.value = toApiError(e)
      return null
    } finally {
      busy.value = false
    }
  }

  // -- targets ----------------------------------------------------------------
  async function loadRemotes() {
    if (!repo.path) {
      remotes.value = []
      return
    }
    try {
      const r = await api.remoteList(repo.path)
      remotes.value = [...new Set(r.remotes.map((x) => originOf(x.url)).filter((o): o is string => !!o))]
    } catch {
      remotes.value = []
    }
  }

  function addServer(address: string, asDefault = false): boolean {
    const origin = originOf(address.trim())
    if (!origin) return false
    const mine = localFor(origin)
    if (mine) {
      if (asDefault) setDefault(localTarget(mine.id))
      void select(localTarget(mine.id))
      return true
    }
    if (!saved.value.includes(origin) && !remotes.value.includes(origin)) {
      saved.value = [...saved.value, origin]
      save('mg.servers', saved.value)
    }
    if (asDefault) setDefault(origin)
    void select(origin)
    return true
  }

  function forgetServer(origin: string) {
    saved.value = saved.value.filter((s) => s !== origin)
    save('mg.servers', saved.value)
    if (defaultServer.value === origin) setDefault(null)
    if (selected.value === origin) void select(fallback())
  }

  async function select(id: string) {
    selected.value = id
    save('mg.server.target', id)
    token++
    me.value = null
    meError.value = null
    users.value = empty([])
    keys.value = empty([])
    repos.value = empty([])
    userGrants.value = empty([])
    repoAccess.value = empty([])
    lastUser = lastRepo = null
    actionError.value = null
    if (local.value) void refreshLog()
    await refreshMe()
  }

  // -- local servers ------------------------------------------------------------
  async function refreshLocal() {
    try {
      servers.value = (await api.serverLocalList()) ?? []
      localError.value = null
    } catch (e) {
      localError.value = toApiError(e)
    }
  }

  async function refreshLog() {
    const id = local.value?.id
    if (!id) {
      log.value = ''
      return
    }
    try {
      const text = await api.serverLocalLog(id, 40)
      if (local.value?.id === id) log.value = text
    } catch {
      log.value = ''
    }
  }

  async function init() {
    await Promise.all([loadRemotes(), refreshLocal()])
    // A saved choice that is gone (the old single 'local', a removed server) or that is one of our
    // own servers reached by address lands on the right local entry.
    const chosen = selected.value
    const mine = localFor(chosen)
    if (mine) selected.value = localTarget(mine.id)
    else if (!targets.value.some((t) => t.id === chosen) || (chosen === NEW && servers.value?.length)) selected.value = fallback()
    // The "new" entry is a place to start from, not a place to come back to once there are servers.
    await Promise.all([refreshMe(), refreshLog()])
  }

  /** New local server: make it, start it, and sign its first admin in. Setup failing leaves the form open. */
  async function setUp(name: string, folder: string | undefined, username: string, email: string, password: string, storage?: StorageOpts, asDefault = false) {
    const made = await run(() => api.serverLocalSetup(name, folder, username, email, password, storage))
    if (!made) return false
    upsert(made)
    if (asDefault) setDefault(localTarget(made.id))
    await select(localTarget(made.id))
    // From here the server exists: a start problem shows on the page, not in the closed form.
    const up = await run(async () => {
      const up = await api.serverLocalStart(made.id)
      upsert(up)
      // The CLI keeps the credential; this store keeps nothing.
      if (up.url) await api.serverLogin(up.url, username, password)
      return up
    }, () => `${name} is running`)
    await refreshLocal()
    if (up) await Promise.all([refreshMe(), refreshLog()])
    return true
  }

  /** List a folder that already holds a server (made by the command line). */
  async function adopt(folder: string, name: string, asDefault = false) {
    const made = await run(() => api.serverLocalAdopt(folder, name), () => `Added ${name}`)
    if (!made) return false
    upsert(made)
    if (asDefault) setDefault(localTarget(made.id))
    await select(localTarget(made.id))
    return true
  }

  /** Look for servers running on this computer that are not listed. */
  async function discover() {
    finding.value = true
    found.value = null
    findError.value = null
    try {
      found.value = (await api.serverLocalDiscover()) ?? []
    } catch (e) {
      findError.value = toApiError(e)
    } finally {
      finding.value = false
    }
  }

  /** What the remove dialog shows. Never throws. */
  async function localInfo(id: string): Promise<{ info: LocalServerInfo | null; error: ApiError | null }> {
    try {
      return { info: await api.serverLocalInfo(id), error: null }
    } catch (e) {
      return { info: null, error: toApiError(e) }
    }
  }

  /** Known repositories (open now or recent) with a remote on this address. */
  async function reposUsing(origin: string | null): Promise<string[]> {
    if (!origin) return []
    const paths = [...new Set([repo.path, ...useRecentStore().list.map((r) => r.path)].filter((p): p is string => !!p))]
    const hits = await Promise.all(
      paths.map(async (p) => {
        try {
          return (await api.remoteList(p)).remotes.some((x) => originOf(x.url) === origin) ? p : null
        } catch {
          return null
        }
      }),
    )
    return hits.filter((p): p is string => !!p)
  }

  /** Take the selected server off the list; `deleteData` also deletes its folder (the name must be typed back). */
  async function remove(deleteData: boolean, confirmName: string): Promise<LocalServerRemoved | null> {
    const s = local.value
    if (!s) return null
    const address = originOfLocal(s)
    const r = await run(() => api.serverLocalRemove(s.id, deleteData, confirmName))
    if (!r) return null
    servers.value = (servers.value ?? []).filter((x) => x.id !== s.id)
    // Repos that still point here can say which server it was; the default is not replaced on a guess.
    if (address) {
      removedServers.value = [...removedServers.value.filter((x) => x.origin !== address), { name: s.name, origin: address }]
      save('mg.removedServers', removedServers.value)
    }
    if (defaultServer.value === localTarget(s.id)) setDefault(null)
    // The saved sign-in for a server that is gone is no use: drop it.
    if (address) {
      await api.authRun(null, 'logout', address).catch(() => null)
      // ...and the address must not come back as a remote entry.
      saved.value = saved.value.filter((x) => x !== address)
      save('mg.servers', saved.value)
    }
    await select(fallback())
    return r
  }

  /** Try the storage credentials. The result never throws: failures come back as `{ok:false}`. */
  async function testStorage(storage: StorageOpts) {
    try {
      return await api.serverStorageTest(storage)
    } catch (e) {
      return { ok: false, error: toApiError(e).message }
    }
  }

  async function start() {
    const s = local.value
    if (!s) return
    const st = await run(() => api.serverLocalStart(s.id), () => `${s.name} started`)
    if (st) upsert(st)
    else await refreshLocal()
    await Promise.all([refreshMe(), refreshLog()])
  }

  async function stop() {
    const s = local.value
    if (!s) return
    const st = await run(() => api.serverLocalStop(s.id), () => `${s.name} stopped`)
    if (st) upsert(st)
    else await refreshLocal()
    me.value = null
    await refreshLog()
  }

  async function setNetwork(enabled: boolean) {
    const s = local.value
    if (!s) return
    const st = await run(() => api.serverLocalSetNetwork(s.id, enabled), () => (enabled ? 'Other computers can connect once it starts' : 'Only this computer can connect'))
    if (st) upsert(st)
  }

  // -- health of a server a repo uses -----------------------------------------------
  const health = ref<Record<string, Health>>({})
  const inflight = new Map<string, Promise<Health>>()
  /** Does the server at `origin` answer? Fresh for 30 s; one probe at a time per address. A failed probe is "no". */
  function checkHealth(origin: string, force = false): Promise<Health> {
    const cached = health.value[origin]
    if (!force && cached && Date.now() - cached.at < HEALTH_STALE_MS) return Promise.resolve(cached)
    const running = inflight.get(origin)
    if (running) return running
    const p = (async (): Promise<Health> => {
      let h: Health
      try {
        const r = await api.remotePing(origin)
        // No answer from the app at all is not proof the server is down.
        h = { reachable: r?.reachable !== false, at: Date.now(), reason: r?.reason }
      } catch {
        h = { reachable: false, at: Date.now(), reason: 'other' }
      }
      health.value = { ...health.value, [origin]: h }
      return h
    })().finally(() => inflight.delete(origin))
    inflight.set(origin, p)
    return p
  }

  /** What the top bar shows for a remote address. Local servers read the list, external ones the health cache. */
  function stateOf(address: string | null | undefined): ServerState {
    const m = matchServer(address, servers.value, removedServers.value)
    switch (m.kind) {
      case 'none':
        return { state: 'none', label: 'No server' }
      case 'folder':
        return { state: 'folder', label: 'Folder' }
      case 'removed':
        return { state: 'removed', label: m.name }
      case 'unlisted':
        return { state: 'unlisted', label: 'Not in your server list' }
      case 'local':
        return { state: m.local!.state === 'running' || m.local!.state === 'elsewhere' ? 'running' : 'stopped', label: m.name }
      default: {
        const h = health.value[m.origin!]
        return { state: !h ? 'checking' : h.reachable ? 'running' : 'unreachable', label: m.name }
      }
    }
  }

  /** Refresh what the top bar shows: the list of local servers and the health of an external address. */
  async function refreshFor(address: string | null | undefined, force = false) {
    const m = matchServer(address, servers.value, removedServers.value)
    if (m.kind === 'external') await checkHealth(m.origin!, force)
    else if (m.kind === 'local' || m.kind === 'removed' || m.kind === 'unlisted' || servers.value === null) await refreshLocal()
  }

  // -- before Send / Get latest -----------------------------------------------------
  /** Set while "Studio is stopped. Start it and send?" is on screen. */
  const startPrompt = ref<{ name: string; verb: 'send' | 'get' | 'fetch' } | null>(null)
  const starting = ref(false)
  /** The local server whose start failed last, so a "Change port…" button on a sync error knows which one. */
  const startFailedId = ref<string | null>(null)
  /** The prompt is up or a start is running: Send and Get latest stay off. */
  const gating = computed(() => !!startPrompt.value || starting.value)
  let asked: ((go: boolean) => void) | null = null
  function answerStart(go: boolean, remember: boolean) {
    if (go && remember) setAutoStart(true)
    starting.value = go
    startPrompt.value = null
    asked?.(go)
    asked = null
  }

  /** Make sure the server a transfer talks to is up. A stopped local server is started (after asking); an external one that does not answer stops the transfer. */
  async function preflight(address: string | null | undefined, verb: 'send' | 'get' | 'fetch'): Promise<Preflight> {
    if (servers.value === null) await refreshLocal()
    const m = matchServer(address, servers.value, removedServers.value)
    if (m.kind === 'external') {
      if ((await checkHealth(m.origin!, true)).reachable) return { ok: true }
      return { ok: false, reason: 'unreachable', error: { code: 'server_unreachable', message: `Cannot reach ${m.name}. Check the address and your network, then try again.` } }
    }
    if (m.kind !== 'local') return { ok: true }
    await refreshLocal()
    const cur = servers.value?.find((s) => s.id === m.local!.id) ?? m.local!
    if (cur.state === 'running' || cur.state === 'elsewhere') return { ok: true }
    if (!autoStart.value) {
      startPrompt.value = { name: cur.name, verb }
      if (!(await new Promise<boolean>((r) => (asked = r)))) return { ok: false, reason: 'cancelled' }
    }
    return startLocal(cur)
  }

  /** Start a stopped local server and wait until it answers. Send and Get latest stay off meanwhile. */
  async function startLocal(cur: LocalServer): Promise<Preflight> {
    starting.value = true
    try {
      const st = await api.serverLocalStart(cur.id)
      upsert(st)
      if (st.state !== 'running' && st.state !== 'elsewhere') return { ok: false, reason: 'failed', error: { code: 'start_failed', message: `${cur.name} did not start.` } }
      return { ok: true }
    } catch (e) {
      startFailedId.value = cur.id
      const err = toApiError(e)
      // The engine's words may not name the port; the server in hand does.
      if (err.code === 'port_in_use' && cur.port && !/\d/.test(err.message)) err.message = portBusy(cur.port)
      return { ok: false, reason: 'failed', error: err }
    } finally {
      starting.value = false
    }
  }

  // -- port change --------------------------------------------------------------------
  /** The server whose "Change port" dialog is open (the dialog lives in the app shell, so any screen can open it). */
  const portFor = ref<string | null>(null)
  const askPort = (id: string | null) => (portFor.value = id)
  /** Give a stopped server another port. On success also lists the known repos that point at the old address. */
  async function changePort(id: string, port: number): Promise<{ ok: true; repos: string[]; from: string; to: string } | { ok: false }> {
    const before = servers.value?.find((s) => s.id === id)
    const from = before ? originOfLocal(before) : null
    const made = await run(() => api.serverLocalSetPort(id, port), () => `Port changed to ${port}`)
    if (!made) return { ok: false }
    upsert(made)
    const to = originOfLocal(made) ?? `http://127.0.0.1:${port}`
    return { ok: true, repos: await reposUsing(from), from: from ?? '', to }
  }

  /** Point every remote on `from` at `to` in these repos (scheme and path stay). Returns how many remotes changed. */
  async function retarget(paths: string[], from: string, to: string): Promise<number> {
    let n = 0
    for (const p of paths) {
      try {
        for (const r of (await api.remoteList(p)).remotes) {
          if (originOf(r.url) === from) {
            await api.remoteSetUrl(p, r.name, swapOrigin(r.url, to), false)
            n++
          }
          // A separate send address is rewritten on its own.
          if (r.push_url && originOf(r.push_url) === from) await api.remoteSetUrl(p, r.name, swapOrigin(r.push_url, to), true)
        }
      } catch {
        // A repo that cannot be changed keeps its old address; the chip tells the person.
      }
    }
    return n
  }

  // -- picker: repositories on any server -----------------------------------------------
  /** The repositories on a server for the picker, without touching the Server screen's selection. */
  async function reposOn(origin: string): Promise<{ state: 'signin' } | { state: 'ok'; names: string[] } | { state: 'error'; error: ApiError }> {
    try {
      const who = await api.serverWhoami(origin)
      if (who.auth_enabled && !who.logged_in) return { state: 'signin' }
      return { state: 'ok', names: (await api.serverRepos(origin)).repos.map((r) => r.name) }
    } catch (e) {
      return { state: 'error', error: toApiError(e) }
    }
  }

  /**
   * A repository name the server does not list is created there (the server never makes one on push).
   * Nothing happens for a folder path or a bare server address. A server that cannot list (signed out, down)
   * or a failed create throws.
   */
  async function ensureHosted(address: string): Promise<void> {
    const origin = originOf(address)
    const name = origin ? repoNameOf(address) : null
    if (!origin || !name || repoNameError(name)) return
    const r = await reposOn(origin)
    // Asked to make it but the server cannot list now: throw, so withNewRepo undoes the local step.
    if (r.state === 'signin') throw { code: 'not_signed_in', message: 'Sign in to this server to make the repository.' }
    if (r.state === 'error') throw r.error
    if (!r.names.includes(name)) await api.serverRepoCreate(origin, name)
  }

  /**
   * The local step first, then (when the picker chose "A new repository…") the repo on the server.
   * A failed create runs `undo`, so no remote points at a repo that was never made, and none is made for a
   * local step that failed. The create's error is the one thrown.
   */
  async function withNewRepo<T>(address: string, create: boolean, local: () => Promise<T>, undo: () => Promise<unknown>): Promise<T> {
    const out = await local()
    if (!create) return out
    try {
      await ensureHosted(address)
    } catch (e) {
      await undo().catch(() => undefined) // the create's error says what went wrong
      throw e
    }
    return out
  }

  /** Sign in to a server from the picker; the CLI keeps the credential. Never throws. */
  async function loginTo(origin: string, username: string, password: string): Promise<ApiError | null> {
    try {
      await api.serverLogin(origin, username, password)
      return null
    } catch (e) {
      return toApiError(e)
    }
  }

  // -- who am I -----------------------------------------------------------------
  async function refreshMe() {
    const u = url.value
    me.value = null
    meError.value = null
    if (!u) return
    const mine = ++token
    try {
      const r = await api.serverWhoami(u)
      if (mine === token) me.value = r
    } catch (e) {
      if (mine === token) meError.value = toApiError(e)
    }
  }

  async function login(username: string, password: string) {
    const u = url.value
    if (!u) return false
    const r = await run(() => api.serverLogin(u, username, password), () => 'Signed in')
    await refreshMe()
    return !!r
  }

  // -- lists --------------------------------------------------------------------
  async function fill<T>(slice: Ref<Slice<T[]>>, fetch: (u: string) => Promise<T[]>) {
    const u = url.value
    if (!u) return
    slice.value = { ...slice.value, loading: true, error: null }
    try {
      const data = await fetch(u)
      if (u === url.value) slice.value = { data, loading: false, error: null }
    } catch (e) {
      if (u === url.value) slice.value = { data: [], loading: false, error: toApiError(e) }
    }
  }
  const loadUsers = () => fill(users, async (u) => (await api.serverUsers(u)).users)
  const loadKeys = () => fill(keys, async (u) => (await api.serverKeys(u)).keys)
  const loadUserGrants = (user: string) => ((lastUser = user), fill(userGrants, async (u) => (await api.serverUserGrants(u, user)).grants ?? []))
  const loadRepoAccess = (repo: string) => ((lastRepo = repo), fill(repoAccess, async (u) => (await api.serverRepoAccess(u, repo)).access ?? []))
  const reloadAccess = async () => {
    await Promise.all([refreshMe(), lastUser ? loadUserGrants(lastUser) : null, lastRepo ? loadRepoAccess(lastRepo) : null])
  }
  const loadRepos = () => fill(repos, async (u) => (await api.serverRepos(u)).repos)

  // -- writes -------------------------------------------------------------------
  /** `then` runs after a success so the list reflects it. */
  async function write<T>(fn: (u: string) => Promise<T>, ok: (r: T) => string | undefined, then: () => Promise<unknown>) {
    const u = url.value
    if (!u) return null
    const r = await run(() => fn(u), ok)
    await then()
    return r
  }

  const createUser = (user: string, email: string, role: string, password: string) =>
    write((u) => api.serverUserCreate(u, user, email, role, password), () => `Added ${user}`, loadUsers)
  const setRole = (user: string, role: string) => write((u) => api.serverUserSetRole(u, user, role), () => `${user} is now ${role}`, loadUsers)
  const resetPassword = (user: string, password: string) =>
    write((u) => api.serverUserResetPassword(u, user, password), () => `New password set for ${user}`, async () => {})
  const disableUser = (user: string) => write((u) => api.serverUserDisable(u, user), () => `${user} can no longer sign in`, loadUsers)
  const enableUser = (user: string) => write((u) => api.serverUserEnable(u, user), () => `${user} can sign in again`, loadUsers)
  const grant = (user: string, repoName: string, level: string) =>
    write((u) => api.serverGrantSet(u, user, repoName, level), () => `${user} can ${level === 'read' ? 'read' : level === 'write' ? 'change' : 'manage'} ${repoName}`, reloadAccess)
  const revokeGrant = (user: string, repoName: string) =>
    write((u) => api.serverGrantRemove(u, user, repoName), () => `${user} no longer has access to ${repoName}`, reloadAccess)

  /** `permissions` empty = everything you can do yourself; otherwise only those (`repo:read`, `repo:write`, `repo:admin`). */
  async function createKey(name: string, permissions: string[] = []) {
    const r = await write((u) => api.serverKeyCreate(u, name, permissions), () => undefined, loadKeys)
    if (r?.key) newKey.value = { name, key: r.key }
    return !!r
  }
  const revokeKey = (id: string, name: string) => write((u) => api.serverKeyRevoke(u, id), () => `Key ${name} revoked`, loadKeys)
  const dismissKey = () => (newKey.value = null)

  const createRepo = (name: string) => write((u) => api.serverRepoCreate(u, name), () => `Created ${name}`, loadRepos)
  async function deleteRepo(name: string, typedName: string, force: boolean) {
    const r = await write((u) => api.serverRepoDelete(u, name, typedName, force), (x) => (x.storage_retained ? undefined : `Deleted ${name}`), loadRepos)
    if (r?.storage_retained) retainedNote.value = { name, backend: r.backend }
    return !!r
  }

  return {
    servers, local, localError, listed, atLimit, testStorage, log, selected, targets, target, isLocal, isNew, url, access,
    pickable, defaultServer, defaultTarget, setDefault, removedServers, autoStart, setAutoStart,
    health, checkHealth, stateOf, refreshFor, startPrompt, starting, gating, answerStart, preflight, startLocal, portFor, askPort, startFailedId, changePort, retarget, reposOn, ensureHosted, withNewRepo, loginTo,
    found, finding, findError, discover, adopt, localInfo, reposUsing, remove,
    me, meError, users, keys, repos, userGrants, repoAccess, busy, actionError, newKey, retainedNote,
    init, select, addServer, forgetServer, refreshLocal, refreshLog, setUp, start, stop, setNetwork,
    refreshMe, login, loadUsers, loadKeys, loadRepos, loadUserGrants, loadRepoAccess,
    createUser, disableUser, enableUser, setRole, resetPassword, grant, revokeGrant, createKey, revokeKey, dismissKey, createRepo, deleteRepo,
  }
})
