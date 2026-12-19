<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ChevronDown, Plus } from 'lucide-vue-next'
import { toApiError } from '@/api'
import Button from '@/components/Button.vue'
import Checkbox from '@/components/Checkbox.vue'
import Dialog from '@/components/Dialog.vue'
import DropdownMenu from '@/components/DropdownMenu.vue'
import Select from '@/components/Select.vue'
import SideList from '@/components/SideList.vue'
import TextField from '@/components/TextField.vue'
import { plainError } from '@/lib/errorText'
import { pickFolder } from '@/shell/useOpenRepo'
import { LOCAL_SERVER_LIMIT, useServerStore } from '@/stores/server'
import AccessTab from './server/AccessTab.vue'
import AddFolderDialog from './server/AddFolderDialog.vue'
import FindServersDialog from './server/FindServersDialog.vue'
import KeysTab from './server/KeysTab.vue'
import NewServerDialog from './server/NewServerDialog.vue'
import OverviewTab from './server/OverviewTab.vue'
import PeopleTab from './server/PeopleTab.vue'
import ReposTab from './server/ReposTab.vue'

const server = useServerStore()
onMounted(() => void server.init())

const TABS = [
  { value: 'overview', label: 'Overview' },
  { value: 'people', label: 'People' },
  { value: 'access', label: 'Access' },
  { value: 'keys', label: 'API keys' },
  { value: 'repos', label: 'Repositories' },
]
// The page lives in the URL (/team/server/:sub) so it can be bookmarked and Alt-linked.
const route = useRoute()
const router = useRouter()
const tab = computed({
  get: () => TABS.find((t) => t.value === route.params.sub)?.value ?? 'overview',
  set: (v: string) => void router.push(`/team/server/${v}`),
})

const options = computed(() => server.targets.map((t) => ({ value: t.id, label: t.label })))
const selected = computed({
  get: () => server.selected,
  set: (v) => void server.select(v),
})

// Add a server ---------------------------------------------------------------------
const menu = computed(() => [
  {
    id: 'new',
    label: server.atLimit ? `New local server… (${server.servers?.length} of ${LOCAL_SERVER_LIMIT} in use)` : 'New local server…',
    disabled: server.atLimit,
  },
  { id: 'folder', label: 'Add server folder…' },
  { id: 'find', label: 'Find servers on this computer' },
  { id: 'address', label: 'Add by address…', separated: true },
])
const newOpen = ref(false)
const folderOpen = ref(false)
const folder = ref('')
const findOpen = ref(false)
const pickError = ref<string>()
async function onMenu(id: string) {
  if (id === 'new') newOpen.value = true
  else if (id === 'find') findOpen.value = true
  else if (id === 'address') addOpen.value = true
  else {
    try {
      const dir = await pickFolder('Choose a server folder')
      if (dir) {
        folder.value = dir
        folderOpen.value = true
      }
    } catch (e) {
      const err = toApiError(e)
      pickError.value = plainError(err.code, err.message).text
    }
  }
}

const portProblem = computed(() => !!server.local && ['port_in_use', 'port_taken'].includes(server.actionError?.code ?? ''))
const addOpen = ref(false)
const address = ref('')
const addError = ref<string>()
const addDefault = ref(true)
watch(addOpen, (o) => o && (addDefault.value = !server.defaultServer))
function add() {
  if (server.addServer(address.value, addDefault.value)) {
    addOpen.value = false
    address.value = ''
    addError.value = undefined
  } else addError.value = 'Use an http(s) address like https://takewhale.studio.example'
}
</script>

<template>
  <section class="srv" :aria-busy="server.busy || undefined">
    <header class="head">
      <div class="ttl">
        <h2 class="pt sr-only">Server</h2>
      </div>
      <div class="pick">
        <Select v-model="selected" label="Managing" :options="options" />
        <DropdownMenu :items="menu" @select="onMenu">
          <Button><Plus :size="14" aria-hidden="true" /> Add server… <ChevronDown :size="14" aria-hidden="true" /></Button>
        </DropdownMenu>
      </div>
    </header>

    <div v-if="server.actionError" class="banner" role="alert">
      <span>{{ server.actionError.message }}</span>
      <Button v-if="portProblem" size="sm" variant="secondary" @click="server.askPort(server.local!.id)">Change port…</Button>
      <Button size="sm" variant="ghost" @click="server.actionError = null">Dismiss</Button>
    </div>
    <div v-if="pickError" class="banner" role="alert">
      <span>{{ pickError }}</span>
      <Button size="sm" variant="ghost" @click="pickError = undefined">Dismiss</Button>
    </div>

    <SideList v-model="tab" label="Server pages" :items="TABS">
      <template #default="{ value }">
        <OverviewTab v-if="value === 'overview'" @new="newOpen = true" />
        <PeopleTab v-else-if="value === 'people'" @overview="tab = 'overview'" />
        <AccessTab v-else-if="value === 'access'" @overview="tab = 'overview'" />
        <KeysTab v-else-if="value === 'keys'" @overview="tab = 'overview'" />
        <ReposTab v-else @overview="tab = 'overview'" />
      </template>
    </SideList>

    <NewServerDialog v-model:open="newOpen" />
    <AddFolderDialog v-model:open="folderOpen" :folder="folder" />
    <FindServersDialog v-model:open="findOpen" />

    <Dialog v-model:open="addOpen" title="Add a server" description="Another Takewhale server you can manage, like your studio's.">
      <form id="add-server" class="form" autocomplete="off" @submit.prevent="add">
        <TextField v-model="address" label="Server address" placeholder="https://takewhale.studio.example" :error="addError" />
        <Checkbox v-model="addDefault" label="Use as default server" />
      </form>
      <template #footer>
        <Button @click="addOpen = false">Cancel</Button>
        <Button type="submit" form="add-server" variant="primary" :disabled="!address">Add server</Button>
      </template>
    </Dialog>
  </section>
</template>

<style scoped>
.srv {
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: var(--space-4);
  min-height: 0;
  padding: var(--space-5) var(--space-6);
  overflow-y: auto;
}
.head {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-end;
  justify-content: flex-end;
  gap: var(--space-4);
}
.ttl {
  display: flex;
  align-items: baseline;
  gap: var(--space-3);
}
.pt {
  margin: 0;
  font-size: var(--fs-xl);
}
.ttl p {
  margin: 0;
  color: var(--text-muted);
}
.pick {
  display: flex;
  align-items: flex-end;
  gap: var(--space-2);
}
.banner {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-2) var(--space-4);
  border: 1px solid var(--danger);
  border-radius: var(--radius-control);
  background: var(--danger-soft);
}
.banner span {
  flex: 1;
}
.form {
  display: grid;
  gap: var(--space-3);
}
</style>
