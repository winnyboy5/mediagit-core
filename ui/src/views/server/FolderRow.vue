<script setup lang="ts">
import { computed } from 'vue'
import { useServerStore } from '@/stores/server'

const server = useServerStore()
const path = computed(() => server.local?.data_dir ?? '')
</script>

<template>
  <div class="folder" data-testid="folder-row">
    <p class="label">Server folder</p>
    <p class="mono path" data-testid="folder-path">{{ path }}</p>
    <p class="note">To use another folder, remove this server from the list and add the folder with Add server folder.</p>
  </div>
</template>

<style scoped>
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
.note {
  margin: 0;
  color: var(--text-muted);
  font-size: var(--fs-sm);
}
</style>
