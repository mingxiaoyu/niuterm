<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import { WebLinksAddon } from '@xterm/addon-web-links'
import { SearchAddon } from '@xterm/addon-search'
import '@xterm/xterm/css/xterm.css'
import { t } from '@/i18n'
import { localizeServerText } from '@/i18n/server'
import { LIMITS } from '@/types/protocol'
import type { ClientMessage, ServerMessage } from '@/types/protocol'
import type { TabStatus, TerminalTab, ThemeMode } from '@/stores/terminal'
import { appUrl, requestWsToken } from '@/utils/api'
import { exportTerminalText } from '@/utils/config'
import { formatTarget } from '@/utils/target'

const props = defineProps<{
  tab: TerminalTab
  active: boolean
  theme: ThemeMode
}>()

const emit = defineEmits<{
  status: [id: string, status: TabStatus, detail?: string, sessionId?: string | null]
}>()

const container = ref<HTMLDivElement | null>(null)
const searchInput = ref<HTMLInputElement | null>(null)
const searchOpen = ref(false)
const searchTerm = ref('')
const notice = ref('')
const authWaiting = ref(false)
const pasteBoxOpen = ref(false)
const pasteDraft = ref('')

const quickKeys: Array<{ label: string; data: string }> = [
  { label: 'Esc', data: '\x1b' },
  { label: 'Tab', data: '\t' },
  { label: 'Ctrl+C', data: '\x03' },
  { label: 'Ctrl+D', data: '\x04' },
  { label: 'Ctrl+L', data: '\x0c' },
  { label: '↑', data: '\x1b[A' },
  { label: '↓', data: '\x1b[B' },
  { label: '←', data: '\x1b[D' },
  { label: '→', data: '\x1b[C' },
]

const targetLabel = computed(() => formatTarget(props.tab.host, props.tab.port, props.tab.username))

let terminal: Terminal | null = null
let fitAddon: FitAddon | null = null
let searchAddon: SearchAddon | null = null
let observer: ResizeObserver | null = null
let disposers: Array<{ dispose(): void }> = []
let socket: WebSocket | null = null
let pendingPrompt: { echo: boolean; value: string } | null = null
let ready = false
let disposed = false
let connectSeq = 0
let lastSize = ''
let noticeTimer: number | undefined
const encoder = new TextEncoder()

function xtermTheme(theme: ThemeMode): Terminal['options']['theme'] {
  return {
    background: theme === 'dark' ? '#05080d' : '#0d1117',
    foreground: '#d1d5db',
    cursor: '#60a5fa',
    cursorAccent: theme === 'dark' ? '#05080d' : '#0d1117',
    selectionBackground: '#264f78',
  }
}

function showNotice(message: string): void {
  notice.value = message
  if (noticeTimer !== undefined) window.clearTimeout(noticeTimer)
  noticeTimer = window.setTimeout(() => {
    notice.value = ''
  }, 2400)
}

function send(message: ClientMessage): boolean {
  if (socket && socket.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify(message))
    return true
  }
  return false
}

function wsUrl(token: string): string {
  const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
  return `${protocol}//${window.location.host}${appUrl('ws')}?token=${encodeURIComponent(token)}`
}

function disconnect(): void {
  connectSeq += 1
  pendingPrompt = null
  authWaiting.value = false
  ready = false
  if (socket) {
    socket.onopen = null
    socket.onmessage = null
    socket.onerror = null
    socket.onclose = null
    socket.close()
    socket = null
  }
}

function sendResize(): void {
  const term = terminal
  if (!term || !ready) return
  const size = `${term.cols}x${term.rows}`
  if (size === lastSize) return
  lastSize = size
  send({
    type: 'resize',
    cols: term.cols,
    rows: term.rows,
    px_w: Math.round(term.cols * 9),
    px_h: Math.round(term.rows * 18),
  })
}

function sendInput(text: string): void {
  if (!text) return
  if (!socket || socket.readyState !== WebSocket.OPEN) {
    showNotice(t('term.notConnected'))
    return
  }
  const bytes = encoder.encode(text)
  for (let offset = 0; offset < bytes.length; offset += LIMITS.maxInputFrame) {
    const frame = bytes.subarray(offset, offset + LIMITS.maxInputFrame)
    if (!send({ type: 'input', bytes: Array.from(frame) })) return
  }
}

function handlePromptData(data: string): void {
  if (!pendingPrompt) return
  for (const ch of data) {
    if (ch === '\r' || ch === '\n') {
      terminal?.write('\r\n')
      const value = pendingPrompt.value
      pendingPrompt = null
      authWaiting.value = false
      send({ type: 'auth_response', value })
      return
    }
    if (ch === '\x7f' || ch === '\b') {
      const chars = Array.from(pendingPrompt.value)
      if (chars.length > 0) {
        chars.pop()
        pendingPrompt.value = chars.join('')
        if (pendingPrompt.echo) terminal?.write('\b \b')
      }
      continue
    }
    if (ch < ' ') continue
    pendingPrompt.value += ch
    if (pendingPrompt.echo) terminal?.write(ch)
  }
}

function handleServerMessage(message: ServerMessage): void {
  const term = terminal
  if (!term) return
  switch (message.type) {
    case 'output':
      term.write(new Uint8Array(message.bytes))
      send({ type: 'ack', seq: message.seq })
      break
    case 'auth_prompt':
      pendingPrompt = { echo: message.echo, value: '' }
      authWaiting.value = true
      term.write(localizeServerText(message.prompt))
      term.focus()
      break
    case 'ready':
      ready = true
      emit('status', props.tab.id, 'connected', '', message.session_id)
      term.write(`\r\n${t('term.connectedLine')}\r\n`)
      fitAddon?.fit()
      sendResize()
      term.focus()
      break
    case 'keepalive':
      if (message.renew_hint) send({ type: 'renew' })
      break
    case 'close': {
      const reason = localizeServerText(message.reason)
      term.write(`\r\n[${t('term.closed', { reason })}]\r\n`)
      disconnect()
      emit('status', props.tab.id, 'disconnected', reason)
      break
    }
  }
}

async function connect(): Promise<void> {
  const term = terminal
  if (!term) return
  disconnect()
  const seq = connectSeq
  term.reset()
  lastSize = ''
  term.write(`${t('term.connecting', { target: targetLabel.value })}\r\n`)
  emit('status', props.tab.id, 'connecting')

  const token = await requestWsToken()
  if (disposed || seq !== connectSeq) return
  if (!token) {
    const message = t('term.tokenFailed')
    term.write(`\r\n[error] ${message}\r\n`)
    emit('status', props.tab.id, 'disconnected', message)
    return
  }

  const ws = new WebSocket(wsUrl(token))
  socket = ws

  ws.onopen = () => {
    const hello: Extract<ClientMessage, { type: 'hello' }> = {
      type: 'hello',
      host: props.tab.host,
      port: props.tab.port,
      username: props.tab.username,
      cols: term.cols,
      rows: term.rows,
      px_w: Math.round(term.cols * 9),
      px_h: Math.round(term.rows * 18),
      connection_id: props.tab.connectionId,
      auth_method: props.tab.authMethod,
    }
    if (props.tab.password) hello.password = props.tab.password
    if (props.tab.privateKey) hello.private_key = props.tab.privateKey
    if (props.tab.keyPassphrase) hello.key_passphrase = props.tab.keyPassphrase
    send(hello)
  }

  ws.onmessage = (event: MessageEvent) => {
    if (typeof event.data !== 'string') return
    try {
      handleServerMessage(JSON.parse(event.data) as ServerMessage)
    } catch {
      // Ignore malformed frames.
    }
  }

  ws.onerror = () => {
    const message = t('term.wsFailed')
    term.write(`\r\n[error] ${message}\r\n`)
    emit('status', props.tab.id, 'disconnected', t('term.wsError'))
  }

  ws.onclose = () => {
    if (socket === ws) {
      socket = null
      pendingPrompt = null
      authWaiting.value = false
      ready = false
      emit('status', props.tab.id, 'disconnected')
    }
  }
}

function feedText(raw: string): void {
  if (pendingPrompt) {
    const clean = raw.replace(/[\r\n]+/g, '')
    if (clean) handlePromptData(clean)
    return
  }
  sendInput(raw.replace(/\r?\n/g, '\r'))
}

function fallbackCopy(text: string): void {
  const area = document.createElement('textarea')
  area.value = text
  area.style.position = 'fixed'
  area.style.opacity = '0'
  document.body.appendChild(area)
  area.select()
  let ok = false
  try {
    ok = document.execCommand('copy')
  } catch {
    ok = false
  }
  area.remove()
  showNotice(ok ? t('term.copied') : t('term.copyFailed'))
}

async function copySelection(): Promise<void> {
  const text = terminal?.getSelection() ?? ''
  if (!text) {
    showNotice(t('term.noSelection'))
    return
  }
  try {
    await navigator.clipboard.writeText(text)
    showNotice(t('term.copied'))
  } catch {
    fallbackCopy(text)
  }
}

async function pasteClipboard(): Promise<void> {
  try {
    const text = await navigator.clipboard.readText()
    if (!text) {
      showNotice(t('term.clipboardEmpty'))
      return
    }
    feedText(text)
    terminal?.focus()
  } catch {
    pasteDraft.value = ''
    pasteBoxOpen.value = true
    showNotice(t('term.pastePrompt'))
  }
}

function submitPaste(): void {
  if (!pasteDraft.value) return
  feedText(pasteDraft.value)
  pasteDraft.value = ''
  pasteBoxOpen.value = false
  terminal?.focus()
}

function closePasteBox(): void {
  pasteDraft.value = ''
  pasteBoxOpen.value = false
}

function toggleSearch(): void {
  searchOpen.value = !searchOpen.value
  if (searchOpen.value) {
    void nextTick(() => searchInput.value?.focus())
  } else {
    searchTerm.value = ''
    terminal?.clearSelection()
  }
}

function runSearch(direction: 'next' | 'prev'): void {
  const term = terminal
  if (!searchAddon || !term || !searchTerm.value) return
  const found =
    direction === 'next'
      ? searchAddon.findNext(searchTerm.value, { caseSensitive: false })
      : searchAddon.findPrevious(searchTerm.value, { caseSensitive: false })
  if (!found) showNotice(t('term.noMatch'))
}

function exportContent(): void {
  const term = terminal
  if (!term) return
  const buffer = term.buffer.active
  const lines: string[] = []
  for (let i = 0; i < buffer.length; i += 1) {
    lines.push(buffer.getLine(i)?.translateToString(true) ?? '')
  }
  while (lines.length > 0 && lines[lines.length - 1] === '') lines.pop()
  if (lines.length === 0) {
    showNotice(t('term.empty'))
    return
  }
  exportTerminalText(props.tab.title, lines)
  showNotice(t('term.exported'))
}

function clearScreen(): void {
  terminal?.clear()
  terminal?.focus()
}

function sendQuick(data: string): void {
  if (authWaiting.value) return
  sendInput(data)
  terminal?.focus()
}

function applyTheme(theme: ThemeMode): void {
  if (terminal) terminal.options.theme = xtermTheme(theme)
}

watch(
  () => props.theme,
  (theme) => applyTheme(theme),
)

watch(
  () => props.active,
  async (active) => {
    if (!active) return
    await nextTick()
    window.requestAnimationFrame(() => {
      fitAddon?.fit()
      sendResize()
      terminal?.focus()
    })
  },
)

onMounted(() => {
  const host = container.value
  if (!host) return
  terminal = new Terminal({
    allowProposedApi: false,
    convertEol: false,
    cursorBlink: true,
    fontFamily: 'JetBrains Mono, Consolas, Menlo, monospace',
    fontSize: 14,
    lineHeight: 1.2,
    scrollback: 5000,
    theme: xtermTheme(props.theme),
  })
  fitAddon = new FitAddon()
  searchAddon = new SearchAddon()
  terminal.loadAddon(fitAddon)
  terminal.loadAddon(searchAddon)
  terminal.loadAddon(new WebLinksAddon())
  terminal.open(host)

  disposers.push(
    terminal.onData((data) => {
      if (pendingPrompt) {
        handlePromptData(data)
        return
      }
      sendInput(data)
    }),
  )

  disposers.push(
    terminal.onResize(() => {
      sendResize()
    }),
  )

  terminal.attachCustomKeyEventHandler((event) => {
    if (event.type !== 'keydown') return true
    if (event.isComposing) return true
    const ctrl = event.ctrlKey || event.metaKey
    const key = event.key.toLowerCase()
    if (ctrl && event.shiftKey && key === 'c') {
      event.preventDefault()
      void copySelection()
      return false
    }
    if (ctrl && event.shiftKey && key === 'v') {
      event.preventDefault()
      void pasteClipboard()
      return false
    }
    if (ctrl && event.shiftKey && key === 'f') {
      event.preventDefault()
      toggleSearch()
      return false
    }
    if (ctrl && event.shiftKey && key === 's') {
      event.preventDefault()
      exportContent()
      return false
    }
    return true
  })

  observer = new ResizeObserver(() => {
    if (props.active) fitAddon?.fit()
  })
  observer.observe(host)

  window.requestAnimationFrame(() => {
    fitAddon?.fit()
    void connect()
    terminal?.focus()
  })
})

onBeforeUnmount(() => {
  disposed = true
  disconnect()
  if (noticeTimer !== undefined) window.clearTimeout(noticeTimer)
  observer?.disconnect()
  for (const disposer of disposers) disposer.dispose()
  disposers = []
  terminal?.dispose()
  terminal = null
  fitAddon = null
  searchAddon = null
})
</script>

<template>
  <div class="pane" :class="{ active }">
    <div class="pane-toolbar">
      <span class="pane-target" :title="targetLabel">{{ targetLabel }}</span>
      <span class="pane-actions">
        <button type="button" @click="toggleSearch">{{ t('term.search') }}</button>
        <button type="button" @click="copySelection">{{ t('term.copy') }}</button>
        <button type="button" @click="pasteClipboard">{{ t('term.paste') }}</button>
        <button type="button" @click="exportContent">{{ t('term.export') }}</button>
        <button type="button" @click="clearScreen">{{ t('term.clear') }}</button>
      </span>
    </div>

    <div v-if="searchOpen" class="search-bar">
      <input
        ref="searchInput"
        v-model="searchTerm"
        type="search"
        :placeholder="t('term.searchPlaceholder')"
        :aria-label="t('term.searchAria')"
        @keydown.enter.prevent="runSearch('next')"
        @keydown.shift.enter.prevent="runSearch('prev')"
        @keydown.esc.prevent="toggleSearch()"
      />
      <button type="button" @click="runSearch('prev')">{{ t('term.prev') }}</button>
      <button type="button" @click="runSearch('next')">{{ t('term.next') }}</button>
      <button type="button" @click="toggleSearch()">{{ t('common.close') }}</button>
    </div>

    <div v-if="pasteBoxOpen" class="paste-bar">
      <textarea
        v-model="pasteDraft"
        rows="2"
        :placeholder="t('term.pastePlaceholder')"
        :aria-label="t('term.pasteAria')"
      />
      <button type="button" :disabled="!pasteDraft" @click="submitPaste">{{ t('term.send') }}</button>
      <button type="button" @click="closePasteBox">{{ t('common.cancel') }}</button>
    </div>

    <div v-if="authWaiting" class="auth-banner" role="status">
      {{ t('term.authBanner') }}
    </div>

    <div ref="container" class="terminal-host" />

    <div class="quick-keys" role="toolbar" :aria-label="t('term.quickKeysAria')">
      <button
        v-for="key in quickKeys"
        :key="key.label"
        type="button"
        :disabled="authWaiting"
        @click="sendQuick(key.data)"
      >
        {{ key.label }}
      </button>
    </div>

    <div v-if="notice" class="pane-notice" role="status">{{ notice }}</div>
  </div>
</template>

<style scoped>
.pane {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-width: 0;
  min-height: 0;
  background: var(--term);
  color: var(--term-fg);
}
.pane-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 10px;
  background: var(--term);
  border-bottom: 1px solid rgba(255, 255, 255, 0.08);
  min-height: 34px;
}
.pane-target {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font:
    12px ui-monospace,
    Consolas,
    'Cascadia Mono',
    monospace;
  color: #8b949e;
}
.pane-actions {
  display: flex;
  gap: 4px;
  flex-shrink: 0;
}
.pane-toolbar button,
.search-bar button,
.paste-bar button,
.quick-keys button {
  background: rgba(255, 255, 255, 0.06);
  color: var(--term-fg);
  border: 1px solid rgba(255, 255, 255, 0.1);
  border-radius: 6px;
  padding: 3px 8px;
  font-size: 12px;
  line-height: 1.4;
}
.pane-toolbar button:hover:not(:disabled),
.search-bar button:hover:not(:disabled),
.paste-bar button:hover:not(:disabled),
.quick-keys button:hover:not(:disabled) {
  background: rgba(255, 255, 255, 0.13);
  color: #ffffff;
}
.search-bar,
.paste-bar {
  display: flex;
  gap: 6px;
  align-items: center;
  flex-wrap: wrap;
  padding: 6px 10px;
  background: var(--term);
  border-bottom: 1px solid rgba(255, 255, 255, 0.08);
}
.search-bar input,
.paste-bar textarea {
  flex: 1;
  min-width: 120px;
  padding: 5px 9px;
  border: 1px solid rgba(255, 255, 255, 0.14);
  border-radius: 6px;
  background: rgba(255, 255, 255, 0.06);
  color: var(--term-fg);
  font: inherit;
  font-size: 13px;
}
.search-bar input::placeholder,
.paste-bar textarea::placeholder {
  color: #8b949e;
}
.paste-bar textarea {
  resize: vertical;
}
.auth-banner {
  padding: 5px 10px;
  font-size: 12px;
  background: var(--accent-soft);
  color: var(--accent-text);
  border-bottom: 1px solid rgba(255, 255, 255, 0.08);
}
.terminal-host {
  flex: 1;
  min-height: 0;
  min-width: 0;
  padding: 8px 12px 4px;
  overflow: hidden;
  background: var(--term);
}
.terminal-host :deep(.xterm) {
  height: 100%;
}
.terminal-host :deep(.xterm-viewport) {
  overflow-y: auto;
  scrollbar-width: thin;
}
.quick-keys {
  display: flex;
  gap: 6px;
  padding: 6px 10px;
  background: var(--term);
  border-top: 1px solid rgba(255, 255, 255, 0.08);
  overflow-x: auto;
  flex-shrink: 0;
  scrollbar-width: thin;
}
.quick-keys button {
  flex: 0 0 auto;
  min-width: 44px;
  padding: 4px 10px;
  font-family: ui-monospace, Consolas, monospace;
  user-select: none;
  -webkit-user-select: none;
}
.pane-notice {
  position: absolute;
  right: 12px;
  bottom: 52px;
  padding: 6px 12px;
  border-radius: 8px;
  background: rgba(17, 24, 39, 0.92);
  color: #f8fafc;
  font-size: 12px;
  pointer-events: none;
  z-index: 5;
  box-shadow: var(--shadow);
}
@media (max-width: 720px) {
  .pane-toolbar {
    flex-wrap: wrap;
  }
  .pane-actions {
    width: 100%;
    overflow-x: auto;
  }
}
</style>
