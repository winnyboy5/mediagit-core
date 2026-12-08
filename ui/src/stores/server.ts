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
import { useRecentStore } from './recent'
import { useRepoStore } from './repo'

/** A local server's target id is `local:<id>`; `NEW` is the always-present "make one" entry. */
export const NEW = 'local:new'
export const localTarget = (id: string) => `local:${id}`
/** The most local servers the app keeps (the backend refuses a sixth with `limit`). */
export const MAX_LOCAL = 5

export interface Target {
  id: string
  label: string
  /** Where the CLI talks to it; null for a local server without an address and for the NEW entry. */
  url: string | null
}

/** http(s)://host[:port] of a remote's address, or null for a path or an unusable address. */
export function originOf(remoteUrl: string): string | null {
  try {
    const u = new URL(remoteUrl)
    return u.protocol === 'http:' || u.protocol === 'https:' ? u.origin : null
  } catch {
    return null
  }
}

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
  const atLimit = computed(() => (servers.value?.length ?? 0) >= MAX_LOCAL)
  /** http://host:port the CLI uses for a local server, known even while it is stopped. */
  const originOfLocal = (s: LocalServer) => s.url ?? (s.port ? `http://127.0.0.1:${s.port}` : null)
  const localFor = (origin: string) => servers.value?.find((s) => originOfLocal(s) === origin)

  const targets = computed<Target[]>(() => {
    const out: Target[] = (servers.value ?? []).map((s) => ({ id: localTarget(s.id), label: s.name, url: originOfLocal(s) }))
    out.push({ id: NEW, label: 'New local server', url: null })
    for (const url of [...remotes.value, ...saved.value]) {
      // A remote address that is one of our own servers is that server, not a second entry.
      if (!out.some((t) => t.id === url) && !localFor(url)) out.push({ id: url, label: url.replace(/^https?:\/\//, ''), url })
    }
    return out
  })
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

  function addServer(address: string): boolean {
    const origin = originOf(address.trim())
    if (!origin) return false
    const mine = localFor(origin)
    if (mine) {
      void select(localTarget(mine.id))
      return true
    }
    if (!saved.value.includes(origin) && !remotes.value.includes(origin)) {
      saved.value = [...saved.value, origin]
      save('mg.servers', saved.value)
    }
    void select(origin)
    return true
  }

  function forgetServer(origin: string) {
    saved.value = saved.value.filter((s) => s !== origin)
    save('mg.servers', saved.value)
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
  async function setUp(name: string, folder: string | undefined, username: string, email: string, password: string, storage?: StorageOpts) {
    const made = await run(() => api.serverLocalSetup(name, folder, username, email, password, storage))
    if (!made) return false
    upsert(made)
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
  async function adopt(folder: string, name: string) {
    const made = await run(() => api.serverLocalAdopt(folder, name), () => `Added ${name}`)
    if (!made) return false
    upsert(made)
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
    found, finding, findError, discover, adopt, localInfo, reposUsing, remove,
    me, meError, users, keys, repos, userGrants, repoAccess, busy, actionError, newKey, retainedNote,
    init, select, addServer, forgetServer, refreshLocal, refreshLog, setUp, start, stop, setNetwork,
    refreshMe, login, loadUsers, loadKeys, loadRepos, loadUserGrants, loadRepoAccess,
    createUser, disableUser, enableUser, setRole, resetPassword, grant, revokeGrant, createKey, revokeKey, dismissKey, createRepo, deleteRepo,
  }
})
