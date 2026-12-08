<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { FolderOpen } from 'lucide-vue-next'
import { toApiError, type StorageOpts } from '@/api'
import Button from '@/components/Button.vue'
import Checkbox from '@/components/Checkbox.vue'
import Dialog from '@/components/Dialog.vue'
import TextField from '@/components/TextField.vue'
import { passwordError, storageMissing, usernameError } from '@/lib/errorText'
import { pickFolder } from '@/shell/useOpenRepo'
import { useServerStore } from '@/stores/server'
import StorageFields from './StorageFields.vue'

const open = defineModel<boolean>('open', { default: false })
const server = useServerStore()

const name = ref('')
const folder = ref<string>()
const folderError = ref<string>()
const admin = ref('')
const email = ref('')
const pass = ref('')
const again = ref('')
const asDefault = ref(true)
const storage = ref<StorageOpts>({ kind: 'filesystem' })

const taken = (n: string) => !!server.servers?.some((s) => s.name.toLowerCase() === n.trim().toLowerCase())
const nameError = computed(() => {
  if (name.value.trim().length > 40) return 'Use 40 characters or fewer'
  return name.value && taken(name.value) ? 'Another server already has that name' : undefined
})
const mismatch = computed(() => (again.value && again.value !== pass.value ? 'The passwords do not match' : undefined))
const canSetUp = computed(
  () =>
    !!name.value.trim() &&
    !nameError.value &&
    !!admin.value &&
    !!email.value &&
    !!pass.value &&
    pass.value === again.value &&
    !usernameError(admin.value) &&
    !passwordError(pass.value) &&
    !storageMissing(storage.value) &&
    !server.busy,
)

/** First free "Local server", "Local server 2", ... */
function suggest() {
  for (let i = 1; ; i++) {
    const n = i === 1 ? 'Local server' : `Local server ${i}`
    if (!taken(n)) return n
  }
}
let made = false
watch(open, (o) => {
  // Opening starts clean; closing drops the secrets. Cancelling leaves no error banner behind,
  // but a start problem after a successful setup stays on the page.
  pass.value = again.value = ''
  storage.value = { kind: 'filesystem' }
  if (!o && !made) server.actionError = null
  if (o) {
    made = false
    name.value = suggest()
    folder.value = folderError.value = undefined
    admin.value = email.value = ''
    asDefault.value = !server.defaultServer
    server.actionError = null
  }
})

async function choose() {
  folderError.value = undefined
  try {
    const dir = await pickFolder('Choose the server folder')
    if (dir) folder.value = dir
  } catch (e) {
    folderError.value = toApiError(e).message
  }
}

async function setUp() {
  if (!canSetUp.value) return
  // The password is handed over and the fields emptied before anything else happens.
  const pw = pass.value
  const st = storage.value.kind === 'filesystem' ? undefined : { ...storage.value }
  pass.value = again.value = ''
  storage.value = { kind: 'filesystem' }
  if (await server.setUp(name.value.trim(), folder.value, admin.value, email.value, pw, st, asDefault.value)) {
    made = true
    open.value = false
  }
}
</script>

<template>
  <Dialog v-model:open="open" title="New local server" description="Make a private server on this computer and its first admin account. Only this computer can reach it until you say otherwise.">
    <form id="setup-form" class="form" autocomplete="off" @submit.prevent="setUp">
      <TextField v-model="name" label="Name" hint="How it shows in the server list." :error="nameError" />

      <div class="folder" data-testid="new-folder">
        <p class="label">Server folder</p>
        <p class="path" data-testid="new-folder-path"><span v-if="folder" class="mono">{{ folder }}</span><template v-else>A new folder in the app’s data (default)</template></p>
        <div class="btns">
          <Button size="sm" @click="choose"><FolderOpen :size="14" aria-hidden="true" /> Choose folder…</Button>
          <Button v-if="folder" size="sm" @click="folder = undefined">Use default</Button>
        </div>
        <p v-if="folderError" class="err" role="alert">{{ folderError }}</p>
        <p v-else class="note">Pick an empty folder, or leave the default. It cannot be inside a repository.</p>
      </div>

      <TextField v-model="admin" label="Admin username" :error="usernameError(admin)" />
      <TextField v-model="email" label="Admin email" type="email" />
      <TextField v-model="pass" label="Password" type="password" hint="At least 8 characters." :error="passwordError(pass)" />
      <TextField v-model="again" label="Repeat password" type="password" :error="mismatch" />
      <StorageFields v-model="storage" />
      <Checkbox v-model="asDefault" label="Use as default server" />
      <p v-if="server.actionError" class="err" role="alert">{{ server.actionError.message }}</p>
    </form>
    <template #footer>
      <Button @click="open = false">Cancel</Button>
      <Button type="submit" form="setup-form" variant="primary" :loading="server.busy" :disabled="!canSetUp">Set up and start</Button>
    </template>
  </Dialog>
</template>

<style scoped>
.form {
  display: grid;
  gap: var(--space-3);
}
.folder {
  display: grid;
  gap: var(--space-2);
  justify-items: start;
}
.label {
  margin: 0;
  font-weight: 600;
}
.path {
  margin: 0;
  font-size: var(--fs-sm);
  overflow-wrap: anywhere;
}
.btns {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
}
.note {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-sm);
}
.err {
  margin: 0;
  color: var(--danger);
}
</style>
