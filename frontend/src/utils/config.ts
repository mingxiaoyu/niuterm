import { LIMITS } from '@/types/protocol'
import { t } from '@/i18n'
import type { ConnectionConfig, ConnectionExportFile, ConnectionExportItem } from '@/types/protocol'
import { validateTarget } from '@/utils/target'

export interface ImportedConnection {
  name: string
  host: string
  port: number
  username: string
  locked: boolean
}

export function downloadText(filename: string, content: string, mime = 'text/plain;charset=utf-8'): void {
  const blob = new Blob([content], { type: mime })
  const url = URL.createObjectURL(blob)
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = filename
  anchor.rel = 'noopener'
  document.body.appendChild(anchor)
  anchor.click()
  anchor.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

function safeFilePart(value: string): string {
  return value.replace(/[^A-Za-z0-9._-]+/g, '_').slice(0, 40) || 'connection'
}

/** Build the export payload. Never includes passwords or key material. */
export function buildExport(items: ConnectionConfig[]): ConnectionExportFile {
  const connections: ConnectionExportItem[] = items.map((item) => ({
    name: item.name,
    host: item.host,
    port: item.port,
    username: item.username,
    locked: item.locked,
  }))
  return {
    format: 'niuterm.connections',
    version: 1,
    exportedAt: new Date().toISOString(),
    connections,
  }
}

export function exportConnectionsFile(items: ConnectionConfig[]): void {
  const payload = buildExport(items)
  const stamp = new Date().toISOString().slice(0, 10)
  downloadText(
    `niuterm-connections-${stamp}.json`,
    `${JSON.stringify(payload, null, 2)}\n`,
    'application/json;charset=utf-8',
  )
}

function sanitizeName(raw: unknown, fallbackHost: string): string {
  const value = typeof raw === 'string' ? raw.trim() : ''
  return (value || fallbackHost).slice(0, LIMITS.maxNameLen)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/**
 * Parse an import file. Only JSON, at most 64 KiB and 30 entries, no
 * password/key fields are ever read; imported connections default to password
 * auth. Throws `Error` with a user-facing message.
 */
export function parseImportText(text: string): ImportedConnection[] {
  const bytes = new TextEncoder().encode(text).length
  if (bytes > LIMITS.maxImportBytes) {
    throw new Error(t('cfg.tooBig'))
  }
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch {
    throw new Error(t('cfg.invalidJson'))
  }

  let rawList: unknown
  if (Array.isArray(parsed)) {
    rawList = parsed
  } else if (isRecord(parsed)) {
    if (parsed.format !== undefined && parsed.format !== 'niuterm.connections') {
      throw new Error(t('cfg.notNiuterm'))
    }
    if (parsed.version !== undefined && parsed.version !== 1) {
      throw new Error(t('cfg.unsupportedVersion'))
    }
    rawList = parsed.connections
  } else {
    throw new Error(t('cfg.invalidFormat'))
  }

  if (!Array.isArray(rawList)) {
    throw new Error(t('cfg.missingConnections'))
  }
  if (rawList.length > LIMITS.maxConnections) {
    throw new Error(t('cfg.tooManyEntries', { max: LIMITS.maxConnections }))
  }

  const result: ImportedConnection[] = []
  for (const entry of rawList) {
    if (!isRecord(entry)) {
      throw new Error(t('cfg.invalidEntry'))
    }
    const port = typeof entry.port === 'number' ? entry.port : Number(entry.port)
    const target = validateTarget(
      typeof entry.host === 'string' ? entry.host : '',
      port,
      typeof entry.username === 'string' ? entry.username : '',
    )
    if (!target.ok) {
      throw new Error(t('cfg.invalidEntryDetail', { error: target.error }))
    }
    result.push({
      name: sanitizeName(entry.name, target.host),
      host: target.host,
      port: target.port,
      username: target.username,
      locked: entry.locked === true,
    })
  }
  return result
}

export function exportTerminalText(name: string, lines: string[]): void {
  const stamp = new Date().toISOString().replace(/[:T]/g, '-').slice(0, 19)
  downloadText(`niuterm-${safeFilePart(name)}-${stamp}.txt`, `${lines.join('\n')}\n`)
}
