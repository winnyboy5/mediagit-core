<script setup lang="ts">
// Asks for the name and email every version records. Opened by the "Set name and email" button; mounted once in the shell.
import { computed, ref, watch } from 'vue'
import Button from '@/components/Button.vue'
import Dialog from '@/components/Dialog.vue'
import TextField from '@/components/TextField.vue'
import { identityRequest } from '@/lib/errorActions'
import { useRepoSettingsStore } from '@/stores/settings'

const rs = useRepoSettingsStore()
const name = ref('')
const email = ref('')
const open = computed({
  get: () => !!identityRequest.value,
  set: (o: boolean) => {
    if (o) return
    identityRequest.value = null
    refocus(opener)
  },
})
// Focus goes back to what opened the form (or, after a retried save, to the field the person was typing in).
let opener: HTMLElement | null = null
watch(open, (o) => {
  if (o) {
    opener = document.activeElement as HTMLElement | null
    name.value = ''
    email.value = ''
  }
})
const refocus = (el: HTMLElement | null | undefined) => setTimeout(() => el?.isConnected && el.focus(), 50)
const emailError = computed(() => (email.value && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.value) ? 'Use an address like you@example.com' : undefined))
const canSave = computed(() => !!name.value.trim() && !!email.value && !emailError.value && !rs.busy)

async function save() {
  if (!canSave.value) return
  const retry = identityRequest.value?.retry
  if (!(await rs.setAuthor(name.value.trim(), email.value.trim()))) return
  identityRequest.value = null
  retry?.()
  refocus(retry ? document.querySelector<HTMLElement>('main textarea') ?? opener : opener)
}
</script>

<template>
  <Dialog v-model:open="open" title="Set your name and email" description="Every version records who saved it. This cannot be changed later.">
    <form id="identity-form" class="form" @submit.prevent="save">
      <TextField v-model="name" label="Name" placeholder="Your Name" />
      <TextField v-model="email" label="Email" placeholder="you@example.com" :error="emailError" />
    </form>
    <template #footer>
      <Button @click="open = false">Cancel</Button>
      <Button type="submit" form="identity-form" variant="primary" :disabled="!canSave" :loading="rs.busy">Save and continue</Button>
    </template>
  </Dialog>
</template>

<style scoped>
.form {
  display: grid;
  gap: var(--space-3);
}
</style>
