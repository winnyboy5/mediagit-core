<script setup lang="ts">
// Confirm dialogs for every undo action, plus the banner for a revert that stopped on clashes.
// Mounted once per view that offers undo; all state lives in the undo store.
import { computed, ref, watch } from 'vue'
import AlertDialog from '@/components/AlertDialog.vue'
import Button from '@/components/Button.vue'
import Checkbox from '@/components/Checkbox.vue'
import Dialog from '@/components/Dialog.vue'
import MoreOptions from '@/components/MoreOptions.vue'
import OptionCheck from '@/components/OptionCheck.vue'
import ProgressBar from '@/components/ProgressBar.vue'
import TextField from '@/components/TextField.vue'
import { formatBytes } from '@/components/format'
import { errorAction } from '@/lib/errorActions'
import { shortOid } from '@/lib/history'
import { useHistoryStore } from '@/stores/history'
import { primaryBar } from '@/stores/ops'
import { useRepoStore } from '@/stores/repo'
import { useUndoStore } from '@/stores/undo'

const undo = useUndoStore()
const errAction = computed(() => (undo.error ? errorAction(undo.error.code, () => undo.retry?.()) : undefined))
const history = useHistoryStore()
const repo = useRepoStore()

const p = computed(() => undo.pending)
const kind = computed(() => (p.value?.kind === 'reset' ? (p.value.mode === 'hard' ? 'hard' : 'reset') : p.value?.kind))
/** The version the pending action is about (a discard has none). */
const pRev = computed(() => (p.value && 'rev' in p.value ? p.value.rev : undefined))
const rev = computed(() => (pRev.value ? (pRev.value === 'HEAD' ? 'the latest version' : shortOid(pRev.value)) : ''))
const isOpen = (k: string) => computed({ get: () => undo.open && kind.value === k, set: (o: boolean) => !o && (undo.open = false) })
const resetOpen = isOpen('reset')
const hardOpen = isOpen('hard')
const revertOpen = isOpen('revert')
const restoreOpen = isOpen('restore')
const discardOpen = isOpen('discard')

// Discard: both groups lose work for good, so both are named with their sizes.
const discardFiles = computed(() => (p.value?.kind === 'discard' ? p.value.files : []))
const discardChanged = computed(() => discardFiles.value.filter((f) => !f.isNew))
const discardNew = computed(() => discardFiles.value.filter((f) => f.isNew))
const discardTotal = computed(() => discardFiles.value.reduce((n, f) => n + (f.size ?? 0), 0))
const discardTitle = computed(() => {
  const f = discardFiles.value
  return f.length === 1 ? `Discard ${f[0]!.path}?` : `Discard changes to ${f.length} files?`
})
const size = (n: number | null) => (n == null ? '' : formatBytes(n))

const s = computed(() => repo.status?.summary)
const unsaved = computed(() => (s.value ? s.value.staged + s.value.modified + s.value.deleted : 0))
// A new file that was included has no earlier copy: going back deletes it. Say which ones.
const SHOWN = 8
const newFiles = computed(() => repo.status?.staged.filter((f) => f.kind === 'added').map((f) => f.path) ?? [])
const changedFiles = computed(() => {
  const st = repo.status
  if (!st) return []
  const gone = new Set(newFiles.value)
  return [...new Set([...st.staged.map((f) => f.path), ...st.modified, ...st.deleted])].filter((f) => !gone.has(f))
})
const kept = computed(() => repo.status?.untracked.length ?? 0)
const names = (l: string[]) => l.slice(0, SHOWN).join(', ') + (l.length > SHOWN ? ` and ${l.length - SHOWN} more` : '')
const understood = ref<boolean | 'indeterminate'>(false)
watch(hardOpen, (o) => o && (understood.value = false))

const resetText = computed(() =>
  p.value?.kind === 'reset' && p.value.mode === 'soft'
    ? 'The branch moves back and later versions leave it. Their changes stay ready to save, and your files are not touched.'
    : 'The branch moves back and later versions leave it. Their changes stay in your files, not yet staged. Nothing is deleted.',
)
// Revert options live here and are written into the pending action the confirm click reads.
const revertMessage = ref('')
const revertNoCommit = ref(false)
const alsoPicked = ref(new Set<string>())
const alsoChoices = computed(() => history.visible.filter((c) => c.oid !== pRev.value).slice(0, 12))
function toggleAlso(oid: string, on: boolean) {
  const s = new Set(alsoPicked.value)
  if (on) s.add(oid)
  else s.delete(oid)
  alsoPicked.value = s
}
watch(revertOpen, (o) => {
  if (!o) return
  revertMessage.value = ''
  revertNoCommit.value = false
  alsoPicked.value = new Set()
})
watch([revertMessage, revertNoCommit, alsoPicked], () => {
  const cur = undo.pending
  if (cur?.kind !== 'revert') return
  cur.message = revertMessage.value
  cur.noCommit = revertNoCommit.value === true
  cur.also = [...alsoPicked.value]
})
const bar = computed(() => (undo.running ? primaryBar(undo.running) : undefined))
</script>

<template>
  <div class="undo">
    <div v-if="undo.error" class="banner" role="alert">
      <span>{{ undo.error.message }}</span>
      <Button v-if="errAction" size="sm" variant="secondary" @click="errAction.run">{{ errAction.label }}</Button>
      <Button size="sm" variant="ghost" @click="undo.error = null">Dismiss</Button>
    </div>

    <div v-if="undo.revertConflicts.length" class="banner warn" role="alert" data-testid="revert-stopped">
      <span>The undo stopped: {{ undo.revertConflicts.length }} {{ undo.revertConflicts.length === 1 ? 'file clashes' : 'files clash' }} ({{ undo.revertConflicts.join(', ') }}).</span>
      <Button size="sm" variant="primary" :disabled="undo.busy" @click="undo.revertControl('continue')">Continue undo</Button>
      <Button size="sm" :disabled="undo.busy" @click="undo.revertControl('skip')">Skip this version</Button>
      <Button size="sm" variant="danger" :disabled="undo.busy" @click="undo.revertControl('abort')">Abandon undo</Button>
    </div>

    <div v-if="undo.discardFailed.length" class="banner" role="alert" data-testid="discard-failed">
      <span>
        {{ undo.discardFailed.length === 1 ? 'This file was' : 'These files were' }} not discarded:
        <template v-for="(f, i) in undo.discardFailed" :key="f.path">{{ i ? '; ' : '' }}{{ f.path }} ({{ f.message }})</template>
      </span>
      <Button size="sm" variant="ghost" @click="undo.discardFailed = []">Dismiss</Button>
    </div>

    <div v-if="undo.running" class="busy" role="status" data-testid="undo-progress">
      <span>{{ undo.running.label }}<template v-if="bar && bar.len != null"> · {{ bar.pos }} / {{ bar.len }} files</template></span>
      <ProgressBar :label="undo.running.label" :value="bar && bar.len != null ? bar.pos : null" :max="bar?.len ?? 100" />
    </div>

    <AlertDialog
      v-model:open="resetOpen"
      :title="`Move this branch back to ${rev}?`"
      :description="resetText"
      confirm-label="Move branch back"
      destructive
      @confirm="undo.confirm()"
    />

    <Dialog v-model:open="revertOpen" :title="`Undo ${p?.kind === 'revert' ? p.summary || rev : ''}?`" description="This adds a new version that reverses it. Nothing is deleted, and the original stays in History.">
      <MoreOptions>
        <TextField v-model="revertMessage" label="Message for the new version" hint="Leave blank for the automatic one." flag="--message" />
        <OptionCheck v-model="revertNoCommit" label="Let me look before it is saved" flag="--no-commit" hint="Files change but no version is made yet" />
        <fieldset class="also">
          <legend>Also undo these versions</legend>
          <Checkbox v-for="c in alsoChoices" :key="c.oid" :model-value="alsoPicked.has(c.oid)" :label="`${shortOid(c.oid)} · ${c.summary || '(no message)'}`" @update:model-value="toggleAlso(c.oid, $event === true)" />
        </fieldset>
      </MoreOptions>
      <template #footer>
        <Button @click="undo.open = false">Cancel</Button>
        <Button variant="primary" :disabled="undo.busy" @click="undo.confirm()">Undo {{ alsoPicked.size ? `${alsoPicked.size + 1} versions` : 'this version' }}</Button>
      </template>
    </Dialog>

    <AlertDialog
      v-model:open="restoreOpen"
      :title="`Restore ${p?.kind === 'restore' ? p.path : ''}?`"
      :description="`Your copy of this file is replaced with the one from ${rev}, and any staged change to it is dropped. Unsaved changes to this file are lost.`"
      confirm-label="Restore file"
      destructive
      @confirm="undo.confirm()"
    />

    <Dialog v-model:open="discardOpen" :title="discardTitle" description="This cannot be undone: Takewhale has no copy of unsaved work.">
      <div class="cons" data-testid="discard-files">
        <template v-if="discardChanged.length">
          <p><strong>Your edits to {{ discardChanged.length === 1 ? 'this file are' : 'these files are' }} lost:</strong></p>
          <ul data-testid="discard-changed-files">
            <li v-for="f in discardChanged" :key="f.path">{{ f.path }} <span class="flag">{{ size(f.size) }}</span></li>
          </ul>
        </template>
        <template v-if="discardNew.length">
          <p><strong>{{ discardNew.length === 1 ? 'This file was' : 'These files were' }} never saved and {{ discardNew.length === 1 ? 'is' : 'are' }} deleted:</strong></p>
          <ul data-testid="discard-new-files">
            <li v-for="f in discardNew" :key="f.path">{{ f.path }} <span class="flag">{{ size(f.size) }}</span></li>
          </ul>
        </template>
        <p v-if="discardTotal">Total: {{ formatBytes(discardTotal) }}</p>
      </div>
      <template #footer>
        <Button @click="undo.open = false">Keep my files</Button>
        <Button variant="danger" :disabled="undo.busy" @click="undo.confirm()">{{ discardNew.length ? 'Discard and delete' : 'Discard' }}</Button>
      </template>
    </Dialog>

    <Dialog v-model:open="hardOpen" :title="`Discard everything back to ${rev}?`" description="This cannot be undone.">
      <ul class="cons">
        <li>Your files are replaced with how they were at {{ rev }}.</li>
        <li v-if="unsaved"><strong>{{ unsaved }} {{ unsaved === 1 ? 'file with unsaved changes' : 'files with unsaved changes' }} will be lost.</strong></li>
        <li v-else>You have no unsaved changes to lose.</li>
        <li v-if="newFiles.length" data-testid="discard-new">
          <strong>{{ newFiles.length }} new {{ newFiles.length === 1 ? 'file' : 'files' }} will be deleted:</strong> {{ names(newFiles) }}. They were never saved, so they cannot be brought back.
        </li>
        <li v-if="kept" data-testid="discard-kept">{{ kept }} new {{ kept === 1 ? 'file' : 'files' }} you have not included {{ kept === 1 ? 'is' : 'are' }} kept as {{ kept === 1 ? 'it is' : 'they are' }}.</li>
        <li v-if="changedFiles.length" data-testid="discard-changed">These go back to how they were: {{ names(changedFiles) }}.</li>
        <li v-if="pRev !== 'HEAD'">Versions after it leave this branch. They stay in the project until it is cleaned up.</li>
      </ul>
      <Checkbox v-model="understood" label="I understand my unsaved work will be lost" />
      <template #footer>
        <Button @click="undo.open = false">Keep my files</Button>
        <Button variant="danger" :disabled="understood !== true || undo.busy" @click="undo.confirm()">Discard and go back</Button>
      </template>
    </Dialog>
  </div>
</template>

<style scoped>
.undo {
  display: contents;
}
.banner {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  margin: var(--space-3) var(--space-4) 0;
  padding: var(--space-2) var(--space-4);
  border: 1px solid var(--danger);
  border-radius: var(--radius-control);
  background: var(--danger-soft);
}
.banner.warn {
  border-color: var(--conflict);
  background: var(--conflict-soft);
}
.banner span {
  flex: 1;
}
.busy {
  display: grid;
  gap: var(--space-2);
  margin: var(--space-3) var(--space-4) 0;
  font-size: var(--fs-sm);
}
.also {
  display: grid;
  gap: var(--space-2);
  max-height: 200px;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  border: 0;
}
.also legend {
  margin-bottom: var(--space-2);
  font-size: var(--fs-md);
}
.flag {
  color: var(--text-muted);
  font-size: var(--fs-sm);
}
.cons {
  display: grid;
  gap: var(--space-2);
  margin: 0 0 var(--space-4);
  padding-left: var(--space-5);
}
</style>
