import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent, h, nextTick } from 'vue'
import { mount } from '@vue/test-utils'

const api = vi.hoisted(() => ({
  configSet: vi.fn(),
  configSetGlobal: vi.fn(),
  repoStatus: vi.fn(),
  allowRepo: vi.fn(),
  merge: vi.fn(),
  mergeControl: vi.fn(),
  branchList: vi.fn(),
  tagCreate: vi.fn(),
  tagList: vi.fn(),
  stashList: vi.fn(),
  log: vi.fn(),
  revert: vi.fn(),
  lockCreate: vi.fn(),
  lockList: vi.fn(),
  remoteList: vi.fn(),
  pull: vi.fn(),
  configListGlobal: vi.fn(),
  authRun: vi.fn(),
}))
vi.mock('@/api', async (orig) => ({ ...(await orig<typeof import('@/api')>()), api }))

import IdentityDialog from '@/components/IdentityDialog.vue'
import { errorAction, identityRequest } from '@/lib/errorActions'
import { useLocksStore } from '@/stores/locks'
import { useMergeStore } from '@/stores/merge'
import { useSyncStore } from '@/stores/sync'
import { useUndoStore } from '@/stores/undo'
import { useRepoStore } from '@/stores/repo'
import { useTagsStashStore } from '@/stores/tagsStash'

const authorMissing = { code: 'author_missing', message: 'no author' }
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0))
}

async function openDialog(retry?: () => void) {
  const w = mount(defineComponent({ render: () => h(IdentityDialog) }), { global: { plugins: [createPinia()] }, attachTo: document.body })
  identityRequest.value = { retry }
  await nextTick()
  await flush()
  return w
}
const inputs = () => [...document.body.querySelectorAll<HTMLInputElement>('[role=dialog] input')]
async function fill(name: string, email: string) {
  const [n, e] = inputs()
  n!.value = name
  n!.dispatchEvent(new Event('input'))
  e!.value = email
  e!.dispatchEvent(new Event('input'))
  await flush()
}
const submit = async () => {
  document.body.querySelector<HTMLFormElement>('#identity-form')!.dispatchEvent(new Event('submit', { cancelable: true }))
  await flush()
}
const cancel = async () => {
  ;[...document.body.querySelectorAll('[role=dialog] button')].find((b) => b.textContent?.trim() === 'Cancel')!.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  await flush()
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  identityRequest.value = null
  document.body.innerHTML = ''
})

describe('author_missing asks once, stores user-wide, retries once', () => {
  it('the button opens the dialog', async () => {
    const w = await openDialog()
    expect(document.body.querySelector('[role=dialog]')).not.toBeNull()
    w.unmount()
  })

  it('saves name and email with --global calls, then retries the original action exactly once', async () => {
    api.configSetGlobal.mockResolvedValue({})
    const retry = vi.fn()
    const w = await openDialog(retry)
    await fill('  Mira Okafor ', 'mira@x.example')
    await submit()
    expect(api.configSetGlobal.mock.calls).toEqual([
      ['author.name', 'Mira Okafor'],
      ['author.email', 'mira@x.example'],
    ])
    expect(api.configSet).not.toHaveBeenCalled()
    expect(retry).toHaveBeenCalledTimes(1)
    expect(identityRequest.value).toBeNull()
    w.unmount()
  })

  it('refuses an empty name or an email without @ before calling the CLI', async () => {
    const retry = vi.fn()
    const w = await openDialog(retry)
    await fill('', 'a@b.example')
    await submit()
    await fill('Mira', 'not-an-email')
    await submit()
    expect(api.configSetGlobal).not.toHaveBeenCalled()
    expect(retry).not.toHaveBeenCalled()
    w.unmount()
  })

  it('shows the CLI error and does not retry when saving fails', async () => {
    api.configSetGlobal.mockRejectedValue({ code: 'error', message: 'disk full' })
    const retry = vi.fn()
    const w = await openDialog(retry)
    await fill('Mira', 'mira@x.example')
    await submit()
    expect(retry).not.toHaveBeenCalled()
    expect(document.body.textContent).toContain('disk full')
    expect(identityRequest.value).not.toBeNull()
    w.unmount()
  })

  it('cancel does not save and does not retry', async () => {
    const retry = vi.fn()
    const w = await openDialog(retry)
    await cancel()
    expect(api.configSetGlobal).not.toHaveBeenCalled()
    expect(retry).not.toHaveBeenCalled()
    expect(identityRequest.value).toBeNull()
    w.unmount()
  })
})

describe('merge and tag errors offer the same button, wired to a retry', () => {
  beforeEach(() => {
    useRepoStore().path = '/r'
    api.repoStatus.mockResolvedValue({ branch: { name: 'main' }, summary: {} })
    api.allowRepo.mockResolvedValue(undefined)
    api.branchList.mockResolvedValue({ current: 'main', branches: [] })
    api.tagList.mockResolvedValue({ tags: [] })
    api.stashList.mockResolvedValue({ stashes: [] })
    api.log.mockResolvedValue({ commits: [], refs: [] })
  })

  it('a merge that fails with author_missing retries the same merge after the dialog', async () => {
    api.merge.mockRejectedValueOnce(authorMissing).mockResolvedValueOnce({ status: 'merged', conflicts: [] })
    const m = useMergeStore()
    await m.start('dev', 'recursive', {})
    expect(m.error?.code).toBe('author_missing')
    errorAction(m.error!.code, () => m.retry?.())!.run()
    expect(identityRequest.value).not.toBeNull()
    identityRequest.value!.retry!()
    await flush()
    expect(api.merge).toHaveBeenCalledTimes(2)
    expect(api.merge.mock.calls[1]!.slice(1, 3)).toEqual(['dev', 'recursive'])
  })

  it('a tag that fails with author_missing retries the same tag after the dialog', async () => {
    api.tagCreate.mockRejectedValueOnce(authorMissing).mockResolvedValueOnce({})
    const t = useTagsStashStore()
    await t.createTag('v1', {})
    expect(t.actionError?.code).toBe('author_missing')
    errorAction(t.actionError!.code, () => t.retry?.())!.run()
    identityRequest.value!.retry!()
    await flush()
    expect(api.tagCreate).toHaveBeenCalledTimes(2)
    expect(api.tagCreate.mock.calls[1]![1]).toBe('v1')
  })
})

describe('revert, lock and sync errors offer the same button with a retry', () => {
  beforeEach(() => {
    useRepoStore().path = '/r'
    api.repoStatus.mockResolvedValue({ branch: { name: 'main' }, summary: {} })
    api.allowRepo.mockResolvedValue(undefined)
    api.log.mockResolvedValue({ commits: [], refs: [] })
    api.lockList.mockResolvedValue({ locks: [] })
    api.remoteList.mockResolvedValue({ remotes: [] })
    api.authRun.mockResolvedValue(null)
  })
  const viaDialog = async (code: string, retry?: () => void) => {
    errorAction(code, () => retry?.())!.run()
    identityRequest.value!.retry!()
    await flush()
  }

  it('a revert that fails with author_missing is repeated after the dialog', async () => {
    api.revert.mockRejectedValueOnce(authorMissing).mockResolvedValueOnce({ status: 'committed', conflicts: [] })
    const u = useUndoStore()
    u.ask({ kind: 'revert', rev: 'abc1234' } as never)
    await u.confirm()
    expect(u.error?.code).toBe('author_missing')
    await viaDialog(u.error!.code, u.retry)
    expect(api.revert).toHaveBeenCalledTimes(2)
  })

  it('a lock that fails with author_missing is repeated after the dialog', async () => {
    api.lockCreate.mockRejectedValueOnce(authorMissing).mockResolvedValueOnce({ owner: 'Mira' })
    const l = useLocksStore()
    await l.lock('art/hero.psd')
    expect(l.actionError?.code).toBe('author_missing')
    await viaDialog(l.actionError!.code, l.retry)
    expect(api.lockCreate).toHaveBeenCalledTimes(2)
    expect(api.lockCreate.mock.calls[1]![1]).toBe('art/hero.psd')
  })

  it('a pull that fails with author_missing is repeated after the dialog', async () => {
    api.pull.mockRejectedValueOnce(authorMissing).mockResolvedValueOnce({})
    const sy = useSyncStore()
    await sy.run('pull')
    expect(sy.actionError?.code).toBe('author_missing')
    await viaDialog(sy.actionError!.code, sy.retry)
    expect(api.pull).toHaveBeenCalledTimes(2)
  })
})

describe('Settings user-wide line', () => {
  it('reloads after the dialog saves', async () => {
    api.configSetGlobal.mockResolvedValue({})
    const { identitySaved } = await import('@/lib/errorActions')
    const before = identitySaved.value
    const w = await openDialog()
    await fill('Mira', 'mira@x.example')
    await submit()
    expect(identitySaved.value).toBe(before + 1)
    w.unmount()
  })
})
