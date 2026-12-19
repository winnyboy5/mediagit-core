import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useToast } from '@/components/useToast'
import { errorAction, identityRequest } from '@/lib/errorActions'
import { plainError } from '@/lib/errorText'
import { useOpsStore } from '@/stores/ops'
import { useRepoStore } from '@/stores/repo'
import { useSyncStore } from '@/stores/sync'

const push = vi.hoisted(() => vi.fn())
vi.mock('@/router', () => ({ router: { push, currentRoute: { value: { path: '/changes' } } } }))

const err = (code: string, message = 'boom') => ({ code, message })
let ops: ReturnType<typeof useOpsStore>
const toast = useToast()
const last = () => toast.items.value[toast.items.value.length - 1]
beforeEach(() => {
  setActivePinia(createPinia())
  ops = useOpsStore()
  ops.reset()
  toast.items.value.forEach((t) => toast.dismiss(t.id))
  identityRequest.value = null
})

describe('errorAction map', () => {
  it('gives each known code its button, and nothing for others', () => {
    expect(errorAction('author_missing')?.label).toBe('Set name and email')
    expect(errorAction('no_upstream')?.label).toBe('Publish branch')
    expect(errorAction('remote_missing')?.label).toBe('Add remote')
    expect(errorAction('server_error')).toBeUndefined()
  })
  it('author_missing opens the identity dialog carrying the retry', () => {
    const retry = () => {}
    errorAction('author_missing', retry)!.run()
    expect(identityRequest.value).toEqual({ retry })
  })
})

describe('remote_missing and publish', () => {
  it('Add remote goes to the Sync page', async () => {
    errorAction('remote_missing')!.run()
    await vi.waitFor(() => expect(push).toHaveBeenCalledWith('/branches/sync'))
  })
  it('publishing while another transfer runs says to wait, not nothing', async () => {
    const repo = useRepoStore()
    repo.path = '/r'
    repo.status = { branch: { name: 'x', detached: false, upstream: null } } as never
    ops.begin({ kind: 'fetch', label: 'Fetch origin' })
    expect(await useSyncStore().publish()).toBe(false)
    expect(last()).toMatchObject({ kind: 'warning', title: expect.stringContaining('Publish branch x'), description: expect.stringMatching(/wait/i) })
  })
})

describe('plain text for the new codes', () => {
  it('remote_missing, no_upstream, branch_not_found', () => {
    expect(plainError('author_missing', 'x').text).not.toMatch(/Settings/)
    expect(plainError('remote_missing', "Remote 'origin' not found in configuration.\n\nAdd it with: takewhale remote add").text).toBe('This repository has no server to send to yet. Add a remote first.')
    expect(plainError('no_upstream', "Branch 'x' is not on the server yet.\n\nRun: takewhale push -u origin x").text).toBe("Branch 'x' is not on the server yet.")
    expect(plainError('branch_not_found', "Branch 'x' is not here or on the server.\n\nTry fetch").text).toBe("Branch 'x' is not here or on the server.")
    // Offline: the engine's honest sentence, not "not on the server".
    expect(plainError('branch_not_found', "Branch 'x' is not here, and the server could not be reached to look for it.").text).toBe("Branch 'x' is not here, and the server could not be reached to look for it.")
  })
})

describe('ops.fail toast', () => {
  const failed = (spec: { quiet?: boolean }, e: { code: string; message: string }) => {
    const id = ops.begin({ kind: 'push', label: 'Send origin', ...spec })
    ops.fail(id, e)
    return id
  }
  it('raises an error toast with the label, message and the code action', () => {
    failed({}, err('author_missing', 'Add your name.'))
    expect(last()).toMatchObject({ kind: 'error', title: 'Send origin', description: 'Add your name.' })
    last()!.action!.run()
    expect(identityRequest.value).not.toBeNull()
  })
  it('the action retries through the op, set after fail()', () => {
    let n = 0
    const id = failed({}, err('author_missing'))
    ops.ops.find((o) => o.id === id)!.retry = () => n++
    last()!.action!.run()
    identityRequest.value!.retry!()
    expect(n).toBe(1)
  })
  it('a code with no action still toasts, without a button', () => {
    failed({}, err('server_error', 'Down.'))
    expect(last()!.action).toBeUndefined()
  })
  it('an op whose view shows its own banner raises no toast', () => {
    failed({ bannered: true } as never, err('author_missing'))
    expect(toast.items.value).toHaveLength(0)
  })
  it('quiet and cancelled raise nothing', () => {
    failed({ quiet: true }, err('author_missing'))
    failed({}, err('cancelled', 'Stopped.'))
    expect(toast.items.value).toHaveLength(0)
  })
})
