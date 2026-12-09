// Which server a remote address is: one place, so the store, the top bar chip and the pickers agree.
import type { LocalServer } from '@/api'
import { repoNameError } from '@/lib/errorText'
import { load, save } from '@/lib/persist'

export { LOCAL_SERVER_LIMIT } from '@/lib/serverLimit'

/** A server that was taken off the list; the name is kept so repos that still point at it can say so. */
export interface RemovedServer {
  name: string
  origin: string
}

/**
 * http(s)://host[:port] of an address, or null for a folder path or junk.
 * `localhost` and `[::1]` are this computer (127.0.0.1); credentials in the address are dropped.
 */
export function originOf(address: string | null | undefined): string | null {
  if (!address) return null
  try {
    const u = new URL(address.trim())
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return null
    if (u.hostname === 'localhost' || u.hostname === '[::1]') u.hostname = '127.0.0.1'
    return u.origin
  } catch {
    return null
  }
}

/** http://host:port a local server answers on, known even while it is stopped. */
export const originOfLocal = (s: LocalServer): string | null => originOf(s.url ?? (s.port ? `http://127.0.0.1:${s.port}` : null))

export type ServerKind = 'none' | 'folder' | 'local' | 'removed' | 'unlisted' | 'external'
export interface ServerMatch {
  kind: ServerKind
  origin: string | null
  /** The server's name; the host for an external one, empty for the rest. */
  name: string
  local?: LocalServer
}

/**
 * Which server a remote address points at. `servers` null = the list has not loaded: nothing is
 * called "removed" on a guess.
 */
export function matchServer(address: string | null | undefined, servers: LocalServer[] | null, removed: RemovedServer[]): ServerMatch {
  if (!address) return { kind: 'none', origin: null, name: '' }
  const origin = originOf(address)
  if (!origin) return { kind: 'folder', origin: null, name: '' }
  const local = servers?.find((s) => originOfLocal(s) === origin)
  if (local) return { kind: 'local', origin, name: local.name, local }
  if (servers) {
    const gone = removed.find((r) => originOf(r.origin) === origin)
    if (gone) return { kind: 'removed', origin, name: gone.name }
  }
  if (new URL(origin).hostname === '127.0.0.1') return { kind: 'unlisted', origin, name: '' }
  return { kind: 'external', origin, name: origin.replace(/^https?:\/\//, '') }
}

/** The address with another host:port; scheme, path and query stay. */
export function swapOrigin(address: string, origin: string): string {
  const u = new URL(address)
  const to = new URL(origin)
  u.host = to.host
  u.protocol = to.protocol
  const out = u.toString()
  return address.endsWith('/') || u.pathname !== '/' ? out : out.slice(0, -1)
}

/** The repository name an address ends in, or null when it is only a server. */
export function repoNameOf(address: string): string | null {
  try {
    return decodeURIComponent(new URL(address).pathname.replace(/^\/+|\/+$/g, '')) || null
  } catch {
    return null
  }
}

/** A name typed for a new hosted repository: the server's rules, and whether it joins an existing one. */
export function newRepoCheck(name: string, existing: string[]): { error: string | undefined; joins: boolean } {
  const n = name.trim()
  if (!n) return { error: undefined, joins: false }
  const error = repoNameError(n)
  return { error, joins: !error && existing.includes(n) }
}

// Create with "Share on a server": the branch is published after the first saved version, not before there is one.
const PENDING = 'mg.pendingPublish'
export function markPendingPublish(path: string) {
  save(PENDING, [...new Set([...load<string[]>(PENDING, []), path])])
}
/** True once for a repository that was waiting for its first publish. */
export function takePendingPublish(path: string): boolean {
  const all = load<string[]>(PENDING, [])
  if (!all.includes(path)) return false
  save(PENDING, all.filter((p) => p !== path))
  return true
}
