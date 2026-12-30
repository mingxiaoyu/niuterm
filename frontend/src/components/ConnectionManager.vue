<script setup lang="ts">
import { onBeforeUnmount, ref } from 'vue'
import { t } from '@/i18n'
import { LIMITS } from '@/types/protocol'
import type { ConnectionConfig } from '@/types/protocol'
import { useConnectionStore } from '@/stores/connection'
import { formatTarget } from '@/utils/target'

const emit = defineEmits<{
  open: [connection: ConnectionConfig]
  edit: [connection: ConnectionConfig]
  new: []
}>()

const passwordSaveEnabled = __PASSWORD_SAVE_ENABLED__
const connections = useConnectionStore()
const renamingId = ref<string | null>(null)
const renameDraft = ref('')
const confirmDeleteId = ref<string | null>(null)
const confirmFingerprintId = ref<string | null>(null)
const message = ref('')
let deleteTimer: number | undefined
let fingerprintTimer: number | undefined
let messageTimer: number | undefined

function flash(text: string): void {
  message.value = text
  if (messageTimer !== undefined) window.clearTimeout(messageTimer)
  messageTimer = window.setTimeout(() => {
    message.value = ''
  }, 2600)
}

function select(connection: ConnectionConfig): void {
  connections.activeId = connection.id
  emit('open', connection)
}

function startRename(connection: ConnectionConfig): void {
  if (connection.locked) {
    flash(t('conn.lockedFlash'))
    return
  }
  renamingId.value = connection.id
  renameDraft.value = connection.name
}

async function commitRename(connection: ConnectionConfig): Promise<void> {
  if (renamingId.value !== connection.id) return
  const result = await connections.rename(connection.id, renameDraft.value)
  if (!result.ok) {
    flash(result.error)
    return
  }
  renamingId.value = null
  flash(t('conn.renamed'))
}

function cancelRename(): void {
  renamingId.value = null
}

async function toggleLock(connection: ConnectionConfig): Promise<void> {
  const result = await connections.toggleLock(connection.id)
  if (!result.ok) {
    flash(result.error)
    return
  }
  flash(connection.locked ? t('conn.unlocked') : t('conn.lockedDone'))
}

async function requestDelete(connection: ConnectionConfig): Promise<void> {
  if (connection.locked) {
    flash(t('conn.lockedFlash'))
    return
  }
  if (confirmDeleteId.value === connection.id) {
    const result = await connections.remove(connection.id)
    confirmDeleteId.value = null
    if (!result.ok) flash(result.error)
    else flash(t('conn.deleted'))
    return
  }
  confirmDeleteId.value = connection.id
  if (deleteTimer !== undefined) window.clearTimeout(deleteTimer)
  deleteTimer = window.setTimeout(() => {
    confirmDeleteId.value = null
  }, 3000)
}

async function requestClearFingerprint(connection: ConnectionConfig): Promise<void> {
  if (confirmFingerprintId.value === connection.id) {
    confirmFingerprintId.value = null
    const result = await connections.forgetHostKey(connection.host, connection.port)
    if (!result.ok) {
      flash(result.error)
      return
    }
    if (!result.cleared) {
      flash(t('conn.fingerprintNotFound'))
      return
    }
    const host = connection.host.includes(':') ? `[${connection.host}]` : connection.host
    flash(t('conn.fingerprintCleared', { target: `${host}:${connection.port}` }))
    return
  }
  confirmFingerprintId.value = connection.id
  if (fingerprintTimer !== undefined) window.clearTimeout(fingerprintTimer)
  fingerprintTimer = window.setTimeout(() => {
    confirmFingerprintId.value = null
  }, 3000)
}

onBeforeUnmount(() => {
  if (deleteTimer !== undefined) window.clearTimeout(deleteTimer)
  if (fingerprintTimer !== undefined) window.clearTimeout(fingerprintTimer)
  if (messageTimer !== undefined) window.clearTimeout(messageTimer)
})
</script>

<template>
  <div class="manager">
    <div class="side-head">
      <span
        >{{ t('conn.saved') }} <span class="count">{{ connections.items.length }}</span>/{{
          LIMITS.maxConnections
        }}</span
      >
    </div>

    <div class="filters">
      <input
        v-model="connections.search"
        type="search"
        class="search-input"
        :placeholder="t('conn.searchPlaceholder')"
        :aria-label="t('conn.searchAria')"
      />
      <select v-model="connections.sortBy" class="sort-select" :aria-label="t('conn.sortAria')">
        <option value="name">{{ t('conn.sortName') }}</option>
        <option value="host">{{ t('conn.sortHost') }}</option>
        <option value="recent">{{ t('conn.sortRecent') }}</option>
      </select>
    </div>

    <p v-if="message" class="manager-message" role="status">{{ message }}</p>

    <ul v-if="connections.filtered.length" class="list">
      <li
        v-for="item in connections.filtered"
        :key="item.id"
        class="card"
        :class="{ active: connections.activeId === item.id }"
      >
        <template v-if="renamingId === item.id">
          <form class="rename-form" @submit.prevent="commitRename(item)">
            <input
              v-model="renameDraft"
              type="text"
              maxlength="64"
              :aria-label="t('conn.newNameAria')"
              @keydown.esc.prevent="cancelRename()"
            />
            <button type="submit">{{ t('common.save') }}</button>
            <button type="button" @click="cancelRename()">{{ t('common.cancel') }}</button>
          </form>
        </template>
        <template v-else>
          <button type="button" class="item-main" @click="select(item)">
            <span class="name">
              <span class="item-name">{{ item.name }}</span>
              <span class="tag">{{ item.authMethod === 'key' ? t('conn.tagKey') : t('conn.tagPassword') }}</span>
              <span v-if="item.hasPassword" class="tag cred">
                {{ t('conn.tagSavedPassword')
                }}<span v-if="!passwordSaveEnabled" class="memory-suffix">{{ t('app.memoryCredentialSuffix') }}</span>
              </span>
              <span v-if="item.hasPrivateKey" class="tag cred">
                {{ t('conn.tagSavedKey')
                }}<span v-if="!passwordSaveEnabled" class="memory-suffix">{{ t('app.memoryCredentialSuffix') }}</span>
              </span>
              <span v-if="item.locked" class="tag">{{ t('conn.tagLocked') }}</span>
            </span>
            <span class="target">{{ formatTarget(item.host, item.port, item.username) }}</span>
          </button>
          <div class="acts">
            <button
              type="button"
              :disabled="item.locked"
              :title="item.locked ? t('conn.tagLocked') : t('conn.edit')"
              @click="emit('edit', item)"
            >
              {{ t('conn.edit') }}
            </button>
            <button
              type="button"
              :disabled="item.locked"
              :title="item.locked ? t('conn.tagLocked') : t('conn.renameTitle')"
              @click="startRename(item)"
            >
              {{ t('conn.rename') }}
            </button>
            <button type="button" @click="toggleLock(item)">
              {{ item.locked ? t('conn.unlock') : t('conn.lock') }}
            </button>
            <button
              type="button"
              class="fp"
              :class="{ danger: confirmFingerprintId === item.id }"
              :title="t('conn.clearFingerprintTitle')"
              @click="requestClearFingerprint(item)"
            >
              {{ confirmFingerprintId === item.id ? t('conn.confirm') : t('conn.clearFingerprint') }}
            </button>
            <button
              type="button"
              class="del"
              :class="{ danger: confirmDeleteId === item.id }"
              :disabled="item.locked"
              @click="requestDelete(item)"
            >
              {{ confirmDeleteId === item.id ? t('conn.confirm') : t('conn.delete') }}
            </button>
          </div>
        </template>
      </li>
    </ul>
    <p v-else-if="connections.search.trim()" class="empty">
      {{ t('conn.noMatch', { query: connections.search.trim() }) }}
    </p>
    <p v-else class="empty">{{ t('conn.empty') }}</p>

    <button type="button" class="new" @click="emit('new')">{{ t('app.newConnection') }}</button>
  </div>
</template>

<style scoped>
.manager {
  display: flex;
  flex-direction: column;
  gap: 10px;
  height: 100%;
  min-height: 0;
}
.side-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 12px;
  color: var(--muted);
  font-weight: 600;
  flex-shrink: 0;
}
.filters {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}
.search-input {
  flex: 1;
}
.sort-select {
  flex: 0 0 92px;
  width: 92px;
}
.manager-message {
  margin: 0;
  padding: 5px 10px;
  border-radius: 8px;
  background: var(--accent-soft);
  color: var(--accent-text);
  font-size: 12px;
  flex-shrink: 0;
}
.list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  overflow: auto;
  flex: 1;
  min-height: 0;
  scrollbar-width: thin;
}
.card {
  border: 1px solid transparent;
  border-radius: 10px;
  padding: 8px 10px;
  transition: background 0.12s;
  flex-shrink: 0;
}
.card:hover {
  background: var(--hover);
}
.card.active {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.item-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: 100%;
  min-width: 0;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--fg);
  text-align: left;
  border-radius: 0;
}
.item-main:hover:not(:disabled) {
  background: transparent;
}
.name {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 600;
  min-width: 0;
}
.item-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tag {
  font-size: 10px;
  font-weight: 500;
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--hover);
  color: var(--muted);
  flex-shrink: 0;
}
.card.active .tag {
  background: var(--panel);
}
.tag.cred {
  background: var(--accent-soft);
  color: var(--accent);
}
.memory-suffix {
  color: var(--danger);
}
.card.active .tag.cred {
  background: var(--panel);
}
.target {
  display: block;
  font:
    11px ui-monospace,
    Consolas,
    monospace;
  color: var(--muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.acts {
  display: flex;
  gap: 2px;
  max-height: 0;
  opacity: 0;
  overflow: hidden;
  transition:
    max-height 0.15s,
    opacity 0.15s;
}
.card:hover .acts,
.card:focus-within .acts,
.card.active .acts {
  max-height: 34px;
  opacity: 1;
  margin-top: 6px;
}
.acts button {
  flex: 1;
  border: none;
  background: transparent;
  color: var(--muted);
  padding: 3px;
  font-size: 11px;
  border-radius: 5px;
  white-space: nowrap;
}
.acts button:hover:not(:disabled) {
  background: var(--panel);
  color: var(--fg);
}
.acts button.del:hover:not(:disabled) {
  color: var(--danger);
}
.acts button.danger {
  background: var(--danger);
  color: #ffffff;
}
.acts button.danger:hover:not(:disabled) {
  background: var(--danger);
  color: #ffffff;
}
.rename-form {
  display: flex;
  gap: 4px;
  flex-wrap: wrap;
}
.rename-form input {
  flex: 1 1 100%;
  min-width: 0;
  padding: 6px 10px;
}
.rename-form button {
  flex: 1;
  padding: 4px 6px;
  font-size: 11px;
}
.empty {
  margin: 0;
  font-size: 12px;
  color: var(--muted);
  line-height: 1.6;
  flex-shrink: 0;
}
.new {
  width: 100%;
  padding: 9px;
  margin-top: auto;
  flex-shrink: 0;
}
</style>
