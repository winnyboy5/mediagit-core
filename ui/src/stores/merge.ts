import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { api, type MergeOpts, type MergeReport, type MergeStrategy } from '@/api'
import { mergeSummary, toConflicts, type Conflict, type Side } from '@/lib/merge'
import { useAction } from './action'
import { useBranchesStore } from './branches'
import { useRepoStore } from './repo'

/** Merge & conflicts: start a merge, choose a version per conflicted file, continue or abort. */
export const useMergeStore = defineStore('merge', () => {
  const repo = useRepoStore()
  const branches = useBranchesStore()
  const { busy, error, running, run } = useAction(() => branches.refresh())

  /** A merge stopped on conflicts and is waiting for decisions. */
  const active = ref(false)
  const conflicts = shallowRef<Conflict[]>([])
  const theirsName = ref<string | null>(null)
  /** Commit of the branch being merged in; needed to take "their" version of a file. */
  const theirsOid = ref<string | null>(null)
  const last = ref<MergeReport | null>(null)
  /** Their commit: remembered from the start, else the one the repo says is being merged. */
  const theirsCommit = computed(() => theirsOid.value ?? repo.status?.operation?.theirs ?? null)

  /** Button wording: the two branches by name. */
  const sideNames = computed(() => ({ ours: branches.current ?? 'my version', theirs: theirsName.value ?? 'their version' }))
  const resolved = computed(() => conflicts.value.filter((c) => c.resolved).length)
  const canContinue = computed(() => active.value && resolved.value === conflicts.value.length)

  function apply(r: MergeReport, name: string | null, oid: string | null) {
    last.value = r
    // `not_committed` (merge --no-commit) waits for Finish with nothing to decide.
    if (r.status === 'conflict' || r.status === 'not_committed') {
      active.value = true
      conflicts.value = toConflicts(r.conflicts)
      if (name) {
        theirsName.value = name
        theirsOid.value = oid
      }
    } else {
      active.value = false
      conflicts.value = []
      theirsName.value = null
      theirsOid.value = null
    }
  }

  const isStopped = (r: MergeReport) => r.status === 'conflict'

  /** Repeats the failed start or finish, for the button that fixes the error (such as the missing author). */
  const retry = ref<(() => void) | undefined>()

  async function start(name: string, strategy: MergeStrategy, opts: MergeOpts = {}) {
    retry.value = () => void start(name, strategy, opts)
    const oid = branches.list.find((b) => b.name === name)?.oid ?? null
    const r = await run(`Merge ${name}`, (root, report) => api.merge(root, name, strategy, opts, report), mergeSummary, isStopped)
    // A squash leaves no MERGE_HEAD, so there is nothing to Finish or Cancel: just show the report.
    if (r) opts.squash && r.value.status === 'not_committed' ? (last.value = r.value) : apply(r.value, name, oid)
    return !!r
  }

  async function resolve(path: string, side: Side) {
    const oid = theirsCommit.value
    if (side === 'theirs' && !oid) return false
    const label = side === 'ours' ? sideNames.value.ours : sideNames.value.theirs
    const ours = repo.status?.operation?.ours_commit ?? 'HEAD'
    const r = await run(
      `Keep ${label} of ${path}`,
      (root) => api.mergeResolve(root, path, side, ours, oid ?? ''),
      () => `Kept ${label}`,
    )
    if (r) conflicts.value = conflicts.value.map((c) => (c.path === path ? { ...c, resolved: side } : c))
    return !!r
  }

  async function control(action: 'continue' | 'abort') {
    const label = action === 'continue' ? 'Finish merge' : 'Cancel merge'
    retry.value = () => void control(action)
    const r = await run(label, (root, report) => api.mergeControl(root, action, report), mergeSummary, isStopped)
    if (r) apply(r.value, null, null)
    return !!r
  }

  watch(
    () => repo.path,
    () => {
      active.value = false
      conflicts.value = []
      theirsName.value = null
      theirsOid.value = null
      last.value = null
      error.value = null
    },
  )

  return { apply, active, conflicts, sideNames, theirsName, theirsOid, theirsCommit, last, resolved, canContinue, busy, error, running, retry, start, resolve, continue: () => control('continue'), abort: () => control('abort') }
})
