import { LIMITS } from '@/types/protocol'
import { t } from '@/i18n'

export type TargetValidation = { ok: true; host: string; port: number; username: string } | { ok: false; error: string }

const CONTROL_OR_SPACE = /[\s\u0000-\u001f\u007f]/
const HOST_CHARS = /^[A-Za-z0-9._-]+$/

/** Remove display brackets from an IPv6 literal. */
export function normalizeHost(raw: string): string {
  const host = raw.trim()
  const inner = host.startsWith('[') && host.endsWith(']') ? host.slice(1, -1) : host
  return inner.toLowerCase()
}

function isIpv6(literal: string): boolean {
  if (!literal.includes(':')) return false
  if (!/^[0-9A-Fa-f:.]+$/.test(literal)) return false
  try {
    // The URL parser performs strict IPv6 literal validation.
    new URL(`http://[${literal}]/`)
    return true
  } catch {
    return false
  }
}

/**
 * Mirror of backend `validate_target` in src/protocol/mod.rs.
 * Rejects `host:port` and `user@host` mixed input; accepts IPv4, IPv6
 * (bare or bracketed), DNS names and numeric-leading usernames.
 */
export function validateTarget(hostRaw: string, port: number, usernameRaw: string): TargetValidation {
  const host = hostRaw.trim()
  const username = usernameRaw.trim()
  if (!host) return { ok: false, error: t('val.hostRequired') }
  if (host.length > LIMITS.maxHostLen) return { ok: false, error: t('val.hostTooLong') }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    return { ok: false, error: t('val.portRange') }
  }
  if (!username) return { ok: false, error: t('val.usernameRequired') }
  if (username.length > LIMITS.maxUsernameLen) return { ok: false, error: t('val.usernameTooLong') }
  if (CONTROL_OR_SPACE.test(username)) {
    return { ok: false, error: t('val.usernameInvalid') }
  }
  if (CONTROL_OR_SPACE.test(host) || /[@/\\]/.test(host)) {
    return { ok: false, error: t('val.hostInvalid') }
  }
  const normalized = normalizeHost(host)
  if (!normalized) return { ok: false, error: t('val.hostInvalid') }
  if (normalized.includes(':')) {
    if (!isIpv6(normalized)) {
      return { ok: false, error: t('val.hostPortSeparate') }
    }
  } else if (!HOST_CHARS.test(normalized)) {
    return { ok: false, error: t('val.hostCharset') }
  }
  return { ok: true, host: normalized, port, username }
}

/** Display form: bracket IPv6 literals so `user@host:port` stays unambiguous. */
export function formatTarget(host: string, port: number, username: string): string {
  const h = host.includes(':') && !host.startsWith('[') ? `[${host}]` : host
  return `${username}@${h}:${port}`
}

export function connectionKey(host: string, port: number, username: string): string {
  return `${normalizeHost(host)}|${port}|${username}`
}
