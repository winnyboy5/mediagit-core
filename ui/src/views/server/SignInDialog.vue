<script setup lang="ts">
import { ref, watch } from 'vue'
import Button from '@/components/Button.vue'
import Dialog from '@/components/Dialog.vue'
import { useServerStore } from '@/stores/server'
import SignInForm from './SignInForm.vue'

const open = defineModel<boolean>('open', { default: false })
const server = useServerStore()
const form = ref<InstanceType<typeof SignInForm> | null>(null)
watch(open, (o) => !o && form.value?.clear())
</script>

<template>
  <Dialog v-model:open="open" title="Sign in" :description="`Sign in to ${server.target.label}.`">
    <SignInForm ref="form" :login="server.login" :busy="server.busy" :error="server.actionError?.message" @done="open = false" />
    <template #footer>
      <Button @click="open = false">Cancel</Button>
      <Button type="submit" form="server-login" variant="primary" :disabled="!form?.ok">Sign in</Button>
    </template>
  </Dialog>
</template>
