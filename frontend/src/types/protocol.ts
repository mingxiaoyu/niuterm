/** Mirrors src/protocol/mod.rs on the Rust backend. */

export type AuthMethod = 'password' | 'key'

export interface ConnectionConfig {
  id: string
  name: string
  host: string
  port: number
  username: string
  authMethod: AuthMethod
  hasPassword: boolean
  hasPrivateKey: boolean
  /** Locked connections cannot be renamed, edited, deleted or overwritten by import. */
  locked: boolean
  createdAt: number
  updatedAt: number
}

/** Write-only credential fields accepted by PUT /api/connections. */
export interface ConnectionCredentialInput {
  password?: string
  privateKey?: string
  keyPassphrase?: string
  clearCredential?: boolean
}

/** Whitelisted, secret-free connection fields used for JSON import/export. */
export interface ConnectionExportItem {
  name: string
  host: string
  port: number
  username: string
  locked?: boolean
}

export interface ConnectionExportFile {
  format: 'niuterm.connections'
  version: 1
  exportedAt: string
  connections: ConnectionExportItem[]
}

export type ClientMessage =
  | {
      type: 'hello'
      host: string
      port: number
      username: string
      cols: number
      rows: number
      px_w: number
      px_h: number
      connection_id?: string
      auth_method?: AuthMethod
      password?: string
      private_key?: string
      key_passphrase?: string
    }
  | { type: 'input'; bytes: number[] }
  | { type: 'ack'; seq: number }
  | { type: 'resize'; cols: number; rows: number; px_w: number; px_h: number }
  | { type: 'auth_response'; value: string }
  | { type: 'renew' }

export type ServerMessage =
  | { type: 'ready'; session_id: string }
  | { type: 'output'; seq: number; bytes: number[] }
  | { type: 'auth_prompt'; prompt: string; echo: boolean }
  | { type: 'keepalive'; renew_hint: boolean }
  | { type: 'close'; reason: string }

export const LIMITS = {
  maxTabs: 6,
  maxConnections: 30,
  maxImportBytes: 64 * 1024,
  maxHostLen: 255,
  maxUsernameLen: 128,
  maxNameLen: 64,
  maxInputFrame: 16 * 1024,
  maxPrivateKeyLen: 32 * 1024,
  maxAuthResponseLen: 4096,
} as const
