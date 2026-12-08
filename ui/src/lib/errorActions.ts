// Stores and the router load on first press: this file is imported by the ops store, and they import it back.
// One map from an error code to the button that fixes it. The toast and the error panel both read it.
import { shallowRef } from 'vue'

export interface ErrorAction {
  label: string
  run: () => void
}

/** Set while the "name and email" form is wanted; `retry` repeats the failed op once it is saved. */
export const identityRequest = shallowRef<{ retry?: () => void } | null>(null)

/** `retry` is read when the button is pressed, because a failed op gets its retry after it fails. */
export function errorAction(code: string, retry?: () => void): ErrorAction | undefined {
  switch (code) {
    case 'author_missing':
      return { label: 'Set name and email', run: () => (identityRequest.value = { retry }) }
    case 'no_upstream':
      return { label: 'Publish branch', run: () => void import('@/stores/sync').then((m) => m.useSyncStore().publish()) }
    case 'port_in_use':
    case 'port_taken':
      return { label: 'Change port…', run: () => void import('@/stores/server').then((m) => { const st = m.useServerStore(); st.askPort(st.startFailedId) }) }
    case 'remote_missing':
      return { label: 'Add remote', run: () => void import('@/router').then((m) => m.router.push('/branches/sync')) }
  }
}
