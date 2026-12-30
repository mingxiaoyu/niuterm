<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch, watchEffect } from 'vue'
import ConnectionManager from '@/components/ConnectionManager.vue'
import TerminalPane from '@/components/TerminalPane.vue'
import { LOCALE_OPTIONS, locale, setLocale, t } from '@/i18n'
import type { Locale } from '@/i18n'
import { LIMITS } from '@/types/protocol'
import type { AuthMethod, ConnectionConfig } from '@/types/protocol'
import { useConnectionStore } from '@/stores/connection'
import type { ConnectionInput } from '@/stores/connection'
import { useTerminalStore } from '@/stores/terminal'
import type { OneTimeCredential, TabStatus } from '@/stores/terminal'
import { exportConnectionsFile } from '@/utils/config'
import { formatTarget, validateTarget } from '@/utils/target'

const appVersion = __APP_VERSION__
const passwordSaveEnabled = __PASSWORD_SAVE_ENABLED__

const connections = useConnectionStore()
const terminals = useTerminalStore()

const name = ref('')
const host = ref('')
const port = ref<number | ''>(22)
const username = ref('')
const authMethod = ref<AuthMethod>('password')
const password = ref('')
const privateKey = ref('')
const keyPassphrase = ref('')
const saveCredential = ref(true)
const clearCredential = ref(false)
const editingId = ref<string | null>(null)
const formError = ref('')
const formMessage = ref('')
const sidebarOpen = ref(false)
const formOpen = ref(false)

const hostInput = ref<HTMLInputElement | null>(null)
const importInput = ref<HTMLInputElement | null>(null)
const keyFileInput = ref<HTMLInputElement | null>(null)

interface CredentialPromptState {
  connection: ConnectionConfig
  password: string
  privateKey: string
  keyPassphrase: string
  saveMemory: boolean
}

const credentialPrompt = ref<CredentialPromptState | null>(null)
const credentialPromptError = ref('')
const credentialPromptBusy = ref(false)
const credentialPromptInput = ref<HTMLInputElement | HTMLTextAreaElement | null>(null)
const credentialPromptKeyFileInput = ref<HTMLInputElement | null>(null)

let messageTimer: number | undefined

const formValidation = computed(() => validateTarget(host.value, Number(port.value), username.value))

const canSaveCredential = computed(() => true)

const editingConnection = computed(() => (editingId.value ? connections.findById(editingId.value) : undefined))

const hasSavedCredential = computed(() => {
  const current = editingConnection.value
  if (!current) return false
  return authMethod.value === 'key' ? current.hasPrivateKey : current.hasPassword
})

const passwordPlaceholder = computed(() =>
  editingConnection.value?.hasPassword ? t('app.passwordSavedPlaceholder') : t('app.passwordPlaceholder'),
)

const privateKeyPlaceholder = computed(() =>
  editingConnection.value?.hasPrivateKey ? t('app.keySavedPlaceholder') : t('app.keyPlaceholder'),
)

function onLocaleChange(event: Event): void {
  const value = (event.target as HTMLSelectElement).value as Locale
  setLocale(value)
}

const activeTab = computed(() => terminals.activeTab)

watchEffect(() => {
  const dark = terminals.theme === 'dark'
  document.documentElement.classList.toggle('dark', dark)
  document.documentElement.dataset.theme = terminals.theme
})

const brandName = computed(() => {
  const tab = activeTab.value
  if (!tab) return 'Niuterm'
  return connections.findById(tab.connectionId)?.name ?? tab.title ?? 'Niuterm'
})

const statusState = computed<'idle' | 'connecting' | 'connected' | 'disconnected'>(() => {
  return activeTab.value ? activeTab.value.status : 'idle'
})

const statusText = computed(() => {
  const tab = activeTab.value
  if (!tab) return t('status.notConnected')
  const base =
    tab.status === 'connected'
      ? t('status.connected')
      : tab.status === 'connecting'
        ? t('status.connecting')
        : t('status.disconnected')
  return tab.detail ? `${base} · ${tab.detail}` : base
})

function clearMessageTimer(): void {
  if (messageTimer !== undefined) {
    window.clearTimeout(messageTimer)
    messageTimer = undefined
  }
}

function showFormMessage(text: string): void {
  formError.value = ''
  formMessage.value = text
  clearMessageTimer()
  messageTimer = window.setTimeout(() => {
    formMessage.value = ''
  }, 3200)
}

function setFormError(text: string): void {
  formMessage.value = ''
  formError.value = text
  clearMessageTimer()
  messageTimer = window.setTimeout(() => {
    formError.value = ''
  }, 6000)
}

function resetForm(): void {
  name.value = ''
  host.value = ''
  port.value = 22
  username.value = ''
  authMethod.value = 'password'
  password.value = ''
  privateKey.value = ''
  keyPassphrase.value = ''
  saveCredential.value = true
  clearCredential.value = false
  editingId.value = null
  formError.value = ''
  formOpen.value = false
}

function startEdit(connection: ConnectionConfig): void {
  editingId.value = connection.id
  name.value = connection.name
  host.value = connection.host
  port.value = connection.port
  username.value = connection.username
  authMethod.value = connection.authMethod
  password.value = ''
  privateKey.value = ''
  keyPassphrase.value = ''
  saveCredential.value = canSaveCredential.value
  clearCredential.value = false
  formError.value = ''
  formMessage.value = ''
  sidebarOpen.value = false
  formOpen.value = true
  void nextTick(() => hostInput.value?.focus())
}

function openCreateForm(): void {
  resetForm()
  formMessage.value = ''
  formOpen.value = true
  sidebarOpen.value = false
  void nextTick(() => hostInput.value?.focus())
}

function closeForm(): void {
  resetForm()
}

function hasMemoryCredential(connection: ConnectionConfig): boolean {
  return connection.authMethod === 'key' ? connection.hasPrivateKey : connection.hasPassword
}

function openTab(connection: ConnectionConfig, credential?: OneTimeCredential): boolean {
  const result = terminals.addTab(connection, credential)
  if (!result.ok) {
    setFormError(result.error)
    return false
  }
  sidebarOpen.value = false
  formError.value = ''
  return true
}

function openConnection(connection: ConnectionConfig): void {
  const existing = terminals.tabs.find((tab) => tab.connectionId === connection.id)
  if (existing) {
    terminals.setActive(existing.id)
    return
  }
  if (!passwordSaveEnabled && !hasMemoryCredential(connection)) {
    openCredentialPrompt(connection)
    return
  }
  openTab(connection)
}

function openCredentialPrompt(connection: ConnectionConfig): void {
  credentialPromptError.value = ''
  credentialPromptBusy.value = false
  credentialPrompt.value = {
    connection,
    password: '',
    privateKey: '',
    keyPassphrase: '',
    saveMemory: true,
  }
  sidebarOpen.value = false
  void nextTick(() => credentialPromptInput.value?.focus())
}

function closeCredentialPrompt(): void {
  credentialPrompt.value = null
  credentialPromptError.value = ''
  credentialPromptBusy.value = false
}

function triggerPromptKeyImport(): void {
  const input = credentialPromptKeyFileInput.value
  if (!input) return
  input.value = ''
  input.click()
}

async function onPromptKeyFileSelected(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file || !credentialPrompt.value) return
  if (file.size > LIMITS.maxPrivateKeyLen) {
    credentialPromptError.value = t('errors.keyFileTooLong')
    return
  }
  try {
    const text = await file.text()
    if (text.length > LIMITS.maxPrivateKeyLen) {
      credentialPromptError.value = t('errors.keyFileTooLong')
      return
    }
    if (!text.trim()) {
      credentialPromptError.value = t('errors.keyFileEmpty')
      return
    }
    credentialPrompt.value.privateKey = text.trim()
    credentialPromptError.value = ''
  } catch {
    credentialPromptError.value = t('errors.readKeyFailed')
  }
}

async function submitCredentialPrompt(): Promise<void> {
  const prompt = credentialPrompt.value
  if (!prompt || credentialPromptBusy.value) return
  const connection = prompt.connection
  let credential: OneTimeCredential
  if (connection.authMethod === 'password') {
    if (!prompt.password) {
      credentialPromptError.value = t('errors.passwordRequired')
      return
    }
    if (prompt.password.length > LIMITS.maxAuthResponseLen) {
      credentialPromptError.value = t('errors.passwordTooLong')
      return
    }
    credential = { password: prompt.password }
  } else {
    const key = prompt.privateKey.trim()
    if (!key) {
      credentialPromptError.value = t('errors.keyRequired')
      return
    }
    if (prompt.keyPassphrase.length > LIMITS.maxAuthResponseLen) {
      credentialPromptError.value = t('errors.passphraseTooLong')
      return
    }
    if (key.length > LIMITS.maxPrivateKeyLen) {
      credentialPromptError.value = t('errors.keyTooLong')
      return
    }
    credential = {
      privateKey: key,
      ...(prompt.keyPassphrase ? { keyPassphrase: prompt.keyPassphrase } : {}),
    }
  }
  credentialPromptError.value = ''
  credentialPromptBusy.value = true
  let config = connection
  if (prompt.saveMemory) {
    const result = await connections.saveCredentialInMemory(connection.id, {
      name: connection.name,
      host: connection.host,
      port: connection.port,
      username: connection.username,
      authMethod: connection.authMethod,
      password: connection.authMethod === 'password' ? prompt.password : undefined,
      privateKey: connection.authMethod === 'key' ? prompt.privateKey : undefined,
      keyPassphrase: connection.authMethod === 'key' ? prompt.keyPassphrase : undefined,
      saveCredential: true,
      clearCredential: false,
    })
    if (!result.ok) {
      credentialPromptBusy.value = false
      credentialPromptError.value = result.error
      return
    }
    config = result.config
  }
  credentialPromptBusy.value = false
  if (openTab(config, prompt.saveMemory ? undefined : credential)) closeCredentialPrompt()
}

function buildInput(): ConnectionInput {
  return {
    name: name.value,
    host: host.value,
    port: Number(port.value),
    username: username.value,
    authMethod: authMethod.value,
    password: authMethod.value === 'password' ? password.value : undefined,
    privateKey: authMethod.value === 'key' ? privateKey.value : undefined,
    keyPassphrase: authMethod.value === 'key' ? keyPassphrase.value : undefined,
    saveCredential: canSaveCredential.value ? saveCredential.value : false,
    clearCredential: clearCredential.value,
  }
}

function formCredential(): OneTimeCredential | undefined {
  if (authMethod.value === 'password') {
    return password.value ? { password: password.value } : undefined
  }
  const key = privateKey.value.trim()
  if (!key) return undefined
  return {
    privateKey: key,
    ...(keyPassphrase.value ? { keyPassphrase: keyPassphrase.value } : {}),
  }
}

function oneTimeCredential(): OneTimeCredential | undefined {
  if (canSaveCredential.value && saveCredential.value) return undefined
  return formCredential()
}

function onCredentialTyped(): void {
  if (clearCredential.value) clearCredential.value = false
}

function onClearCredentialChange(): void {
  if (!clearCredential.value) return
  password.value = ''
  privateKey.value = ''
  keyPassphrase.value = ''
}

function validateSecrets(requireKey: boolean): string | null {
  if (authMethod.value === 'password') {
    if (password.value.length > LIMITS.maxAuthResponseLen) {
      return t('errors.passwordTooLong')
    }
    return null
  }
  if (keyPassphrase.value.length > LIMITS.maxAuthResponseLen) {
    return t('errors.passphraseTooLong')
  }
  if (privateKey.value.length > LIMITS.maxPrivateKeyLen) {
    return t('errors.keyTooLong')
  }
  if (requireKey && !privateKey.value.trim()) {
    const hasSavedKey = editingConnection.value?.authMethod === 'key' && editingConnection.value.hasPrivateKey
    if (!hasSavedKey) return t('errors.keyRequired')
  }
  return null
}

async function submitConnect(): Promise<void> {
  if (editingId.value) {
    setFormError(t('errors.editing'))
    return
  }
  const validation = formValidation.value
  if (!validation.ok) {
    setFormError(validation.error)
    return
  }
  const secretError = validateSecrets(true)
  if (secretError) {
    setFormError(secretError)
    return
  }
  const existing = connections.findByTarget(validation.host, validation.port, validation.username)
  if (existing) {
    const typed = formCredential()
    const credential = typed && existing.authMethod === authMethod.value ? typed : undefined
    if (!passwordSaveEnabled && credential && canSaveCredential.value && saveCredential.value) {
      const saved = await connections.saveCredentialInMemory(existing.id, buildInput())
      if (!saved.ok) {
        setFormError(saved.error)
        return
      }
      if (openTab(saved.config)) resetForm()
      return
    }
    if (!credential && !passwordSaveEnabled && !hasMemoryCredential(existing)) {
      resetForm()
      openCredentialPrompt(existing)
      return
    }
    if (openTab(existing, credential)) resetForm()
    return
  }
  const oneTime = oneTimeCredential()
  const added = await connections.add(buildInput())
  if (!added.ok) {
    setFormError(added.error)
    return
  }
  if (openTab(added.config, oneTime)) resetForm()
}

async function submitSave(): Promise<void> {
  const validation = formValidation.value
  if (!validation.ok) {
    setFormError(validation.error)
    return
  }
  const secretError = validateSecrets(true)
  if (secretError) {
    setFormError(secretError)
    return
  }
  const typedSecret = authMethod.value === 'password' ? password.value.length > 0 : privateKey.value.trim().length > 0
  const savingSecret = typedSecret && canSaveCredential.value && saveCredential.value && !clearCredential.value
  const clearing = clearCredential.value
  if (editingId.value) {
    const updated = await connections.update(editingId.value, buildInput())
    if (!updated.ok) {
      setFormError(updated.error)
      return
    }
    resetForm()
    showFormMessage(
      clearing
        ? t('app.updatedCleared')
        : savingSecret
          ? t(passwordSaveEnabled ? 'app.updatedSaved' : 'app.updatedSavedMemory')
          : t('app.updated'),
    )
    return
  }
  const added = await connections.add(buildInput())
  if (!added.ok) {
    setFormError(added.error)
    return
  }
  resetForm()
  showFormMessage(
    savingSecret ? t(passwordSaveEnabled ? 'app.savedWithCred' : 'app.savedWithCredMemory') : t('app.saved'),
  )
}

function triggerKeyImport(): void {
  const input = keyFileInput.value
  if (!input) return
  input.value = ''
  input.click()
}

async function onKeyFileSelected(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  if (file.size > LIMITS.maxPrivateKeyLen) {
    setFormError(t('errors.keyFileTooLong'))
    return
  }
  try {
    const text = await file.text()
    if (text.length > LIMITS.maxPrivateKeyLen) {
      setFormError(t('errors.keyFileTooLong'))
      return
    }
    if (!text.trim()) {
      setFormError(t('errors.keyFileEmpty'))
      return
    }
    privateKey.value = text.trim()
    clearCredential.value = false
    formError.value = ''
  } catch {
    setFormError(t('errors.readKeyFailed'))
  }
}

function onTabStatus(id: string, status: TabStatus, detail = '', sessionId: string | null = null): void {
  terminals.updateStatus(id, status, detail, sessionId)
}

function closeTab(id: string): void {
  terminals.closeTab(id)
}

function triggerImport(): void {
  const input = importInput.value
  if (!input) return
  input.value = ''
  input.click()
}

async function onImportFile(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  if (file.size > LIMITS.maxImportBytes) {
    setFormError(t('errors.importTooBig'))
    return
  }
  try {
    const text = await file.text()
    const summary = await connections.importJson(text)
    showFormMessage(t('app.imported', { added: summary.added, skipped: summary.skipped }))
  } catch (err) {
    setFormError(err instanceof Error ? err.message : t('errors.importFailed'))
  }
}

function onExport(): void {
  if (connections.items.length === 0) {
    setFormError(t('errors.noConnectionsExport'))
    return
  }
  exportConnectionsFile(connections.items)
  showFormMessage(t('app.exported', { count: connections.items.length }))
}

function toggleSidebar(): void {
  sidebarOpen.value = !sidebarOpen.value
}

function closeSidebar(): void {
  sidebarOpen.value = false
}

watch(authMethod, () => {
  password.value = ''
  privateKey.value = ''
  keyPassphrase.value = ''
  saveCredential.value = true
  clearCredential.value = false
})

watch([name, host, port, username, authMethod, password, privateKey, keyPassphrase], () => {
  if (formError.value) formError.value = ''
})

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  if (credentialPrompt.value) {
    event.preventDefault()
    closeCredentialPrompt()
    return
  }
  if (formOpen.value) {
    event.preventDefault()
    closeForm()
  }
}

function onAppClose(): void {
  if (!passwordSaveEnabled) connections.clearAllMemoryCredentials()
}

onMounted(() => {
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('pagehide', onAppClose)
  window.addEventListener('beforeunload', onAppClose)
  void connections.hydrate().then((ok) => {
    if (!ok) setFormError(t('errors.hydrateFailed'))
  })
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('pagehide', onAppClose)
  window.removeEventListener('beforeunload', onAppClose)
  clearMessageTimer()
})
</script>

<template>
  <div class="app-shell" :class="{ dark: terminals.theme === 'dark' }">
    <header class="app-header">
      <span class="brand"
        ><span class="brand-name">{{ brandName }}</span></span
      >
      <span class="status" :data-state="statusState" :title="statusText"> <i class="dot" />{{ statusText }} </span>
      <div class="header-actions">
        <button type="button" class="mobile-only" @click="toggleSidebar">{{ t('app.connections') }}</button>
        <button type="button" class="primary" @click="openCreateForm">{{ t('app.newConnection') }}</button>
        <button type="button" @click="onExport">{{ t('app.exportConfig') }}</button>
        <button type="button" @click="triggerImport">{{ t('app.importConfig') }}</button>
        <button type="button" @click="terminals.toggleTheme()">
          {{ terminals.theme === 'light' ? t('theme.dark') : t('theme.light') }}
        </button>
        <select
          class="locale-select"
          :value="locale"
          :aria-label="t('common.language')"
          :title="t('common.language')"
          @change="onLocaleChange"
        >
          <option v-for="option in LOCALE_OPTIONS" :key="option.value" :value="option.value">
            {{ option.label }}
          </option>
        </select>
        <input
          ref="importInput"
          class="file-input"
          type="file"
          accept=".json,application/json"
          aria-hidden="true"
          tabindex="-1"
          @change="onImportFile"
        />
      </div>
    </header>

    <Transition name="toast">
      <div v-if="formError && !formOpen" key="error" class="toast error" role="alert">
        {{ formError }}
      </div>
      <div v-else-if="formMessage" key="message" class="toast" role="status">
        {{ formMessage }}
      </div>
    </Transition>

    <div class="body">
      <div v-if="sidebarOpen" class="sidebar-backdrop" @click="closeSidebar" />
      <aside class="sidebar" :class="{ open: sidebarOpen }">
        <ConnectionManager @open="openConnection" @edit="startEdit" @new="openCreateForm" />
      </aside>

      <main class="workspace">
        <div v-if="terminals.tabs.length" class="tab-bar" role="tablist">
          <div
            v-for="tab in terminals.tabs"
            :key="tab.id"
            class="tab"
            :class="{ active: tab.id === terminals.activeTabId }"
          >
            <button
              type="button"
              role="tab"
              class="tab-main"
              :aria-selected="tab.id === terminals.activeTabId"
              @click="terminals.setActive(tab.id)"
            >
              <span class="status-dot" :data-state="tab.status" />
              <b class="tab-title">{{ tab.title }}</b>
              <span class="tab-target">{{ formatTarget(tab.host, tab.port, tab.username) }}</span>
            </button>
            <button type="button" class="tab-close" :title="t('app.closeTab')" @click="closeTab(tab.id)">×</button>
          </div>
          <span class="tab-count">{{ terminals.tabs.length }}/{{ LIMITS.maxTabs }}</span>
        </div>

        <div class="stage">
          <TerminalPane
            v-for="tab in terminals.tabs"
            v-show="tab.id === terminals.activeTabId"
            :key="tab.id"
            :tab="tab"
            :active="tab.id === terminals.activeTabId"
            :theme="terminals.theme"
            class="terminal-slot"
            @status="onTabStatus"
          />
          <div v-if="!terminals.tabs.length" class="workspace-empty">
            <div class="empty-icon">&gt;_</div>
            <h2>{{ t('app.emptyTitle') }}</h2>
            <p>{{ t('app.emptyDesc', { max: LIMITS.maxTabs }) }}</p>
            <button type="button" class="primary empty-cta" @click="openCreateForm">
              {{ t('app.newConnection') }}
            </button>
            <p>{{ t('app.emptyHint') }}</p>
          </div>
        </div>
      </main>
    </div>

    <footer class="app-footer">Designed by mingxiaoyu · v{{ appVersion }}</footer>

    <div v-if="formOpen" class="overlay" @click.self="closeForm">
      <div
        class="modal"
        role="dialog"
        aria-modal="true"
        :aria-label="editingId ? t('app.editTitle') : t('app.newTitle')"
      >
        <h3>{{ editingId ? t('app.editTitle') : t('app.newTitle') }}</h3>
        <form @submit.prevent="editingId ? submitSave() : submitConnect()">
          <div class="grid">
            <div class="full">
              <label class="f" for="conn-name">{{ t('app.nameLabel') }}</label>
              <input id="conn-name" v-model="name" type="text" maxlength="64" :placeholder="t('app.namePlaceholder')" />
            </div>
            <div>
              <label class="f" for="conn-host">{{ t('app.hostLabel') }}</label>
              <input
                id="conn-host"
                ref="hostInput"
                v-model="host"
                type="text"
                maxlength="255"
                :placeholder="t('app.hostPlaceholder')"
              />
            </div>
            <div>
              <label class="f" for="conn-port">{{ t('app.portLabel') }}</label>
              <input
                id="conn-port"
                v-model.number="port"
                type="number"
                min="1"
                max="65535"
                :aria-label="t('app.portAria')"
              />
            </div>
            <p v-if="host && !formValidation.ok" class="full form-hint">
              {{ formValidation.error }}
            </p>
            <div class="full">
              <label class="f" for="conn-user">{{ t('app.usernameLabel') }}</label>
              <input
                id="conn-user"
                v-model="username"
                type="text"
                maxlength="128"
                :placeholder="t('app.usernamePlaceholder')"
              />
            </div>
            <div class="full">
              <label class="f">{{ t('app.authMethod') }}</label>
              <div class="seg" role="group" :aria-label="t('app.authMethod')">
                <button type="button" :class="{ on: authMethod === 'password' }" @click="authMethod = 'password'">
                  {{ t('app.authPassword') }}
                </button>
                <button type="button" :class="{ on: authMethod === 'key' }" @click="authMethod = 'key'">
                  {{ t('app.authKey') }}
                </button>
              </div>
            </div>
            <div v-if="authMethod === 'password'" class="full">
              <label class="f" for="conn-password">{{ t('app.authPassword') }}</label>
              <input
                id="conn-password"
                v-model="password"
                type="password"
                autocomplete="off"
                maxlength="4096"
                :placeholder="passwordPlaceholder"
                @input="onCredentialTyped"
              />
            </div>
            <template v-else>
              <div class="full">
                <div class="field-head">
                  <label class="f" for="conn-key">{{ t('app.keyLabel') }}</label>
                  <button type="button" class="link-btn" @click="triggerKeyImport">
                    {{ t('app.importKeyFile') }}
                  </button>
                </div>
                <textarea
                  id="conn-key"
                  v-model="privateKey"
                  class="key-input"
                  rows="3"
                  autocomplete="off"
                  spellcheck="false"
                  :placeholder="privateKeyPlaceholder"
                  @input="onCredentialTyped"
                />
              </div>
              <div class="full">
                <label class="f" for="conn-passphrase">{{ t('app.passphraseLabel') }}</label>
                <input
                  id="conn-passphrase"
                  v-model="keyPassphrase"
                  type="password"
                  autocomplete="off"
                  maxlength="4096"
                  :placeholder="t('app.passphrasePlaceholder')"
                  @input="onCredentialTyped"
                />
              </div>
            </template>
            <div class="full credential-options">
              <label v-if="canSaveCredential" class="chk">
                <input v-model="saveCredential" type="checkbox" />
                {{ passwordSaveEnabled ? t('app.saveCredential') : t('app.saveCredentialMemory') }}
              </label>
              <span v-else class="credential-hint">{{ t('app.passwordSaveDisabled') }}</span>
              <label
                v-if="editingId && (editingConnection?.hasPassword || editingConnection?.hasPrivateKey)"
                class="chk"
              >
                <input v-model="clearCredential" type="checkbox" @change="onClearCredentialChange" />
                {{ t('app.clearCredential') }}
              </label>
              <span v-if="hasSavedCredential" class="saved-tag">
                {{ authMethod === 'key' ? t('app.savedKeyTag') : t('app.savedPasswordTag')
                }}<span v-if="!passwordSaveEnabled" class="memory-suffix">{{ t('app.memoryCredentialSuffix') }}</span>
              </span>
            </div>
          </div>
          <input
            ref="keyFileInput"
            class="file-input"
            type="file"
            accept=".pem,.key,.ppk,.txt,text/plain"
            aria-hidden="true"
            tabindex="-1"
            @change="onKeyFileSelected"
          />
          <p v-if="formError" class="form-error" role="alert">{{ formError }}</p>
          <div class="foot">
            <button type="button" @click="closeForm">{{ t('common.cancel') }}</button>
            <template v-if="editingId">
              <button type="button" class="primary" :disabled="!formValidation.ok" @click="submitSave">
                {{ t('app.update') }}
              </button>
            </template>
            <template v-else>
              <button type="button" :disabled="!formValidation.ok" @click="submitSave">
                {{ t('app.saveOnly') }}
              </button>
              <button type="submit" class="primary" :disabled="!formValidation.ok">
                {{ t('app.connect') }}
              </button>
            </template>
          </div>
        </form>
      </div>
    </div>

    <div v-if="credentialPrompt" class="overlay" @click.self="closeCredentialPrompt">
      <div class="modal" role="dialog" aria-modal="true" :aria-label="t('app.credentialPromptTitle')">
        <h3>{{ t('app.credentialPromptTitle') }}</h3>
        <p class="credential-prompt-desc">
          {{
            t('app.credentialPromptDesc', {
              target: formatTarget(
                credentialPrompt.connection.host,
                credentialPrompt.connection.port,
                credentialPrompt.connection.username,
              ),
            })
          }}
        </p>
        <form @submit.prevent="submitCredentialPrompt">
          <div class="grid">
            <div v-if="credentialPrompt.connection.authMethod === 'password'" class="full">
              <label class="f" for="prompt-password">{{ t('app.authPassword') }}</label>
              <input
                id="prompt-password"
                ref="credentialPromptInput"
                v-model="credentialPrompt.password"
                type="password"
                autocomplete="off"
                maxlength="4096"
                :placeholder="t('app.passwordPromptPlaceholder')"
                @input="credentialPromptError = ''"
              />
            </div>
            <template v-else>
              <div class="full">
                <div class="field-head">
                  <label class="f" for="prompt-key">{{ t('app.keyLabel') }}</label>
                  <button type="button" class="link-btn" @click="triggerPromptKeyImport">
                    {{ t('app.importKeyFile') }}
                  </button>
                </div>
                <textarea
                  id="prompt-key"
                  ref="credentialPromptInput"
                  v-model="credentialPrompt.privateKey"
                  class="key-input"
                  rows="3"
                  autocomplete="off"
                  spellcheck="false"
                  :placeholder="t('app.keyPlaceholder')"
                  @input="credentialPromptError = ''"
                />
              </div>
              <div class="full">
                <label class="f" for="prompt-passphrase">{{ t('app.passphraseLabel') }}</label>
                <input
                  id="prompt-passphrase"
                  v-model="credentialPrompt.keyPassphrase"
                  type="password"
                  autocomplete="off"
                  maxlength="4096"
                  :placeholder="t('app.passphrasePlaceholder')"
                  @input="credentialPromptError = ''"
                />
              </div>
            </template>
            <label class="chk full">
              <input v-model="credentialPrompt.saveMemory" type="checkbox" />
              {{ t('app.saveCredentialMemory') }}
            </label>
          </div>
          <input
            ref="credentialPromptKeyFileInput"
            class="file-input"
            type="file"
            accept=".pem,.key,.ppk,.txt,text/plain"
            aria-hidden="true"
            tabindex="-1"
            @change="onPromptKeyFileSelected"
          />
          <p v-if="credentialPromptError" class="form-error" role="alert">
            {{ credentialPromptError }}
          </p>
          <div class="foot">
            <button type="button" @click="closeCredentialPrompt">{{ t('common.cancel') }}</button>
            <button type="submit" class="primary" :disabled="credentialPromptBusy">
              {{ t('app.connect') }}
            </button>
          </div>
        </form>
      </div>
    </div>
  </div>
</template>

<style scoped>
.app-shell {
  display: flex;
  flex-direction: column;
  height: 100vh;
  height: 100dvh;
  overflow: hidden;
  background: var(--bg);
  color: var(--fg);
  position: relative;
}
.app-header {
  height: 54px;
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 0 16px;
  background: var(--panel);
  border-bottom: 1px solid var(--line);
  flex-shrink: 0;
  min-width: 0;
}
.brand {
  display: flex;
  align-items: center;
  gap: 9px;
  font-weight: 700;
  font-size: 16px;
  flex-shrink: 0;
  max-width: 240px;
}
.brand-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.status {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 7px;
  color: var(--muted);
  font-size: 12px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.status .dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--muted);
  flex-shrink: 0;
}
.status[data-state='connected'] .dot {
  background: var(--ok);
  box-shadow: 0 0 0 3px rgba(22, 163, 74, 0.18);
}
.status[data-state='connecting'] .dot {
  background: var(--accent);
}
.status[data-state='disconnected'] .dot {
  background: var(--danger);
}
.header-actions {
  display: flex;
  gap: 6px;
  align-items: center;
  flex-shrink: 0;
}
.locale-select {
  width: auto;
  padding: 5px 6px;
  font-size: 12px;
  line-height: 1.5;
}
.file-input {
  display: none;
}
.mobile-only {
  display: none;
}
.body {
  position: relative;
  display: flex;
  flex: 1;
  min-height: 0;
  min-width: 0;
}
.sidebar {
  width: 290px;
  flex-shrink: 0;
  background: var(--panel);
  border-right: 1px solid var(--line);
  padding: 14px 12px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.sidebar-backdrop {
  display: none;
}
.workspace {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg);
}
.tab-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 10px 0;
  background: var(--panel);
  border-bottom: 1px solid var(--line);
  overflow-x: auto;
  flex-shrink: 0;
  scrollbar-width: thin;
}
.tab {
  display: flex;
  align-items: center;
  border: 1px solid transparent;
  border-bottom: none;
  border-radius: 8px 8px 0 0;
  flex-shrink: 0;
  max-width: 250px;
  font-size: 12px;
}
.tab:hover {
  background: var(--hover);
}
.tab.active {
  background: var(--bg);
  border-color: var(--line);
  box-shadow: inset 0 2px 0 var(--accent);
}
.tab-main {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 7px 4px 7px 12px;
  border: none;
  border-radius: 0;
  background: transparent;
  color: var(--fg);
  font-size: 12px;
  min-width: 0;
}
.tab-main:hover:not(:disabled) {
  background: transparent;
}
.status-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--muted);
  flex-shrink: 0;
}
.status-dot[data-state='connected'] {
  background: var(--ok);
}
.status-dot[data-state='connecting'] {
  background: var(--accent);
}
.status-dot[data-state='disconnected'] {
  background: var(--danger);
}
.tab-title {
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 110px;
}
.tab-target {
  color: var(--muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 120px;
}
.tab-close {
  border: none;
  background: none;
  padding: 0 6px;
  color: var(--muted);
  font-size: 15px;
  line-height: 1;
  border-radius: 5px;
  align-self: stretch;
}
.tab-close:hover:not(:disabled) {
  color: var(--fg);
  background: transparent;
}
.tab-count {
  margin-left: auto;
  align-self: center;
  font-size: 11px;
  color: var(--muted);
  padding: 0 6px;
  flex-shrink: 0;
}
.stage {
  flex: 1;
  position: relative;
  min-height: 0;
  min-width: 0;
  background: var(--bg);
  overflow: hidden;
}
.terminal-slot {
  position: absolute;
  inset: 0;
}
.workspace-empty {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  text-align: center;
  padding: 24px;
  color: var(--muted);
}
.empty-icon {
  width: 68px;
  height: 68px;
  border-radius: 20px;
  background: var(--accent-soft);
  color: var(--accent);
  display: grid;
  place-items: center;
  font:
    700 26px ui-monospace,
    Consolas,
    monospace;
  margin-bottom: 10px;
}
.workspace-empty h2 {
  margin: 0;
  color: var(--fg);
  font-size: 19px;
}
.workspace-empty p {
  margin: 0;
  font-size: 13px;
  max-width: 460px;
  line-height: 1.6;
}
.empty-cta {
  margin: 14px 0 6px;
  padding: 9px 22px;
  border-radius: 10px;
}
.app-footer {
  padding: 5px 16px;
  font-size: 11px;
  color: var(--muted);
  background: var(--panel);
  border-top: 1px solid var(--line);
  flex-shrink: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.overlay {
  position: fixed;
  inset: 0;
  background: rgba(15, 23, 42, 0.45);
  display: flex;
  align-items: flex-start;
  justify-content: center;
  padding-top: 9vh;
  z-index: 30;
}
.modal {
  width: min(560px, 92vw);
  max-height: 84vh;
  overflow-y: auto;
  background: var(--panel);
  border-radius: 16px;
  box-shadow: var(--shadow);
  padding: 22px;
  animation: pop 0.16s ease;
}
@keyframes pop {
  from {
    transform: translateY(8px);
    opacity: 0;
  }
}
.modal h3 {
  margin: 0 0 16px;
  font-size: 17px;
}
.credential-prompt-desc {
  margin: -8px 0 14px;
  color: var(--muted);
  font-size: 12px;
  line-height: 1.5;
}
.grid {
  display: grid;
  grid-template-columns: 1fr 90px;
  gap: 10px;
}
.grid .full {
  grid-column: 1 / -1;
}
label.f {
  display: block;
  font-size: 12px;
  color: var(--muted);
  margin-bottom: 4px;
}
.seg {
  display: flex;
  background: var(--bg);
  border: 1px solid var(--line);
  border-radius: 8px;
  padding: 3px;
}
.seg button {
  flex: 1;
  border: none;
  background: none;
  padding: 5px;
  color: var(--muted);
  border-radius: 6px;
}
.seg button:hover:not(:disabled) {
  background: transparent;
  color: var(--fg);
}
.seg button.on {
  background: var(--panel);
  color: var(--fg);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.12);
  font-weight: 600;
}
.field-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.field-head .f {
  margin-bottom: 4px;
}
.link-btn {
  border: none;
  background: transparent;
  color: var(--accent);
  padding: 0 0 4px;
  font-size: 12px;
  border-radius: 4px;
}
.link-btn:hover:not(:disabled) {
  background: transparent;
  text-decoration: underline;
}
.key-input {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  white-space: pre;
  resize: vertical;
}
.form-hint {
  margin: -4px 0 0;
  font-size: 12px;
  color: var(--muted);
}
.credential-options {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 14px;
  margin-top: 2px;
}
.chk {
  display: flex;
  gap: 8px;
  align-items: center;
  font-size: 12px;
  color: var(--muted);
  cursor: pointer;
}
.chk input {
  width: auto;
}
.credential-hint {
  font-size: 12px;
  color: var(--muted);
}
.saved-tag {
  border: 1px solid var(--accent);
  color: var(--accent);
  border-radius: 999px;
  padding: 0 8px;
  font-size: 11px;
}
.memory-suffix {
  color: var(--danger);
}
.form-error {
  margin: 12px 0 0;
  padding: 8px 10px;
  border-radius: 8px;
  background: rgba(220, 38, 38, 0.1);
  color: var(--danger);
  font-size: 12px;
  line-height: 1.5;
}
.foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 18px;
}
.toast {
  position: fixed;
  top: 64px;
  left: 50%;
  transform: translateX(-50%);
  max-width: min(90vw, 560px);
  padding: 8px 16px;
  border-radius: 10px;
  background: var(--fg);
  color: var(--bg);
  font-size: 13px;
  box-shadow: var(--shadow);
  z-index: 40;
  pointer-events: none;
}
.toast.error {
  background: var(--danger);
  color: #ffffff;
}
.toast-enter-active,
.toast-leave-active {
  transition:
    opacity 0.2s,
    transform 0.2s;
}
.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translate(-50%, -20px);
}
.toast-enter-to,
.toast-leave-from {
  opacity: 1;
  transform: translate(-50%, 0);
}
@media (max-width: 860px) {
  .mobile-only {
    display: inline-block;
  }
  .sidebar {
    position: absolute;
    z-index: 20;
    top: 0;
    bottom: 0;
    left: 0;
    width: min(84vw, 300px);
    transform: translateX(-105%);
    transition: transform 0.16s ease;
    box-shadow: 0 0 24px rgba(15, 23, 42, 0.25);
  }
  .sidebar.open {
    transform: translateX(0);
  }
  .sidebar-backdrop {
    display: block;
    position: absolute;
    inset: 0;
    z-index: 10;
    background: rgba(15, 23, 42, 0.35);
  }
}
@media (max-width: 520px) {
  .app-header {
    flex-wrap: wrap;
    height: auto;
    padding: 8px 10px;
    gap: 6px;
  }
  .status {
    flex: 1 1 100%;
    order: 3;
  }
  .header-actions {
    margin-left: auto;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .header-actions button {
    padding: 5px 8px;
    font-size: 12px;
  }
  .app-footer {
    display: none;
  }
  .overlay {
    padding: 12px;
    padding-top: 5vh;
  }
  .modal {
    padding: 18px;
    width: 100%;
  }
}
</style>
