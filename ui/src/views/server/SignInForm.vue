<script setup lang="ts">
import { computed, ref } from 'vue'
import Button from '@/components/Button.vue'
import TextField from '@/components/TextField.vue'

// The one sign-in form: the Server screen's dialog and the server picker both use it.
// The password is handed over and the field emptied before anything else happens.
const props = defineProps<{
  /** Signs in; true = signed in. */
  login: (username: string, password: string) => Promise<boolean>
  busy?: boolean
  error?: string | null
  /** Show its own button (the dialog has one in its footer). */
  inline?: boolean
  id?: string
}>()
const emit = defineEmits<{ done: [] }>()
const username = ref('')
const password = ref('')
const ok = computed(() => !!username.value && !!password.value && !props.busy)

async function submit() {
  if (!ok.value) return
  const pw = password.value
  password.value = ''
  if (await props.login(username.value, pw)) emit('done')
}
function onEnter(e: KeyboardEvent) {
  if (!props.inline) return
  e.preventDefault()
  void submit()
}
defineExpose({ clear: () => (password.value = ''), ok })
</script>

<template>
  <!-- Inside another form (the server picker) this is not a form of its own: forms do not nest. -->
  <component :is="inline ? 'div' : 'form'" :id="id ?? 'server-login'" class="form" autocomplete="off" @submit.prevent="submit" @keydown.enter="onEnter">
    <TextField v-model="username" label="Username or email" />
    <TextField v-model="password" label="Password" type="password" />
    <p v-if="error" class="err" role="alert">{{ error }}</p>
    <div v-if="inline"><Button variant="primary" :disabled="!ok" :loading="busy" @click="submit">Sign in</Button></div>
  </component>
</template>

<style scoped>
.form {
  display: grid;
  gap: var(--space-3);
}
.err {
  margin: 0;
  color: var(--danger);
}
</style>
