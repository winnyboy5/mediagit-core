<script setup lang="ts">
// Which server this repository sends to and gets from, with whether it answers. Click opens Sync.
import { computed, onScopeDispose, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import Button from '@/components/Button.vue'
import { useServerStore } from '@/stores/server'
import { useSyncStore } from '@/stores/sync'

const server = useServerStore()
const sync = useSyncStore()
const router = useRouter()

// Repo open (the remote list arrives), another remote picked: look at the server again.
watch(() => sync.sendUrl, (u) => void server.refreshFor(u), { immediate: true })

const st = computed(() => server.stateOf(sync.sendUrl))
const WORD: Partial<Record<typeof st.value.state, string>> = { stopped: 'stopped', unreachable: 'unreachable', removed: 'removed' }
// The state is a word, not only a colour; it never shrinks, the name does.
const word = computed(() => WORD[st.value.state])
const text = computed(() => (word.value ? `${st.value.label} (${word.value})` : st.value.label))
const bad = computed(() => !!word.value)
const none = computed(() => st.value.state === 'none')
// Narrow headers: a chip with a state shows the state word alone ("Stopped"), so the section tabs keep
// their room; the name stays for screen readers and in the title.
const mq = typeof window !== 'undefined' && window.matchMedia ? window.matchMedia('(max-width: 1100px)') : null
const narrow = ref(!!mq?.matches)
const onMq = () => (narrow.value = !!mq?.matches)
mq?.addEventListener('change', onMq)
onScopeDispose(() => mq?.removeEventListener('change', onMq))
const stateText = computed(() => (!word.value ? '' : narrow.value ? word.value.charAt(0).toUpperCase() + word.value.slice(1) : `(${word.value})`))
const open = () => void router.push('/branches/sync')
const publish = () => void router.push({ path: '/branches/sync', query: { add: '1' } })
</script>

<template>
  <div v-if="sync.loaded" class="chipwrap" data-testid="server-chip">
    <template v-if="none">
      <span class="chip plain"><span class="none">No server</span></span>
      <Button size="sm" title="This repository has no server yet. Publish it to one." @click="publish">Publish…</Button>
    </template>
    <button v-else type="button" class="chip" :class="{ bad, wordonly: narrow && word }" :title="`${text}. Open Sync to pick another server.`" :aria-label="st.state === 'running' ? `${st.label} (running)` : undefined" @click="open">
      <span class="dot" :class="st.state" aria-hidden="true" />
      <span class="txt" :class="{ sr: narrow && word }">{{ st.label }}</span>{{ ' ' }}<span v-if="word" class="state">{{ stateText }}</span>
    </button>
  </div>
</template>

<style scoped>
.chipwrap {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  min-width: 0;
  /* A header item: gives way first when a transfer pill needs room, well before the section tabs. */
  flex: 0 20 auto;
}
.chip {
  min-width: 0;
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
  max-width: 22rem;
  height: var(--control-h-sm);
  padding: 0 var(--space-3);
  border: 1px solid var(--border);
  border-radius: var(--radius-control);
  background: var(--surface);
  color: var(--text);
  font: 500 var(--fs-sm) / 1 var(--font-sans);
}
button.chip {
  cursor: pointer;
}
button.chip:hover {
  border-color: var(--border-strong);
}
.chip.plain {
  white-space: nowrap;
  border-color: transparent;
  background: none;
  color: var(--text-muted);
}
.chip.bad {
  color: var(--danger);
}
.state {
  flex: none;
  white-space: nowrap;
}
/* Narrow headers: "No server" is dropped (the dot-less chip would only crowd Publish…, which carries a title). */
.txt.sr {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
}
@media (max-width: 1100px) {
  /* Only the state word shows: keep the chip's own padding around it. A name still shrinks. */
  button.chip.wordonly {
    min-width: max-content;
  }
  .none {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
}
.txt {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.dot {
  flex: none;
  width: 8px;
  height: 8px;
  border: 2px solid var(--text-muted);
  border-radius: 50%;
}
.dot.running {
  border-color: var(--success);
  background: var(--success);
}
.dot.stopped,
.dot.unreachable,
.dot.removed {
  border-color: var(--danger);
  background: var(--danger);
}
</style>
