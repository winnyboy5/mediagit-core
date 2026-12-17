import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import type { LocalServer } from '@/api'

const api = vi.hoisted(() => ({
  remoteList: vi.fn(),
  remotePing: vi.fn(),
  serverLocalList: vi.fn(),
  serverLocalLog: vi.fn(),
  serverWhoami: vi.fn(),
  serverRepos: vi.fn(),
  authRun: vi.fn(),
}))
vi.mock('@/api', async (orig) => ({ ...(await orig<typeof import('@/api')>()), api }))

import Select from '@/components/Select.vue'
import ServerPicker from '@/components/ServerPicker.vue'
import TextField from '@/components/TextField.vue'

const server: LocalServer = {
  id: 'a1',
  name: 'Studio',
  state: 'running',
  url: 'http://127.0.0.1:4100',
  port: 4100,
  pid: 42,
  data_dir: '/d',
  log_path: '/d/log',
  lan: false,
}

// The first server list is still in flight when the user acts; then it lands.
async function mountPending() {
  let land!: () => void
  api.serverLocalList.mockReturnValue(new Promise((r) => (land = () => r([server]))))
  const w = mount(ServerPicker, { props: { modelValue: '' } })
  await flushPromises()
  return { w, land }
}

beforeEach(() => {
  setActivePinia(createPinia())
  Object.values(api).forEach((f) => f.mockReset())
  api.remoteList.mockResolvedValue({ remotes: [] })
  api.serverLocalLog.mockResolvedValue('')
  api.serverWhoami.mockResolvedValue({ auth_enabled: false, logged_in: false, identity: null })
  api.authRun.mockResolvedValue(null)
  api.remotePing.mockResolvedValue({ reachable: true, status: 200 })
  api.serverRepos.mockResolvedValue({ repos: [] })
})

describe('ServerPicker late default', () => {
  it('does not override "Type an address" picked before the server list lands', async () => {
    const { w, land } = await mountPending()
    w.findComponent(Select).vm.$emit('update:modelValue', '__type__')
    await flushPromises()
    land()
    await flushPromises()
    expect(w.findComponent(Select).props('modelValue')).toBe('__type__')
    expect(w.findComponent(TextField).exists()).toBe(true)
  })

  it('keeps "Type an address" when the user opens the menu and re-picks it before the list lands', async () => {
    const { w, land } = await mountPending()
    // Re-picking the value already shown emits no update, so the open counts as the choice.
    await w.find('[data-testid="picker-server"] .trigger').trigger('pointerdown')
    land()
    await flushPromises()
    expect(w.findComponent(Select).props('modelValue')).toBe('__type__')
    expect(w.findComponent(TextField).exists()).toBe(true)
  })

  it('does not override an address typed before the server list lands', async () => {
    const { w, land } = await mountPending()
    w.findComponent(TextField).vm.$emit('update:modelValue', 'https://x.example/repo')
    await flushPromises()
    land()
    await flushPromises()
    expect(w.findComponent(Select).props('modelValue')).toBe('__type__')
    expect(w.emitted('update:modelValue')?.at(-1)).toEqual(['https://x.example/repo'])
  })

  it('still defaults to the listed server when the user did nothing', async () => {
    const { w, land } = await mountPending()
    land()
    await flushPromises()
    expect(w.findComponent(Select).props('modelValue')).toBe('local:a1')
  })
})
