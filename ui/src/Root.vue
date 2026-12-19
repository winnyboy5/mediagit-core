<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { RouterView, useRoute } from 'vue-router'
import { api, CONTRACT_VERSION, toApiError, type ApiError } from '@/api'
import ErrorState from '@/components/ErrorState.vue'
import App from './App.vue'

const route = useRoute()
const state = ref<'checking' | 'ok' | 'blocked'>('checking')
const blocker = ref<ApiError>({ code: '', message: '' })

async function check() {
  state.value = 'checking'
  try {
    const info = await api.engineInfo()
    if (info.contract !== CONTRACT_VERSION) {
      throw { code: 'contract_mismatch', message: `Engine speaks contract v${info.contract}, app expects v${CONTRACT_VERSION}.` }
    }
    state.value = 'ok'
  } catch (e) {
    const err = toApiError(e)
    blocker.value = err
    state.value = 'blocked'
  }
}
onMounted(check)
</script>

<template>
  <RouterView v-if="route.meta.bare" />
  <ErrorState v-else-if="state === 'blocked'" class="block" :code="blocker.code" :message="blocker.message" :details="blocker.details" @retry="check" />
  <p v-else-if="state === 'checking'" class="boot" role="status">Starting Takewhale…</p>
  <App v-else />
</template>

<style scoped>
.block,
.boot {
  display: grid;
  place-content: center;
  height: 100%;
  margin: 0;
  color: var(--text-muted);
}
</style>
