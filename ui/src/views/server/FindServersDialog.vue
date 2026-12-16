<script setup lang="ts">
import { computed, watch } from 'vue'
import { RefreshCw } from 'lucide-vue-next'
import Button from '@/components/Button.vue'
import Dialog from '@/components/Dialog.vue'
import SkeletonRows from '@/components/SkeletonRows.vue'
import { plainError } from '@/lib/errorText'
import { useServerStore } from '@/stores/server'

/** Servers answering on this computer that the app does not list yet. */
const open = defineModel<boolean>('open', { default: false })
const server = useServerStore()

watch(open, (o) => o && void server.discover())

// One already added (by address or by folder) is not offered again.
const shown = computed(() => (server.found ?? []).filter((f) => !server.targets.some((t) => t.url === f.url)))
const failed = computed(() => (server.findError ? plainError(server.findError.code, server.findError.message).text : ''))
</script>

<template>
  <Dialog v-model:open="open" title="Servers on this computer" description="Takewhale servers already running here that are not in your list. Adding one lets you manage it by its address.">
    <div class="body" data-testid="found">
      <SkeletonRows v-if="server.finding" :count="2" />
      <p v-else-if="failed" class="err" role="alert">{{ failed }}</p>
      <ul v-else-if="shown.length" class="list">
        <li v-for="f in shown" :key="f.url">
          <div>
            <span class="mono">{{ f.url }}</span>
            <span v-if="f.version" class="muted"> · version {{ f.version }}</span>
          </div>
          <Button size="sm" :aria-label="`Add ${f.url}`" @click="server.addServer(f.url)">Add</Button>
        </li>
      </ul>
      <p v-else class="muted" data-testid="found-none">
        No other server found. Only servers on ports 3000 to 3099 and 8080 to 8099 are checked, and ones you already have are left out. If it runs on another computer, add it by its address.
      </p>
    </div>
    <template #footer>
      <Button :disabled="server.finding" @click="server.discover()"><RefreshCw :size="14" aria-hidden="true" /> Search again</Button>
      <Button variant="primary" @click="open = false">Done</Button>
    </template>
  </Dialog>
</template>

<style scoped>
.body {
  min-height: 72px;
}
.list {
  display: grid;
  gap: var(--space-2);
  margin: 0;
  padding: 0;
  list-style: none;
}
.list li {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: var(--surface);
}
.muted {
  margin: 0;
  color: var(--text-muted);
}
span.muted {
  font-size: var(--fs-sm);
}
.err {
  margin: 0;
  color: var(--danger);
}
</style>
