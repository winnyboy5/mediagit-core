<script setup lang="ts">
import { computed, ref } from 'vue'
import { api, toApiError, type ApiError } from '@/api'
import Button from '@/components/Button.vue'
import Checkbox from '@/components/Checkbox.vue'
import Dialog from '@/components/Dialog.vue'
import MoreOptions from '@/components/MoreOptions.vue'
import ServerPicker from '@/components/ServerPicker.vue'
import TextField from '@/components/TextField.vue'
import { refNameError } from '@/lib/inspect'
import { baseName } from '@/lib/persist'
import { markPendingPublish } from '@/lib/servers'
import { useToast } from '@/components/useToast'
import { pickFolder, useOpenRepo } from '@/shell/useOpenRepo'
import { useOpsStore } from '@/stores/ops'
import { useServerStore } from '@/stores/server'

// Pick a folder, ask for the first branch name, run init, open the result.
// Shared by the Welcome page and the repository switcher in the rail.
const emit = defineEmits<{ fail: [error: ApiError, retry: (() => void) | null] }>()
const ops = useOpsStore()
const server = useServerStore()
const { openPath } = useOpenRepo()
const toast = useToast()

const open = ref(false)
const dir = ref('')
const branch = ref('')
// Optional: after the first saved version the branch is published on this server.
const share = ref(false)
const shareUrl = ref('')
const shareCreates = ref(false)
const branchError = computed(() => (branch.value ? (refNameError(branch.value) ?? undefined) : undefined))

async function start() {
  let picked: string | null
  try {
    picked = await pickFolder('Choose a folder for the new repository')
  } catch (e) {
    emit('fail', toApiError(e), null)
    return
  }
  if (picked) {
    dir.value = picked
    branch.value = ''
    share.value = false
    shareUrl.value = ''
    open.value = true
  }
}

function createHere() {
  if (branchError.value) return
  open.value = false
  void initIn(dir.value, branch.value.trim() || undefined, share.value ? shareUrl.value : '', shareCreates.value)
}

async function initIn(target: string, first?: string, address = '', create = false) {
  try {
    await ops.track({ kind: 'init', bannered: true, label: `Create repository ${baseName(target)}` }, () => api.init(target, first), () => target)
  } catch (e) {
    const err = toApiError(e)
    // A folder that is already a repository: open it, as the person meant (Retry can never work).
    if (/already initialized/i.test(`${err.message}
${err.details ?? ''}`)) {
      toast.push({ kind: 'info', title: 'This folder was already a repository. Opened it.' })
      const failed = await openPath(target)
      if (failed) emit('fail', failed, () => void openPath(target))
      return
    }
    emit('fail', err, () => void initIn(target, first, address, create))
    return
  }
  if (address) {
    try {
      await server.withNewRepo(address, create, () => api.remoteAdd(target, 'origin', address), () => api.remoteRemove(target, 'origin'))
      markPendingPublish(target)
    } catch (e) {
      toast.push({ kind: 'warning', title: 'The repository was created, but the server was not added.', description: `${toApiError(e).message} Add it later from Sync.` })
    }
  }
  const err = await openPath(target)
  if (err) emit('fail', err, () => void openPath(target))
}

defineExpose({ start })
</script>

<template>
  <Dialog v-model:open="open" title="Create repository" description="Start tracking this folder with Takewhale.">
    <form id="init-form" class="initform" @submit.prevent="createHere">
      <p class="mono initdir">{{ dir }}</p>
      <Checkbox v-model="share" label="Share on a server" />
      <ServerPicker v-if="share" v-model="shareUrl" v-model:creates="shareCreates" :default-name="baseName(dir)" />
      <MoreOptions data-testid="init-more">
        <TextField v-model="branch" label="First branch name" hint="Leave empty for main." flag="--initial-branch" placeholder="main" :error="branchError" mono />
      </MoreOptions>
    </form>
    <template #footer>
      <Button @click="open = false">Cancel</Button>
      <Button type="submit" form="init-form" variant="primary" :disabled="!!branchError || (share && !shareUrl)">Create</Button>
    </template>
  </Dialog>
</template>

<style scoped>
.initform {
  display: grid;
  gap: var(--space-3);
}
.initdir {
  margin: 0;
  overflow-wrap: anywhere;
  color: var(--text-muted);
}
</style>
