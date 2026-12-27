/** Helpers for same-origin API calls behind the fnOS unified gateway. */

import { t } from '@/i18n'
import { localizeServerText } from '@/i18n/server'

function normalizedBase(): string {
  const base = import.meta.env.BASE_URL || '/'
  return base.endsWith('/') ? base : `${base}/`
}

export function appUrl(path: string): string {
  return `${normalizedBase()}${path.replace(/^\/+/, '')}`
}

export function pageHeaders(): Record<string, string> {
  return { 'X-Niuterm-Page': '1' }
}

export async function responseJson<T>(resp: Response, fallback: string): Promise<T> {
  const text = await resp.text()
  try {
    return JSON.parse(text) as T
  } catch {
    throw new Error(t('errors.nonJson', { fallback, status: resp.status }))
  }
}

async function fetchWsToken(method: 'GET' | 'POST'): Promise<string | null> {
  try {
    const resp = await fetch(appUrl('api/session'), {
      method,
      credentials: 'same-origin',
      cache: 'no-store',
    })
    const text = await resp.text()
    if (!resp.ok) {
      console.warn(`niuterm: /api/session ${method} failed (HTTP ${resp.status})`)
      return null
    }
    try {
      const data = JSON.parse(text) as { token?: unknown }
      return typeof data.token === 'string' && data.token ? data.token : null
    } catch {
      console.warn(`niuterm: /api/session ${method} returned non-JSON (HTTP ${resp.status}); backend may be outdated`)
      return null
    }
  } catch {
    return null
  }
}

/**
 * Ask the backend for a short-lived WebSocket token. The token is bound to the
 * authenticated gateway user and required for the WS handshake, which lets the
 * connection succeed even when the fnOS gateway rewrites Host/Origin headers.
 */
export async function requestWsToken(): Promise<string | null> {
  return (await fetchWsToken('POST')) ?? (await fetchWsToken('GET'))
}

export async function responseError(resp: Response, fallback: string): Promise<string> {
  try {
    const text = (await resp.text()).trim()
    return text ? localizeServerText(text) : fallback
  } catch {
    return fallback
  }
}
