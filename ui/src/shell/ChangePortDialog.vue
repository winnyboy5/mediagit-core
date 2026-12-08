<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { baseName } from '@/lib/persist'
import Button from '@/components/Button.vue'
import Dialog from '@/components/Dialog.vue'
import TextField from '@/components/TextField.vue'
import { useToast } from '@/components/useToast'
import { useRepoStore } from '@/stores/repo'
import { useServerStore } from '@/stores/server'
import { useSyncStore } from '@/stores/sync'

// "Change port…": for a server that would not start because its port is busy. After a change the app
// offers to point the repos that used the old address at the new one (the person confirms the list).
const server = useServerStore()
const toast = useToast()
const repo = useRepoStore()
const sync = useSyncStore()
const port = ref('')
const found = ref<{ repos: string[]; from: string; to: string } | null>(null)
const target = computed(() => server.servers?.find((s) => s.id === server.portFor))
const open = computed({
  get: () => !!server.portFor,
  set: (v) => !v && server.askPort(null),
})
const n = computed(() => Number(port.value))
const portError = computed(() => (port.value && !(Number.isInteger(n.value) && n.value >= 1024 && n.value <= 65535) ? 'Use a number from 1024 to 65535' : undefined))
const ok = computed(() => !!port.value && !portError.value && !server.busy)

watch(open, (o) => {
  if (!o) return
  found.value = null
  server.actionError = null
  port.value = String(target.value?.port ?? '')
})

async function change() {
  if (!ok.value || !server.portFor) return
  const r = await server.changePort(server.portFor, n.value)
  if (!r.ok) return
  if (r.repos.length) found.value = { repos: r.repos, from: r.from, to: r.to }
  else open.value = false
}
async function update() {
  if (!found.value) return
  const f = found.value
  const done = await server.retarget(f.repos, f.from, f.to)
  // The open repo's remote list and the old "port is used" banner are stale now.
  sync.actionError = null
  if (repo.path && f.repos.includes(repo.path)) await sync.refresh()
  toast.push({ kind: 'success', title: `Updated ${done} ${done === 1 ? 'address' : 'addresses'}` })
  open.value = false
}
</script>

<template>
  <Dialog v-model:open="open" :title="`Change port${target ? ` of ${target.name}` : ''}`" description="The server uses this port on this computer. It must be stopped, and no other program may use the port.">
    <form v-if="!found" id="port-form" class="form" autocomplete="off" @submit.prevent="change">
      <TextField v-model="port" label="Port" inputmode="numeric" :error="portError" mono />
      <p v-if="server.actionError" class="err" role="alert">{{ server.actionError.message }}</p>
    </form>
    <div v-else class="form" data-testid="port-repos">
      <p>These repositories use the old address. Point them at the new one?</p>
      <ul class="list">
        <li v-for="p in found.repos" :key="p">
          <strong>{{ baseName(p) }}</strong> <span class="mono muted">{{ p }}</span>
        </li>
      </ul>
    </div>
    <template #footer>
      <template v-if="!found">
        <Button @click="open = false">Cancel</Button>
        <Button type="submit" form="port-form" variant="primary" :loading="server.busy" :disabled="!ok">Change port</Button>
      </template>
      <template v-else>
        <Button @click="open = false">Not now</Button>
        <Button variant="primary" @click="update">Update {{ found.repos.length }} {{ found.repos.length === 1 ? 'repository' : 'repositories' }}</Button>
      </template>
    </template>
  </Dialog>
</template>

<style scoped>
.form {
  display: grid;
  gap: var(--space-3);
}
.form p {
  margin: 0;
}
.err {
  color: var(--danger);
}
.list {
  display: grid;
  gap: var(--space-2);
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-wrap: anywhere;
}
.muted {
  color: var(--text-muted);
  font-size: var(--fs-sm);
}
</style>
