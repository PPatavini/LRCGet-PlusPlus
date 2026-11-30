// LRCGet++ i18n: English source strings are the keys (gettext style).
// A missing translation falls back to English, so untranslated text never breaks the UI.
import { ref, computed } from 'vue'
import it from './it.js'
import { backendPatterns } from './backend.js'

const dictionaries = { it }
export const SUPPORTED_LOCALES = [
  { id: 'auto', name: 'Auto' },
  { id: 'en', name: 'English' },
  { id: 'it', name: 'Italiano' },
]

const STORAGE_KEY = 'lrcgetpp.locale'

function readPreference() {
  try {
    return localStorage.getItem(STORAGE_KEY) || 'auto'
  } catch {
    return 'auto'
  }
}

function systemLocale() {
  const lang = (typeof navigator !== 'undefined' && (navigator.languages?.[0] || navigator.language)) || 'en'
  return lang.toLowerCase().startsWith('it') ? 'it' : 'en'
}

export const localePreference = ref(readPreference())
export const locale = computed(() =>
  localePreference.value === 'auto' ? systemLocale() : localePreference.value
)

export function setLocalePreference(id) {
  localePreference.value = id
  try {
    localStorage.setItem(STORAGE_KEY, id)
  } catch {
    /* storage unavailable */
  }
  if (typeof document !== 'undefined') document.documentElement.lang = locale.value
}

function interpolate(text, params) {
  if (!params) return text
  return text.replace(/\{(\w+)\}/g, (match, key) => (key in params ? String(params[key]) : match))
}

/**
 * Translate an English UI string. Params fill `{name}` placeholders.
 * Reading `locale.value` makes templates re-render when the language changes.
 */
export function t(text, params) {
  const dict = dictionaries[locale.value]
  const translated = (dict && dict[text]) || text
  return interpolate(translated, params)
}

/** Translate a message produced by the Rust backend (exact strings and regex patterns). */
export function tBackend(message) {
  if (message === null || message === undefined) return message
  const text = String(message)
  if (locale.value === 'en') return text
  const dict = dictionaries[locale.value] || {}
  if (dict[text]) return dict[text]
  const patterns = backendPatterns[locale.value] || []
  let out = text
  for (const [re, replacement] of patterns) {
    out = out.replace(re, replacement)
  }
  return out
}

export default {
  install(app) {
    app.config.globalProperties.$t = t
    app.config.globalProperties.$tb = tBackend
    if (typeof document !== 'undefined') document.documentElement.lang = locale.value
  },
}
