<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Button from '@/components/Button.vue'
import Checkbox from '@/components/Checkbox.vue'
import Dialog from '@/components/Dialog.vue'
import { useServerStore } from '@/stores/server'

// "Studio is stopped. Start it and send?" before a transfer on a stopped local server.
const server = useServerStore()
const remember = ref(false)
const open = computed({
  get: () => !!server.startPrompt,
  // Closing it any other way (Escape) is Cancel.
  set: (v) => !v && server.startPrompt && server.answerStart(false, false),
})
const VERB = { send: 'send', get: 'get the latest', fetch: 'fetch' } as const
const ASK = computed(() => (server.startPrompt ? `Start it and ${VERB[server.startPrompt.verb]}?` : ''))
const GO = { send: 'Start and send', get: 'Start and get latest', fetch: 'Start and fetch' } as const
watch(open, (o) => o && (remember.value = false))
</script>

<template>
  <Dialog v-model:open="open" initial-focus="[data-start-go]" :title="`${server.startPrompt?.name ?? 'The server'} is stopped`" :description="ASK">
    <Checkbox v-model="remember" label="Start local servers without asking" />
    <p class="note">You can change this in Settings.</p>
    <template #footer>
      <Button @click="server.answerStart(false, false)">Cancel</Button>
      <Button variant="primary" data-start-go @click="server.answerStart(true, remember)">{{ GO[server.startPrompt?.verb ?? 'send'] }}</Button>
    </template>
  </Dialog>
</template>

<style scoped>
.note {
  margin: var(--space-2) 0 0;
  color: var(--text-muted);
  font-size: var(--fs-sm);
}
</style>
