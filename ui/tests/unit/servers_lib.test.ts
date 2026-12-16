import { describe, expect, it } from 'vitest'
import type { LocalServer } from '@/api'
import { LOCAL_SERVER_LIMIT, matchServer, newRepoCheck, originOf, repoNameOf, swapOrigin } from '@/lib/servers'

const local = (over: Partial<LocalServer> = {}): LocalServer => ({
  id: 'a1',
  name: 'Studio',
  state: 'running',
  url: 'http://127.0.0.1:4100',
  port: 4100,
  pid: 1,
  data_dir: '/d',
  log_path: '/d/log',
  lan: false,
  ...over,
})

describe('originOf', () => {
  it('keeps http(s) origins, drops paths and credentials', () => {
    expect(originOf('https://takewhale.studio.example/hero-film')).toBe('https://takewhale.studio.example')
    expect(originOf('http://10.0.0.5:3000/x/y')).toBe('http://10.0.0.5:3000')
    expect(originOf('https://bob:secret@takewhale.studio.example/x')).toBe('https://takewhale.studio.example')
    expect(originOf('/repos/local')).toBeNull()
    expect(originOf('ssh://host/x')).toBeNull()
    expect(originOf('')).toBeNull()
  })
  it('localhost and [::1] are 127.0.0.1', () => {
    expect(originOf('http://localhost:4100/x')).toBe('http://127.0.0.1:4100')
    expect(originOf('http://[::1]:4100/x')).toBe('http://127.0.0.1:4100')
  })
})

describe('matchServer', () => {
  it('local server by its own address, however it is spelled', () => {
    for (const u of ['http://127.0.0.1:4100/hero', 'http://localhost:4100/hero', 'http://[::1]:4100/hero', 'http://me:pw@localhost:4100/hero']) {
      const m = matchServer(u, [local()], [])
      expect(m.kind).toBe('local')
      expect(m.name).toBe('Studio')
    }
  })
  it('a stopped local server still matches by its port', () => {
    expect(matchServer('http://127.0.0.1:4100/x', [local({ state: 'stopped', url: null })], []).kind).toBe('local')
  })
  it('port changed: the old address is no longer that server', () => {
    expect(matchServer('http://127.0.0.1:4100/x', [local({ url: 'http://127.0.0.1:4200', port: 4200 })], []).kind).toBe('unlisted')
  })
  it('external, folder, none', () => {
    expect(matchServer('https://takewhale.studio.example/x', [local()], [])).toMatchObject({ kind: 'external', origin: 'https://takewhale.studio.example' })
    expect(matchServer('D:\\repos\\remote', [], []).kind).toBe('folder')
    expect(matchServer('/srv/remote', [], []).kind).toBe('folder')
    expect(matchServer(null, [], []).kind).toBe('none')
  })
  it('a removed server is known by the saved record, any other loopback address is unlisted', () => {
    const removed = [{ name: 'Old studio', origin: 'http://127.0.0.1:4300' }]
    expect(matchServer('http://localhost:4300/x', [], removed)).toMatchObject({ kind: 'removed', name: 'Old studio' })
    expect(matchServer('http://127.0.0.1:4999/x', [], removed).kind).toBe('unlisted')
  })
  it('server list not loaded yet is not "removed"', () => {
    expect(matchServer('http://127.0.0.1:4100/x', null, []).kind).toBe('unlisted')
  })
})

describe('helpers', () => {
  it('limit is 3', () => expect(LOCAL_SERVER_LIMIT).toBe(3))
  it('swapOrigin keeps scheme and path, changes host:port', () => {
    expect(swapOrigin('http://localhost:4100/team/hero', 'http://127.0.0.1:4200')).toBe('http://127.0.0.1:4200/team/hero')
    expect(swapOrigin('http://127.0.0.1:4100', 'http://127.0.0.1:4200')).toBe('http://127.0.0.1:4200')
  })
  it('repoNameOf is the path of the address', () => {
    expect(repoNameOf('https://s.example/hero-film')).toBe('hero-film')
    expect(repoNameOf('https://s.example')).toBeNull()
  })
  it('new repo name: server rules, and an existing name joins it in plain words', () => {
    expect(newRepoCheck('hero film', ['a'])).toEqual({ error: expect.any(String), joins: false })
    expect(newRepoCheck('hero', ['hero'])).toEqual({ error: undefined, joins: true })
    expect(newRepoCheck('fresh', ['hero'])).toEqual({ error: undefined, joins: false })
    expect(newRepoCheck('', [])).toEqual({ error: undefined, joins: false })
  })
})
