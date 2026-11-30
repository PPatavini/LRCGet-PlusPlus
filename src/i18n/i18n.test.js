import { describe, it, expect, beforeEach } from 'vitest'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import itDict from './it.js'
import { t, tBackend, setLocalePreference } from './index.js'

const srcRoot = join(dirname(fileURLToPath(import.meta.url)), '..')

function sourceFiles(dir) {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) return name === 'i18n' ? [] : sourceFiles(path)
    return /\.(vue|js)$/.test(name) && !name.endsWith('.test.js') ? [path] : []
  })
}

function usedKeys() {
  const pattern = /(?<![\w.])\$?t\(\s*'((?:[^'\\]|\\.)*)'/g
  const keys = new Set()
  for (const file of sourceFiles(srcRoot)) {
    for (const match of readFileSync(file, 'utf-8').matchAll(pattern)) {
      keys.add(match[1].replace(/\\'/g, "'").replace(/\\\\/g, '\\'))
    }
  }
  return [...keys]
}

describe('i18n', () => {
  beforeEach(() => setLocalePreference('it'))

  it('has an Italian translation for every UI string used in the code', () => {
    const missing = usedKeys().filter(key => !(key in itDict))
    expect(missing).toEqual([])
  })

  it('keeps the same placeholders in translations', () => {
    for (const [en, translated] of Object.entries(itDict)) {
      const placeholders = s => [...s.matchAll(/\{(\w+)\}/g)].map(m => m[1]).sort()
      expect(placeholders(translated), en).toEqual(placeholders(en))
    }
  })

  it('translates and interpolates', () => {
    expect(t('Download all lyrics')).toBe('Scarica tutti i testi')
    expect(t('Found {count} tracks', { count: 3 })).toBe('Trovate 3 tracce')
    expect(t('Some untranslated text')).toBe('Some untranslated text')
    setLocalePreference('en')
    expect(t('Download all lyrics')).toBe('Download all lyrics')
  })

  it('translates backend messages and hides the Spotify marker', () => {
    expect(tBackend('Synced lyrics downloaded; LRC export completed')).toBe(
      'Testo sincronizzato scaricato; esportazione LRC completata'
    )
    expect(tBackend('Synced lyrics downloaded from TIDAL (title 100%, duration 95%)')).toBe(
      'Testo sincronizzato scaricato da TIDAL (titolo 100%, durata 95%)'
    )
    expect(tBackend('[spotify-token-expired] Spotify rejected the token (expired): paste a new one')).toBe(
      'Spotify ha rifiutato il token (scaduto): incollane uno nuovo'
    )
    expect(tBackend('Processing files: 120')).toBe('Elaborazione file: 120')
  })
})
