import { defineStore } from 'pinia'
import { t } from '@/i18n'
import { LIMITS } from '@/types/protocol'
import type { AuthMethod, ConnectionConfig } from '@/types/protocol'
import { newId } from '@/utils/id'

export type TabStatus = 'connecting' | 'connected' | 'disconnected'
export type ThemeMode = 'light' | 'dark'

export interface OneTimeCredential {
  password?: string
  privateKey?: string
  keyPassphrase?: string
}

export interface TerminalTab {
  id: string
  connectionId: string
  title: string
  host: string
  port: number
  username: string
  authMethod: AuthMethod
  /** One-time credentials from the connect form; never persisted. */
  password?: string
  privateKey?: string
  keyPassphrase?: string
  status: TabStatus
  detail: string
  sessionId: string | null
}

const THEME_KEY = 'niuterm.theme'

function loadTheme(): ThemeMode {
  try {
    return localStorage.getItem(THEME_KEY) === 'dark' ? 'dark' : 'light'
  } catch {
    return 'light'
  }
}

export interface AddTabResult {
  ok: true
  tab: TerminalTab
}
export interface AddTabError {
  ok: false
  error: string
}

export const useTerminalStore = defineStore('terminal', {
  state: () => ({
    tabs: [] as TerminalTab[],
    activeTabId: null as string | null,
    theme: loadTheme() as ThemeMode,
  }),
  getters: {
    activeTab(state): TerminalTab | null {
      return state.tabs.find((tab) => tab.id === state.activeTabId) ?? null
    },
    atTabLimit(state): boolean {
      return state.tabs.length >= LIMITS.maxTabs
    },
  },
  actions: {
    addTab(connection: ConnectionConfig, credential?: OneTimeCredential): AddTabResult | AddTabError {
      const existing = this.tabs.find((tab) => tab.connectionId === connection.id)
      if (existing) {
        this.activeTabId = existing.id
        return { ok: true, tab: existing }
      }
      if (this.tabs.length >= LIMITS.maxTabs) {
        return { ok: false, error: t('errors.maxTabs', { max: LIMITS.maxTabs }) }
      }
      const tab: TerminalTab = {
        id: newId(),
        connectionId: connection.id,
        title: connection.name,
        host: connection.host,
        port: connection.port,
        username: connection.username,
        authMethod: connection.authMethod,
        ...(credential?.password ? { password: credential.password } : {}),
        ...(credential?.privateKey ? { privateKey: credential.privateKey } : {}),
        ...(credential?.keyPassphrase ? { keyPassphrase: credential.keyPassphrase } : {}),
        status: 'connecting',
        detail: '',
        sessionId: null,
      }
      this.tabs.push(tab)
      this.activeTabId = tab.id
      return { ok: true, tab }
    },
    closeTab(id: string): void {
      const index = this.tabs.findIndex((tab) => tab.id === id)
      if (index < 0) return
      this.tabs.splice(index, 1)
      if (this.activeTabId === id) {
        const next = this.tabs[index] ?? this.tabs[index - 1] ?? null
        this.activeTabId = next?.id ?? null
      }
    },
    setActive(id: string): void {
      if (this.tabs.some((tab) => tab.id === id)) {
        this.activeTabId = id
      }
    },
    closeAll(): void {
      this.tabs = []
      this.activeTabId = null
    },
    updateStatus(id: string, status: TabStatus, detail = '', sessionId: string | null = null): void {
      const tab = this.tabs.find((item) => item.id === id)
      if (!tab) return
      tab.status = status
      tab.detail = detail
      if (sessionId !== null) tab.sessionId = sessionId
    },
    toggleTheme(): void {
      this.theme = this.theme === 'light' ? 'dark' : 'light'
      try {
        localStorage.setItem(THEME_KEY, this.theme)
      } catch {
        // Ignore storage failures; theme still applies for this session.
      }
    },
  },
})
