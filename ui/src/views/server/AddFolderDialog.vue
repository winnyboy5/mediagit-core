<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Button from '@/components/Button.vue'
import Checkbox from '@/components/Checkbox.vue'
import Dialog from '@/components/Dialog.vue'
import TextField from '@/components/TextField.vue'
import { baseName } from '@/lib/persist'
import { useServerStore } from '@/stores/server'

/** List a folder that already holds a server (one made with the command line). */
const open = defineModel<boolean>('open', { default: false })
const props = defineProps<{ folder: string }>()
const server = useServerStore()
const name = ref('')
const asDefault = ref(true)

const nameError = computed(() => {
  if (name.value.trim().length > 40) return 'Use 40 characters or fewer'
  const n = name.value.trim().toLowerCase()
  return n && server.servers?.some((s) => s.name.toLowerCase() === n) ? 'Another server already has that name' : undefined
})

watch(open, (o) => {
  if (!o) {
    server.actionError = null // cancelling leaves no error banner behind
    return
  }
  name.value = baseName(props.folder).slice(0, 40)
  asDefault.value = !server.defaultServer
  server.actionError = null
})

async function add() {
  if (!name.value.trim() || nameError.value || server.busy) return
  if (await server.adopt(props.folder, name.value.trim(), asDefault.value)) open.value = false
}
</script>

<template>
  <Dialog v-model:open="open" title="Add server folder" description="This folder already holds a Takewhale server. The app will list it, so you can start, stop and manage it here. Your files are not changed; the app adds its own settings file.">
    <form id="adopt-form" class="form" autocomplete="off" @submit.prevent="add">
      <p class="path mono" data-testid="adopt-folder">{{ folder }}</p>
      <TextField v-model="name" label="Name" hint="How it shows in the server list." :error="nameError" />
      <Checkbox v-model="asDefault" label="Use as default server" />
      <p v-if="server.actionError" class="err" role="alert">{{ server.actionError.message }}</p>
    </form>
    <template #footer>
      <Button @click="open = false">Cancel</Button>
      <Button type="submit" form="adopt-form" variant="primary" :loading="server.busy" :disabled="!name.trim() || !!nameError">Add server</Button>
    </template>
  </Dialog>
</template>

<style scoped>
.form {
  display: grid;
  gap: var(--space-3);
}
.path {
  margin: 0;
  font-size: var(--fs-sm);
  overflow-wrap: anywhere;
}
.err {
  margin: 0;
  color: var(--danger);
}
</style>
