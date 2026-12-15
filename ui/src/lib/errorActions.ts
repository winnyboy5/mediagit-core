// Stores and the router load on first press: this file is imported by the ops store, and they import it back.
// One map from an error code to the button that fixes it. The toast and the error panel both read it.
import { shallowRef } from 'vue'

export interface ErrorAction {
  label: string
  run: () => void
}

/** Set while the "name and email" form is wanted; `retry` repeats the failed op once it is saved. */
export const identityRequest = shallowRef<{ retry?: () => void } | null>(null)

/** Counts saves of the user-wide name and email, so Settings can reload the line it shows. */
export const identitySaved = shallowRef(0)

/** The open repo and branch as the error is raised: a toast outlives a repo switch, and the button must not publish another one. */
const openBranch = () => import('@/stores/repo').then((m) => { const r = m.useRepoStore(); return { path: r.path, branch: r.status?.branch?.name } })
const publishFrom = (was: ReturnType<typeof openBranch>) => async () => {
  const [{ path, branch }, { useRepoStore }, { useSyncStore }, { useToast }] = await Promise.all([was, import('@/stores/repo'), import('@/stores/sync'), import('@/components/useToast')])
  const now = useRepoStore()
  if (now.path !== path || now.status?.branch?.name !== branch) return useToast().push({ kind: 'warning', title: `Publish branch ${branch ?? ''}`.trim(), description: `Open ${path ?? 'that repository'} on branch ${branch ?? '?'} to publish it.` })
  void useSyncStore().publish()
}

/** The server whose start failed; with none on record (the error came from somewhere else), the local server the repo sends to. */
async function changePort() {
  const [{ useServerStore }, { useSyncStore }, { matchServer }] = await Promise.all([import('@/stores/server'), import('@/stores/sync'), import('@/lib/servers')])
  const st = useServerStore()
  st.askPort(st.startFailedId ?? matchServer(useSyncStore().sendUrl, st.servers, []).local?.id ?? null)
}

/** `retry` is read when the button is pressed, because a failed op gets its retry after it fails. */
export function errorAction(code: string, retry?: () => void): ErrorAction | undefined {
  switch (code) {
    case 'author_missing':
      return { label: 'Set name and email', run: () => (identityRequest.value = { retry }) }
    case 'no_upstream':
      return { label: 'Publish branch', run: publishFrom(openBranch()) }
    case 'port_in_use':
    case 'port_taken':
      return { label: 'Change port…', run: () => void changePort() }
    case 'remote_missing':
      return { label: 'Add remote', run: () => void import('@/router').then((m) => m.router.push('/branches/sync')) }
  }
}
