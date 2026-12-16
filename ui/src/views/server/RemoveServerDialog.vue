<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Square, TriangleAlert } from 'lucide-vue-next'
import type { ApiError, LocalServerInfo, LocalServerRemoved } from '@/api'
import Button from '@/components/Button.vue'
import Dialog from '@/components/Dialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import SkeletonRows from '@/components/SkeletonRows.vue'
import TextField from '@/components/TextField.vue'
import { useToast } from '@/components/useToast'
import { formatBytes } from '@/components/format'
import { baseName } from '@/lib/persist'
import { useServerStore } from '@/stores/server'

/** Remove the selected local server: off the list (files kept), or off the list and its data deleted. */
const open = defineModel<boolean>('open', { default: false })
const server = useServerStore()
const toast = useToast()

const STORAGE: Record<string, string> = { filesystem: 'Local disk', s3: 'Amazon S3 or MinIO', gcs: 'Google Cloud', azure: 'Azure Blob', unknown: 'Unknown' }

// What the dialog is about, captured on open: the list changes under it once the server is gone.
const subject = ref({ id: '', name: '', folder: '' })
const info = ref<LocalServerInfo | null>(null)
const infoError = ref<ApiError | null>(null)
const using = ref<string[]>([])
const loading = ref(false)
const typed = ref('')
const done = ref<LocalServerRemoved | null>(null)

const state = computed(() => server.local?.state)
const running = computed(() => state.value === 'running')
const elsewhere = computed(() => state.value === 'elsewhere')
const blocked = computed(() => running.value || elsewhere.value)
const cloud = computed(() => !!info.value && !['filesystem', 'unknown'].includes(info.value.storage))
const storageLabel = computed(() => (info.value ? (STORAGE[info.value.storage] ?? info.value.storage) : ''))

async function load() {
  const s = server.local
  if (!s) return
  loading.value = true
  info.value = infoError.value = null
  using.value = []
  const [r, repos] = await Promise.all([server.localInfo(s.id), server.reposUsing(server.target.url)])
  info.value = r.info
  infoError.value = r.error
  using.value = repos
  loading.value = false
}

watch(open, (o) => {
  // A refusal shown in the dialog must not linger as a banner once it is closed.
  if (!o) {
    server.actionError = null
    return
  }
  const s = server.local
  subject.value = { id: s?.id ?? '', name: s?.name ?? '', folder: s?.data_dir ?? '' }
  typed.value = ''
  done.value = null
  server.actionError = null
  void load()
})

async function remove(deleteData: boolean) {
  if (blocked.value || server.busy) return
  if (deleteData && typed.value !== subject.value.name) return
  const name = subject.value.name
  const r = await server.remove(deleteData, deleteData ? typed.value : '')
  if (!r) return
  if (r.kept.length || r.outside.length) {
    done.value = r
    return
  }
  toast.push({ kind: 'success', title: deleteData ? `Removed ${name} and deleted its data` : `Removed ${name} from the list` })
  open.value = false
}
</script>

<template>
  <Dialog v-model:open="open" initial-focus="[data-initial-focus]" :title="done ? `${subject.name} is removed` : `Remove ${subject.name}?`" :description="done ? undefined : 'Choose what happens to its files. Nothing changes until you press one of the buttons.'">
    <div v-if="done" class="stack" data-testid="remove-done">
      <p v-if="done.kept.length">
        The server folder was kept, because it holds files Takewhale did not make. Delete them yourself if you no longer need them.
      </p>
      <p v-if="done.kept.length" class="mono path">{{ subject.folder }}</p>
      <ul v-if="done.kept.length" class="plain mono" aria-label="Files left in the folder">
        <li v-for="k in done.kept" :key="k">{{ k }}</li>
      </ul>
      <template v-if="done.outside.length">
        <p>Data outside the server folder was not deleted:</p>
        <ul class="plain mono" aria-label="Data kept outside the folder">
          <li v-for="o in done.outside" :key="o">{{ o }}</li>
        </ul>
      </template>
    </div>

    <div v-else class="stack">
      <SkeletonRows v-if="loading" :count="3" />
      <ErrorState v-else-if="infoError" :code="infoError.code" :message="infoError.message" :details="infoError.details" @retry="load()" />
      <dl v-else-if="info" class="kv" data-testid="remove-info">
        <dt>Folder</dt>
        <dd class="mono">{{ info.folder }}</dd>
        <dt>Storage</dt>
        <dd>{{ storageLabel }}</dd>
        <dt>Repositories</dt>
        <dd>{{ info.repo_count }}</dd>
        <dt>Size on this computer</dt>
        <dd>{{ formatBytes(info.size_bytes) }}</dd>
      </dl>

      <div v-if="running" class="note" role="status" data-testid="remove-running">
        <TriangleAlert :size="18" aria-hidden="true" />
        <span>This server is running. Stop it first, so nobody loses work in the middle of a push.</span>
        <Button size="sm" :loading="server.busy" @click="server.stop()"><Square :size="14" aria-hidden="true" /> Stop server</Button>
      </div>
      <div v-else-if="elsewhere" class="note" role="status" data-testid="remove-elsewhere">
        <TriangleAlert :size="18" aria-hidden="true" />
        <span>This server was started outside this app, so the app cannot stop it. Stop it where you started it, then come back.</span>
      </div>

      <p v-if="using.length" class="warn" data-testid="remove-using">
        Open repositories that send to this server: <strong>{{ using.map(baseName).join(', ') }}</strong>. Their files stay. They cannot push or pull until you point them at another server.
      </p>
      <div v-if="info?.outside.length" class="warn" data-testid="remove-outside">
        <p>This server keeps data outside its folder. Neither choice deletes it:</p>
        <ul class="plain mono"><li v-for="o in info.outside" :key="o">{{ o }}</li></ul>
      </div>

      <p v-if="server.actionError" class="err" role="alert">{{ server.actionError.message }}</p>

      <p id="rm-list-hint" class="hint">“Remove from list” keeps every file. Add the folder back any time with Add server folder.</p>

      <section class="danger" aria-labelledby="rm-del-h">
        <h3 id="rm-del-h">Remove and delete its data</h3>
        <p v-if="info && info.storage === 'filesystem'" data-testid="remove-loss">
          Deletes its {{ info.repo_count }} {{ info.repo_count === 1 ? 'repository' : 'repositories' }} ({{ formatBytes(info.size_bytes) }}), plus the settings, accounts, API keys and log in the server folder. This cannot be undone.
        </p>
        <p v-else data-testid="remove-loss">Deletes the settings, accounts, API keys and log in the server folder. This cannot be undone.</p>
        <p v-if="cloud" data-testid="remove-cloud">The data in your {{ storageLabel }} bucket is not touched. Remove it there if you want the space back.</p>
        <form id="remove-form" class="form" autocomplete="off" @submit.prevent="remove(true)">
          <TextField v-model="typed" :label="`Type ${subject.name} to confirm`" />
          <Button type="submit" variant="danger" :loading="server.busy" :disabled="blocked || typed !== subject.name">Remove and delete its data</Button>
        </form>
      </section>
    </div>

    <template #footer>
      <template v-if="done"><Button variant="primary" @click="open = false">Done</Button></template>
      <template v-else>
        <Button data-initial-focus @click="open = false">Cancel</Button>
        <Button variant="primary" :loading="server.busy" :disabled="blocked" aria-describedby="rm-list-hint" @click="remove(false)">Remove from list</Button>
      </template>
    </template>
  </Dialog>
</template>

<style scoped>
.stack {
  display: grid;
  gap: var(--space-3);
}
.stack p {
  margin: 0;
}
.kv {
  display: grid;
  grid-template-columns: max-content 1fr;
  gap: var(--space-2) var(--space-5);
  margin: 0;
  font-size: var(--fs-sm);
}
.kv dt {
  color: var(--text-muted);
}
.kv dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.note {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-2) var(--space-4);
  border: 1px solid var(--modified);
  border-radius: var(--radius-control);
  background: var(--modified-soft);
}
.note span {
  flex: 1;
}
.warn {
  color: var(--text);
}
.plain {
  margin: 0;
  padding-left: var(--space-5);
  font-size: var(--fs-sm);
  overflow-wrap: anywhere;
}
.path {
  font-size: var(--fs-sm);
  overflow-wrap: anywhere;
}
.hint {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-sm);
}
.danger {
  display: grid;
  gap: var(--space-2);
  margin-top: var(--space-3);
  padding-top: var(--space-4);
  border-top: 1px solid var(--border);
}
.danger h3 {
  margin: 0;
  font-size: var(--fs-md);
  color: var(--danger);
}
.form {
  display: grid;
  gap: var(--space-3);
  justify-items: start;
}
.form :deep(.field) {
  width: 100%;
}
.err {
  color: var(--danger);
}
</style>
