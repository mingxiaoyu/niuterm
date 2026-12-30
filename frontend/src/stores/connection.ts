import { defineStore } from 'pinia'
import { locale, t } from '@/i18n'
import { localizeServerText } from '@/i18n/server'
import { LIMITS } from '@/types/protocol'
import type { AuthMethod, ConnectionConfig, ConnectionCredentialInput } from '@/types/protocol'
import { appUrl, pageHeaders, responseError, responseJson } from '@/utils/api'
import { parseImportText, buildExport } from '@/utils/config'
import { newId } from '@/utils/id'
import { connectionKey, normalizeHost, validateTarget } from '@/utils/target'

const LEGACY_STORAGE_KEYS = ['niuterm.connections.v1', 'niuterm.connections.v1.server']

export type SortBy = 'name' | 'host' | 'recent'

function sanitizeAuthMethod(raw: unknown): AuthMethod {
  return raw === 'key' ? 'key' : 'password'
}

function sanitizeStoredItem(raw: unknown): ConnectionConfig | null {
  if (typeof raw !== 'object' || raw === null) return null
  const item = raw as Record<string, unknown>
  const port = typeof item.port === 'number' ? item.port : Number(item.port)
  const target = validateTarget(
    typeof item.host === 'string' ? item.host : '',
    port,
    typeof item.username === 'string' ? item.username : '',
  )
  if (!target.ok) return null
  const now = Date.now()
  return {
    id: typeof item.id === 'string' && item.id ? item.id : newId(),
    name: sanitizeName(item.name, target.host),
    host: target.host,
    port: target.port,
    username: target.username,
    authMethod: sanitizeAuthMethod(item.authMethod),
    hasPassword: item.hasPassword === true,
    hasPrivateKey: item.hasPrivateKey === true,
    locked: item.locked === true,
    createdAt: typeof item.createdAt === 'number' ? item.createdAt : now,
    updatedAt: typeof item.updatedAt === 'number' ? item.updatedAt : now,
  }
}

function sanitizeStoredItems(raw: unknown): ConnectionConfig[] {
  if (!Array.isArray(raw)) return []
  const seenIds = new Set<string>()
  const seenTargets = new Set<string>()
  const out: ConnectionConfig[] = []
  for (const entry of raw) {
    const item = sanitizeStoredItem(entry)
    if (!item) continue
    const targetKey = connectionKey(item.host, item.port, item.username)
    if (seenTargets.has(targetKey)) continue
    if (seenIds.has(item.id)) item.id = newId()
    seenIds.add(item.id)
    seenTargets.add(targetKey)
    out.push(item)
    if (out.length >= LIMITS.maxConnections) break
  }
  return out
}

function sanitizeName(raw: unknown, fallback: string): string {
  const value = typeof raw === 'string' ? raw.trim() : ''
  return (value || fallback).slice(0, LIMITS.maxNameLen)
}

function clearLegacyStorage(): void {
  try {
    for (const key of LEGACY_STORAGE_KEYS) localStorage.removeItem(key)
  } catch {
    // Ignore storage failures.
  }
}

export interface ConnectionInput {
  name?: string
  host: string
  port: number
  username: string
  authMethod?: AuthMethod
  password?: string
  privateKey?: string
  keyPassphrase?: string
  /** When false, typed credentials are used for this connect only. Defaults to true. */
  saveCredential?: boolean
  clearCredential?: boolean
}

function credentialFor(input: ConnectionInput, authMethod: AuthMethod): ConnectionCredentialInput | undefined {
  if (input.clearCredential) return { clearCredential: true }
  if (input.saveCredential === false) return undefined
  if (authMethod === 'password') {
    return input.password ? { password: input.password } : undefined
  }
  const privateKey = input.privateKey?.trim()
  if (!privateKey) return undefined
  return {
    privateKey,
    ...(input.keyPassphrase ? { keyPassphrase: input.keyPassphrase } : {}),
  }
}

export type MutationResult = { ok: true; config: ConnectionConfig } | { ok: false; error: string }

export type SimpleResult = { ok: true } | { ok: false; error: string }

export type ForgetHostKeyResult = { ok: true; cleared: boolean } | { ok: false; error: string }

export interface ImportSummary {
  added: number
  skipped: number
}

type PersistResult = { ok: true; items: ConnectionConfig[] } | { ok: false; error: string }

let mutationQueue: Promise<void> = Promise.resolve()

/** Serialize mutations so concurrent saves cannot overwrite each other. */
function enqueue<T>(task: () => Promise<T>): Promise<T> {
  const run = mutationQueue.then(task, task)
  mutationQueue = run.then(
    () => undefined,
    () => undefined,
  )
  return run
}

/** Connection metadata; saved credentials live only on the server, encrypted. */
export const useConnectionStore = defineStore('connections', {
  state: () => ({
    items: [] as ConnectionConfig[],
    activeId: null as string | null,
    search: '',
    sortBy: 'name' as SortBy,
    selectedId: null as string | null,
    loaded: false,
    offline: false,
  }),
  getters: {
    filtered(state): ConnectionConfig[] {
      const keyword = state.search.trim().toLowerCase()
      const filtered = keyword
        ? state.items.filter((item) =>
            [item.name, item.host, item.username, String(item.port)].join(' ').toLowerCase().includes(keyword),
          )
        : [...state.items]
      const sorted = [...filtered]
      if (state.sortBy === 'name') {
        sorted.sort((a, b) => a.name.localeCompare(b.name, locale.value, { numeric: true }))
      } else if (state.sortBy === 'host') {
        sorted.sort((a, b) => `${a.host}:${a.port}`.localeCompare(`${b.host}:${b.port}`))
      } else {
        sorted.sort((a, b) => b.updatedAt - a.updatedAt)
      }
      return sorted
    },
    atLimit(state): boolean {
      return state.items.length >= LIMITS.maxConnections
    },
    findById(state) {
      return (id: string): ConnectionConfig | undefined => state.items.find((item) => item.id === id)
    },
    findByTarget(state) {
      return (host: string, port: number, username: string, excludeId?: string) => {
        const key = connectionKey(host, port, username)
        return state.items.find(
          (item) => item.id !== excludeId && connectionKey(item.host, item.port, item.username) === key,
        )
      }
    },
  },
  actions: {
    async getRemote(): Promise<ConnectionConfig[]> {
      const resp = await fetch(appUrl('api/connections'), {
        headers: pageHeaders(),
        credentials: 'same-origin',
        cache: 'no-store',
      })
      if (!resp.ok) {
        throw new Error(await responseError(resp, `HTTP ${resp.status}`))
      }
      const data = await responseJson<{ connections?: unknown }>(resp, t('errors.readConnections'))
      if (!Array.isArray(data.connections)) throw new Error(t('errors.badResponse'))
      return sanitizeStoredItems(data.connections)
    },

    async putRemote(
      items: ConnectionConfig[],
      credentials: Record<string, ConnectionCredentialInput> = {},
    ): Promise<ConnectionConfig[]> {
      const connections = items.map((item) => {
        const credential = credentials[item.id]
        return credential ? { ...item, ...credential } : item
      })
      const resp = await fetch(appUrl('api/connections'), {
        method: 'PUT',
        headers: { ...pageHeaders(), 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        cache: 'no-store',
        body: JSON.stringify({ connections }),
      })
      if (!resp.ok) {
        throw new Error(await responseError(resp, `HTTP ${resp.status}`))
      }
      const data = await responseJson<{ connections?: unknown }>(resp, t('errors.saveConnections'))
      if (!Array.isArray(data.connections)) throw new Error(t('errors.badResponse'))
      return sanitizeStoredItems(data.connections)
    },

    async persist(
      next: ConnectionConfig[],
      credentials: Record<string, ConnectionCredentialInput> = {},
    ): Promise<PersistResult> {
      try {
        const stored = await this.putRemote(next, credentials)
        this.offline = false
        return { ok: true, items: stored }
      } catch (err) {
        const message = err instanceof Error ? localizeServerText(err.message) : t('errors.unknown')
        return { ok: false, error: t('errors.saveToServer', { message }) }
      }
    },

    /**
     * Load saved connections from the server (shared across browsers/computers).
     * The server is the single source of truth: clearing it on uninstall must
     * not resurrect stale browser localStorage data on the next open.
     */
    hydrate(): Promise<boolean> {
      return enqueue(async () => {
        clearLegacyStorage()
        try {
          const remote = await this.getRemote()
          this.items = remote
          this.offline = false
          this.loaded = true
          return true
        } catch {
          this.items = []
          this.offline = true
          this.loaded = true
          return false
        }
      })
    },

    add(input: ConnectionInput): Promise<MutationResult> {
      return enqueue(async () => {
        const target = validateTarget(input.host, input.port, input.username)
        if (!target.ok) return { ok: false, error: target.error }
        if (this.items.length >= LIMITS.maxConnections) {
          return {
            ok: false,
            error: t('errors.maxConnections', { max: LIMITS.maxConnections }),
          }
        }
        if (this.findByTarget(target.host, target.port, target.username)) {
          return { ok: false, error: t('errors.duplicateTarget') }
        }
        const now = Date.now()
        const authMethod = input.authMethod ?? 'password'
        const config: ConnectionConfig = {
          id: newId(),
          name: sanitizeName(input.name, target.host),
          host: target.host,
          port: target.port,
          username: target.username,
          authMethod,
          hasPassword: false,
          hasPrivateKey: false,
          locked: false,
          createdAt: now,
          updatedAt: now,
        }
        const credential = credentialFor(input, authMethod)
        const result = await this.persist([...this.items, config], credential ? { [config.id]: credential } : {})
        if (!result.ok) return { ok: false, error: result.error }
        this.items = result.items
        return { ok: true, config: this.items.find((item) => item.id === config.id) ?? config }
      })
    },

    update(id: string, input: ConnectionInput): Promise<MutationResult> {
      return enqueue(async () => {
        const index = this.items.findIndex((item) => item.id === id)
        if (index < 0) return { ok: false, error: t('errors.connectionNotFound') }
        const current = this.items[index]
        if (current.locked) return { ok: false, error: t('conn.lockedFlash') }
        const target = validateTarget(input.host, input.port, input.username)
        if (!target.ok) return { ok: false, error: target.error }
        if (this.findByTarget(target.host, target.port, target.username, id)) {
          return { ok: false, error: t('errors.duplicateTarget') }
        }
        const authMethod = input.authMethod ?? current.authMethod
        const updated: ConnectionConfig = {
          ...current,
          name: sanitizeName(input.name, target.host),
          host: target.host,
          port: target.port,
          username: target.username,
          authMethod,
          updatedAt: Date.now(),
        }
        const credential = credentialFor(input, authMethod)
        const next = [...this.items]
        next[index] = updated
        const result = await this.persist(next, credential ? { [id]: credential } : {})
        if (!result.ok) return { ok: false, error: result.error }
        this.items = result.items
        return { ok: true, config: this.items.find((item) => item.id === id) ?? updated }
      })
    },

    saveCredentialInMemory(id: string, input: ConnectionInput): Promise<MutationResult> {
      return enqueue(async () => {
        const current = this.items.find((item) => item.id === id)
        if (!current) return { ok: false, error: t('errors.connectionNotFound') }
        const authMethod = current.authMethod
        const credential = credentialFor({ ...input, authMethod, clearCredential: false }, authMethod)
        if (!credential) return { ok: true, config: current }
        const result = await this.persist(this.items, { [id]: credential })
        if (!result.ok) return { ok: false, error: result.error }
        this.items = result.items
        return { ok: true, config: this.items.find((item) => item.id === id) ?? current }
      })
    },

    clearAllMemoryCredentials(): void {
      if (!this.items.length) return
      this.items = this.items.map((item) => ({
        ...item,
        hasPassword: false,
        hasPrivateKey: false,
      }))
      const connections = this.items.map((item) => ({ ...item, clearCredential: true }))
      void fetch(appUrl('api/connections'), {
        method: 'PUT',
        headers: { ...pageHeaders(), 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        cache: 'no-store',
        keepalive: true,
        body: JSON.stringify({ connections }),
      }).catch(() => undefined)
    },

    rename(id: string, rawName: string): Promise<MutationResult> {
      return enqueue(async () => {
        const index = this.items.findIndex((item) => item.id === id)
        if (index < 0) return { ok: false, error: t('errors.connectionNotFound') }
        const current = this.items[index]
        if (current.locked) return { ok: false, error: t('conn.lockedFlash') }
        const name = sanitizeName(rawName, current.host)
        if (name === current.name) return { ok: true, config: current }
        const updated: ConnectionConfig = { ...current, name, updatedAt: Date.now() }
        const next = [...this.items]
        next[index] = updated
        const result = await this.persist(next)
        if (!result.ok) return { ok: false, error: result.error }
        this.items = result.items
        return { ok: true, config: this.items.find((item) => item.id === id) ?? updated }
      })
    },

    toggleLock(id: string): Promise<SimpleResult> {
      return enqueue(async () => {
        const index = this.items.findIndex((item) => item.id === id)
        if (index < 0) return { ok: false, error: t('errors.connectionNotFound') }
        const current = this.items[index]
        const updated: ConnectionConfig = {
          ...current,
          locked: !current.locked,
          updatedAt: Date.now(),
        }
        const next = [...this.items]
        next[index] = updated
        const result = await this.persist(next)
        if (!result.ok) return { ok: false, error: result.error }
        this.items = result.items
        return { ok: true }
      })
    },

    remove(id: string): Promise<SimpleResult> {
      return enqueue(async () => {
        const index = this.items.findIndex((item) => item.id === id)
        if (index < 0) return { ok: true }
        if (this.items[index].locked) return { ok: false, error: t('conn.lockedFlash') }
        const next = this.items.filter((item) => item.id !== id)
        const result = await this.persist(next)
        if (!result.ok) return { ok: false, error: result.error }
        this.items = result.items
        if (this.activeId === id) this.activeId = null
        if (this.selectedId === id) this.selectedId = null
        return { ok: true }
      })
    },

    async forgetHostKey(host: string, port: number): Promise<ForgetHostKeyResult> {
      try {
        const resp = await fetch(appUrl('api/host-keys/forget'), {
          method: 'POST',
          headers: { ...pageHeaders(), 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          cache: 'no-store',
          body: JSON.stringify({ host: normalizeHost(host), port }),
        })
        if (!resp.ok) {
          throw new Error(await responseError(resp, `HTTP ${resp.status}`))
        }
        const data = await responseJson<{ cleared?: unknown }>(resp, t('errors.clearFingerprint'))
        return { ok: true, cleared: data.cleared === true }
      } catch (err) {
        const message = err instanceof Error ? localizeServerText(err.message) : t('errors.unknown')
        return { ok: false, error: t('errors.clearFingerprintFailed', { message }) }
      }
    },

    exportJson(): string {
      return `${JSON.stringify(buildExport(this.items), null, 2)}\n`
    },

    importJson(text: string): Promise<ImportSummary> {
      return enqueue(async () => {
        const incoming = parseImportText(text)
        const existingKeys = new Set(this.items.map((item) => connectionKey(item.host, item.port, item.username)))
        const next = [...this.items]
        let added = 0
        let skipped = 0
        for (const entry of incoming) {
          const key = connectionKey(entry.host, entry.port, entry.username)
          if (existingKeys.has(key) || next.length >= LIMITS.maxConnections) {
            skipped += 1
            continue
          }
          const now = Date.now()
          next.push({
            id: newId(),
            name: entry.name,
            host: normalizeHost(entry.host),
            port: entry.port,
            username: entry.username,
            authMethod: 'password',
            hasPassword: false,
            hasPrivateKey: false,
            locked: entry.locked,
            createdAt: now,
            updatedAt: now,
          })
          existingKeys.add(key)
          added += 1
        }
        const result = await this.persist(next)
        if (!result.ok) throw new Error(result.error)
        this.items = result.items
        return { added, skipped }
      })
    },
  },
})
