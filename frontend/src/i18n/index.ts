import { ref, watchEffect } from 'vue'
import { messages } from './messages'
import type { Locale, MessageKey } from './messages'

export type { Locale, MessageKey }

const STORAGE_KEY = 'niuterm.locale'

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

function detectLocale(): Locale {
  try {
    const saved = localStorage.getItem(STORAGE_KEY)
    if (isLocale(saved)) return saved
  } catch {
    // Storage may be unavailable; fall back to browser language.
  }
  if (typeof navigator !== 'undefined') {
    const languages = navigator.languages?.length ? navigator.languages : [navigator.language]
    for (const raw of languages) {
      const lang = raw.toLowerCase()
      if (lang.startsWith('zh')) {
        return /(tw|hk|mo|hant)/.test(lang) ? 'zh-TW' : 'zh-CN'
      }
      if (lang.startsWith('en')) return 'en'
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
