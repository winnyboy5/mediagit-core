<script setup lang="ts">
// Pick a server, then one of its repositories or a new name. The result is the repository's address,
// or '' while it is not complete. "Type an address" keeps the old way open.
import { computed, onMounted, ref, watch } from 'vue'
import Button from '@/components/Button.vue'
import Select from '@/components/Select.vue'
import TextField from '@/components/TextField.vue'
import { newRepoCheck, originOf, repoNameOf } from '@/lib/servers'
import { localTarget, useServerStore } from '@/stores/server'
import SignInForm from '@/views/server/SignInForm.vue'

const address = defineModel<string>({ default: '' })
const props = defineProps<{
  /** Suggested name for a new repository (the folder's name). */
  defaultName?: string
  /** Say what a typed address must look like. */
  typedError?: string
  /** Label of the address box (Clone says "Repository URL"). */
  typedLabel?: string
}>()

const server = useServerStore()
const TYPE = '__type__'
const NEW_REPO = '__new__'

const options = computed(() => [...server.pickable.map((t) => ({ value: t.id, label: t.label })), { value: TYPE, label: 'Type an address…' }])
const chosen = ref<string>(TYPE)
const typed = ref('')
/** Set by a user pick or keystroke, never by the default assignment in onMounted. */
const touched = ref(false)
const picked = computed(() => server.pickable.find((t) => t.id === chosen.value) ?? null)
const local = computed(() => server.servers?.find((s) => localTarget(s.id) === chosen.value) ?? null)
const stopped = computed(() => !!local.value && local.value.state !== 'running' && local.value.state !== 'elsewhere')
/** Where the server answers, known while a local one is stopped too. */
const origin = computed(() => picked.value?.url ?? null)

type Listing = { state: 'idle' | 'loading' | 'signin' | 'error' } | { state: 'ok'; names: string[] }
const listing = ref<Listing>({ state: 'idle' })
const listError = ref<string | null>(null)
const repoPick = ref<string>(NEW_REPO)
const newName = ref('')
const signInError = ref<string | null>(null)
const signingIn = ref(false)
const startError = ref<string | null>(null)

const names = computed(() => (listing.value.state === 'ok' ? listing.value.names : []))
const repoOptions = computed(() => [...names.value.map((n) => ({ value: n, label: n })), { value: NEW_REPO, label: 'A new repository…' }])
const typingName = computed(() => listing.value.state !== 'ok' || repoPick.value === NEW_REPO || !names.value.length)
const check = computed(() => newRepoCheck(newName.value, names.value))

async function load() {
  startError.value = null
  listError.value = null
  const o = origin.value
  if (!picked.value || !o || stopped.value) {
    listing.value = { state: 'idle' }
    return
  }
  const mine = chosen.value
  listing.value = { state: 'loading' }
  const r = await server.reposOn(o)
  if (mine !== chosen.value) return
  if (r.state === 'error') listError.value = r.error.message
  listing.value = r.state === 'ok' ? { state: 'ok', names: r.names } : r.state === 'signin' ? { state: 'signin' } : { state: 'error' }
  repoPick.value = r.state === 'ok' && seeded && r.names.includes(seeded) ? seeded : NEW_REPO
}

async function startIt() {
  const s = local.value
  if (!s) return
  const r = await server.startLocal(s)
  if (!r.ok) startError.value = r.error?.message ?? 'The server did not start.'
  else void load()
}

async function signIn(user: string, pw: string) {
  signInError.value = null
  signingIn.value = true
  const err = await server.loginTo(origin.value!, user, pw)
  signingIn.value = false
  if (err) {
    signInError.value = err.message
    return false
  }
  void load()
  return true
}

// What the dialog gets: a complete address, or ''.
const out = computed(() => {
  if (chosen.value === TYPE) return typed.value.trim()
  const o = origin.value
  if (!o) return ''
  const name = typingName.value ? (check.value.error ? '' : newName.value.trim()) : repoPick.value
  return name ? `${o}/${name}` : ''
})
watch(out, (v) => (address.value = v))
// True only for "A new repository…" on a server that listed its repos: the one choice that makes a repo there.
const creates = defineModel<boolean>('creates', { default: false })
watch(
  () => !!out.value && chosen.value !== TYPE && listing.value.state === 'ok' && typingName.value && !check.value.joins,
  (v) => (creates.value = v),
  { immediate: true },
)

// The repository an existing address already names (Change address), once, for the server it is on.
let seed: string | null = null
let seeded: string | null = null
watch(chosen, () => {
  newName.value = seed ?? props.defaultName ?? ''
  seeded = seed
  seed = null
  void load()
})
watch(
  () => props.defaultName,
  (n) => !newName.value && (newName.value = n ?? ''),
)

onMounted(async () => {
  if (!server.listed) await server.refreshLocal()
  if (touched.value) return // the user already chose or typed while the list loaded
  const o = originOf(address.value)
  const keep = o ? server.pickable.find((t) => t.url === o) : undefined
  if (keep) seed = repoNameOf(address.value)
  chosen.value = keep ? keep.id : (server.defaultTarget?.id ?? server.pickable[0]?.id ?? TYPE)
  if (chosen.value === TYPE) typed.value = address.value
})
</script>

<template>
  <div class="picker" data-testid="server-picker">
    <!-- Opening the menu counts as a choice: picking the option that is already shown emits nothing. -->
    <div @pointerdown.capture="touched = true" @keydown.capture="touched = true">
      <Select :model-value="chosen" @update:model-value="(v?: string) => ((touched = true), (chosen = v!))" label="Server" :options="options" data-testid="picker-server" />
    </div>

    <template v-if="chosen === TYPE">
      <TextField :model-value="typed" @update:model-value="(v: string) => ((touched = true), (typed = v))" :label="typedLabel ?? 'Address'" placeholder="https://takewhale.studio.example/hero-film" :error="typedError" mono />
    </template>

    <template v-else>
      <div v-if="stopped" class="stack" data-testid="picker-stopped">
        <p class="note">{{ local?.name }} is stopped. Start it to see its repositories, or type a name.</p>
        <div><Button :loading="server.starting" @click="startIt">Start {{ local?.name }}</Button></div>
        <p v-if="startError" class="err" role="alert">{{ startError }}</p>
      </div>

      <p v-else-if="listing.state === 'loading'" class="note" role="status">Loading repositories…</p>

      <div v-else-if="listing.state === 'signin'" class="stack" data-testid="picker-signin">
        <p class="note">Sign in to list repos on {{ picked?.label }}, or type a name.</p>
        <SignInForm inline :login="signIn" :busy="signingIn" :error="signInError" id="picker-login" />
      </div>

      <p v-else-if="listing.state === 'error'" class="err" role="alert">{{ listError }} You can still type a name.</p>

      <Select v-else-if="names.length" v-model="repoPick" label="Repository" :options="repoOptions" data-testid="picker-repo" />

      <template v-if="typingName">
        <TextField v-model="newName" :label="names.length ? 'New repository name' : 'Repository name'" placeholder="hero-film" :error="check.error" mono data-testid="picker-new" />
        <p class="note" aria-live="polite" data-testid="picker-joins">{{ check.joins ? 'A repo with this name exists; your work joins it.' : '' }}</p>
      </template>
    </template>
  </div>
</template>

<style scoped>
.picker,
.stack {
  display: grid;
  gap: var(--space-3);
}
.note,
.err {
  margin: 0;
  font-size: var(--fs-sm);
}
.note {
  color: var(--text-muted);
}
.err {
  color: var(--danger);
}
</style>
