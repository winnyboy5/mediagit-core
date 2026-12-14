import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { mount } from '@vue/test-utils'
import { errorAction } from '@/lib/errorActions'
import { useRepoStore } from '@/stores/repo'
import { useServerStore } from '@/stores/server'
import { useSyncStore } from '@/stores/sync'
import ServerChip from '@/shell/ServerChip.vue'
import { useToast } from '@/components/useToast'

vi.mock('@/router', () => ({ router: { push: vi.fn(), currentRoute: { value: { path: '/' } } } }))
vi.mock('vue-router', () => ({ useRouter: () => ({ push: vi.fn() }) }))

const local = (over = {}) => ({ id: 'a1', name: 'Studio', state: 'stopped', url: 'http://127.0.0.1:4100', port: 4100, pid: 0, data_dir: '/d', log_path: '/l', lan: false, ...over }) as never

beforeEach(() => setActivePinia(createPinia()))

describe('Publish branch belongs to the repo that failed', () => {
  it('does not publish another repository after a switch', async () => {
    const repo = useRepoStore()
    repo.path = '/a'
    repo.status = { branch: { name: 'x', detached: false, upstream: null } } as never
    const sync = useSyncStore()
    const publish = vi.spyOn(sync, 'publish').mockResolvedValue(true)
    const action = errorAction('no_upstream')!
    await new Promise((r) => setTimeout(r, 0)) // the toast has been up for a moment
    repo.path = '/b'
    action.run()
    await vi.waitFor(() => expect(useToast().items.value.at(-1)?.kind).toBe('warning'))
    expect(publish).not.toHaveBeenCalled()
  })
  it('publishes when still on that repo and branch', async () => {
    const repo = useRepoStore()
    repo.path = '/a'
    repo.status = { branch: { name: 'x', detached: false, upstream: null } } as never
    const publish = vi.spyOn(useSyncStore(), 'publish').mockResolvedValue(true)
    errorAction('no_upstream')!.run()
    await vi.waitFor(() => expect(publish).toHaveBeenCalled())
  })
})

describe('Change port... with no failed start on record', () => {
  it('targets the local server the repo sends to', async () => {
    const st = useServerStore()
    st.servers = [local()]
    st.startFailedId = null
    const sync = useSyncStore()
    sync.remotes = [{ name: 'origin', url: 'http://127.0.0.1:4100/r', push_url: null }] as never
    errorAction('port_in_use')!.run()
    await vi.waitFor(() => expect(st.portFor).toBe('a1'))
  })
})

describe('ServerChip state word', () => {
  it('a running server is named "running" to a screen reader, not only by a green dot', () => {
    const st = useServerStore()
    st.servers = [local({ state: 'running' })]
    const sync = useSyncStore()
    sync.remotes = [{ name: 'origin', url: 'http://127.0.0.1:4100/r', push_url: null }] as never
    sync.loaded = true
    const w = mount(ServerChip, { global: { stubs: { Button: true } } })
    expect(w.get('button.chip').attributes('aria-label')).toBe('Studio (running)')
  })
})
