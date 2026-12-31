import { ref, watchEffect } from 'vue'
import { TrimApp } from '@trimjs/web-app'
import type { PlatformConfig } from '@trimjs/web-app'
import { messages } from './messages'
import type { Locale, MessageKey } from './messages'

export type { Locale, MessageKey }

const STORAGE_KEY = 'niuterm.locale'

interface HostPlatformConfig extends PlatformConfig {
  systemLanguage?: string
}

export const LOCALE_OPTIONS: ReadonlyArray<{
  value: Locale
  label: string
  htmlLang: string
}> = [
  { value: 'zh-CN', label: '简体中文', htmlLang: 'zh-CN' },
  { value: 'zh-TW', label: '繁體中文', htmlLang: 'zh-TW' },
  { value: 'en', label: 'English', htmlLang: 'en' },
]

function isLocale(value: unknown): value is Locale {
  return value === 'zh-CN' || value === 'zh-TW' || value === 'en'
}

function normalizeLocale(raw: unknown): Locale | null {
  if (typeof raw !== 'string') return null
  const lang = raw.trim().toLowerCase().replace(/_/g, '-')
  if (!lang) return null
  if (lang === 'zh' || lang.startsWith('zh-')) {
    return /(tw|hk|mo|hant)/.test(lang) ? 'zh-TW' : 'zh-CN'
  }
  if (lang === 'en' || lang.startsWith('en-')) return 'en'
  return null
}

function readSavedLocale(): Locale | null {
  try {
    const saved = localStorage.getItem(STORAGE_KEY)
    return isLocale(saved) ? saved : null
  } catch {
    return null
  }
}

function detectLocale(): Locale {
  const saved = readSavedLocale()
  if (saved) return saved
  if (typeof navigator !== 'undefined') {
    const languages = navigator.languages?.length ? navigator.languages : [navigator.language]
    for (const raw of languages) {
      const next = normalizeLocale(raw)
      if (next) return next
    }
  }
  return 'zh-CN'
}

export const locale = ref<Locale>(detectLocale())

export function setLocale(next: Locale): void {
  if (!isLocale(next)) return
  locale.value = next
  try {
    localStorage.setItem(STORAGE_KEY, next)
  } catch {
    // Ignore storage failures; locale still applies for this session.
  }
}

/** Follow the fnOS system language until the user picks one explicitly. */
export async function initPlatformLocale(): Promise<void> {
  if (readSavedLocale()) return
  try {
    const config = (await new TrimApp().getPlatformConfig()) as HostPlatformConfig
    if (readSavedLocale()) return
    const next = normalizeLocale(config.systemLanguage) ?? normalizeLocale(config.language)
    if (next) locale.value = next
  } catch {
    // Older fnOS versions or standalone browsers have no platform config.
  }
}

export function t(key: MessageKey, params?: Record<string, string | number>): string {
  const template = messages[locale.value][key] ?? messages['zh-CN'][key]
  if (!params) return template
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(params, name) ? String(params[name]) : match,
  )
}

if (typeof document !== 'undefined') {
  watchEffect(() => {
    const meta = LOCALE_OPTIONS.find((option) => option.value === locale.value) ?? LOCALE_OPTIONS[0]
    document.documentElement.lang = meta.htmlLang
    document.title = t('app.title')
  })
}
