import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

const api = vi.hoisted(() => ({
  repoStatus: vi.fn(),
  allowRepo: vi.fn(),
  lastRepoSet: vi.fn(),
  lastRepoGet: vi.fn(),
  lockRepo: vi.fn(),
}))
vi.mock('@/api', async (orig) => ({ ...(await orig<typeof import('@/api')>()), api }))

import { useRepoStore } from '@/stores/repo'
import { useUnlockStore } from '@/stores/unlock'

const ROOT = 'C:/Users/runneradmin/Temp/locked-film'

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  api.allowRepo.mockResolvedValue(undefined)
  api.lastRepoSet.mockResolvedValue(undefined)
  api.lastRepoGet.mockResolvedValue(null)
  api.lockRepo.mockResolvedValue(undefined)
})

describe('unlock state follows the repository root, not the folder that was opened', () => {
  // Opening a subfolder, or the same folder spelled another way (an 8.3 short name), unlocks
  // under that spelling during the first status call; the app then works on the backend's root.
  for (const opened of [`${ROOT}/shots`, 'C:/Users/RUNNER~1/Temp/locked-film']) {
    it(`opened as ${opened}: the root shows as unlocked`, async () => {
      const unlock = useUnlockStore()
      api.repoStatus.mockImplementation(async (dir: string) => {
        // What the api layer does on needs_input: the prompt unlocks the path the command used.
        unlock.unlocked.add(dir)
        unlock.locked.delete(dir)
        return { root: ROOT, branch: { name: 'main' }, summary: {} }
      })
      expect(await useRepoStore().open(opened)).toBe(true)
      expect(useRepoStore().path).toBe(ROOT)
      expect(unlock.unlocked.has(ROOT)).toBe(true)
      expect(unlock.locked.has(ROOT)).toBe(false)
    })
  }

  it('a stale locked mark on the opened spelling never marks an unlocked root as locked', async () => {
    const unlock = useUnlockStore()
    const short = 'C:/Users/RUNNER~1/Temp/locked-film'
    // An earlier Cancel under the short name, then the root was unlocked directly.
    unlock.locked.add(short)
    unlock.unlocked.add(ROOT)
    api.repoStatus.mockResolvedValue({ root: ROOT, branch: { name: 'main' }, summary: {} })
    await useRepoStore().open(short)
    expect(unlock.unlocked.has(ROOT)).toBe(true)
    expect(unlock.locked.has(ROOT)).toBe(false)
    expect(unlock.locked.has(short)).toBe(false)
  })
})
