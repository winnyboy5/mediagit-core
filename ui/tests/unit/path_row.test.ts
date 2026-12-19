import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent, h } from 'vue'
import { flushPromises, mount } from '@vue/test-utils'
import { createMemoryHistory, createRouter, RouterView } from 'vue-router'

const api = vi.hoisted(() => ({ pathStatus: vi.fn(), pathInstall: vi.fn(), configListGlobal: vi.fn() }))
vi.mock('@/api', async (orig) => {
  const real = await orig<typeof import('@/api')>()
  return { ...real, api: { ...real.api, ...api } }
})

import SettingsView from '@/views/SettingsView.vue'
import { useRepoSettingsStore } from '@/stores/settings'

const status = (o: object) => ({ kind: 'macos', state: 'missing', link: '/usr/local/bin/takewhale', binDirOnPath: true, pathLine: null, ...o })

async function open() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const rs = useRepoSettingsStore()
  rs.refresh = vi.fn()
  rs.loaded = true
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: '/settings/:section', component: SettingsView }] })
  await router.push('/settings/a')
  const w = mount(defineComponent({ render: () => h(RouterView) }), { global: { plugins: [pinia, router] } })
  await flushPromises()
  return w
}
const row = (w: Awaited<ReturnType<typeof open>>) => w.find('[data-testid=command-line]')
const button = (w: Awaited<ReturnType<typeof open>>) => row(w).find('button')

beforeEach(() => vi.resetAllMocks())

describe('Settings: add takewhale to PATH', () => {
  it('is hidden when there is nothing to offer (Windows, deb, dev)', async () => {
    api.pathStatus.mockResolvedValue(status({ kind: 'none' }))
    expect((await open()).find('[data-testid=command-line]').exists()).toBe(false)
  })

  it('is hidden when the status call fails', async () => {
    api.pathStatus.mockRejectedValue({ code: 'error', message: 'x' })
    expect((await open()).find('[data-testid=command-line]').exists()).toBe(false)
  })

  it('shows Add when missing and installs on click, then shows the linked state with no button', async () => {
    api.pathStatus.mockResolvedValue(status({}))
    api.pathInstall.mockResolvedValue(status({ state: 'linked' }))
    const w = await open()
    expect(button(w).text()).toBe('Add takewhale to PATH')
    await button(w).trigger('click')
    await flushPromises()
    expect(api.pathInstall).toHaveBeenCalledTimes(1)
    expect(row(w).text()).toContain('is set up')
    expect(row(w).find('button').exists()).toBe(false)
  })

  it('reads Update when the copied CLI is older and Repair when the link is dead', async () => {
    api.pathStatus.mockResolvedValue(status({ kind: 'appimage', state: 'update', link: '/h/.local/bin/takewhale' }))
    expect(button(await open()).text()).toBe('Update')
    api.pathStatus.mockResolvedValue(status({ state: 'broken' }))
    expect(button(await open()).text()).toBe('Repair')
  })

  it('blocked: says so, offers no button', async () => {
    api.pathStatus.mockResolvedValue(status({ state: 'blocked' }))
    const w = await open()
    expect(row(w).text()).toContain('left alone')
    expect(row(w).find('button').exists()).toBe(false)
  })

  it('AppImage with ~/.local/bin off PATH shows the line to add, and never edits anything itself', async () => {
    api.pathStatus.mockResolvedValue(status({ kind: 'appimage', link: '/h/.local/bin/takewhale', binDirOnPath: false, pathLine: 'export PATH="$HOME/.local/bin:$PATH"' }))
    const w = await open()
    expect(w.find('[data-testid=path-line]').text()).toContain('export PATH="$HOME/.local/bin:$PATH"')
  })

  it('a failed install shows the message; a cancelled admin prompt shows nothing', async () => {
    api.pathStatus.mockResolvedValue(status({}))
    api.pathInstall.mockRejectedValueOnce({ code: 'path_blocked', message: 'Something else is already there' })
    const w = await open()
    await button(w).trigger('click')
    await flushPromises()
    expect(row(w).text()).toContain('Something else is already there')
    api.pathInstall.mockRejectedValueOnce({ code: 'cancelled', message: 'User canceled.' })
    await button(w).trigger('click')
    await flushPromises()
    expect(row(w).text()).not.toContain('User canceled')
    expect(row(w).text()).not.toContain('Something else')
  })
})

describe('Settings: user-wide identity', () => {
  const text = async () => (await open()).find('[data-testid=user-wide-identity]').text()
  it('shows the name and email saved for every repository', async () => {
    api.pathStatus.mockResolvedValue(status({ kind: 'none' }))
    api.configListGlobal.mockResolvedValue({ action: 'list', entries: [{ key: 'author.name', value: 'Mira' }, { key: 'author.email', value: 'm@x.example' }] })
    expect(await text()).toContain('Mira <m@x.example>')
  })
  it('says not set yet when the file has nothing', async () => {
    api.pathStatus.mockResolvedValue(status({ kind: 'none' }))
    api.configListGlobal.mockResolvedValue({ action: 'list', entries: [{ key: 'author.name', value: null }, { key: 'author.email', value: null }] })
    expect(await text()).toContain('not set yet')
  })
})
