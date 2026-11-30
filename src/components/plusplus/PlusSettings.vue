<template>
  <BaseModal
    :title="$t('LRCGet++ settings')"
    content-class="w-full h-[85vh] max-w-screen-md"
    body-class="flex flex-col h-full overflow-hidden"
    @close="emit('close')"
  >
    <div v-if="settings" class="h-full flex flex-col gap-4 overflow-hidden">
      <div class="flex-none flex gap-4 text-sm">
        <button class="tab" :class="tab === 'providers' ? 'active-tab' : 'inactive-tab'" @click="tab = 'providers'">{{ $t('Providers') }}</button>
        <button class="tab" :class="tab === 'ai' ? 'active-tab' : 'inactive-tab'" @click="tab = 'ai'">{{ $t('AI sync (Whisper)') }}</button>
      </div>

      <div class="flex-none flex items-center gap-2 text-sm">
        <label class="child-label">{{ $t('Language') }}</label>
        <select :value="localePreference" class="select h-8 w-64" @change="setLocalePreference($event.target.value)">
          <option v-for="l in SUPPORTED_LOCALES" :key="l.id" :value="l.id">
            {{ l.id === 'auto' ? $t('Automatic (system)') : l.name }}
          </option>
        </select>
      </div>

      <!-- Providers -->
      <div v-if="tab === 'providers'" class="grow overflow-y-auto pr-2 flex flex-col gap-6">
        <section>
          <label class="group-label mb-2">{{ $t('Automatic download fallback') }}</label>
          <p class="text-xs text-neutral-500 dark:text-neutral-400 mb-2">
            {{ $t('"Download all/album lyrics" always tries LRCLIB first. When LRCLIB has no synced lyrics, these providers are tried in order (strict match: title ≥ 80%, duration within ~4 s).') }}
          </p>
          <div v-for="(p, index) in orderedFallback" :key="p.id" class="flex items-center gap-2 py-1">
            <CheckboxButton :id="`pp-fb-${p.id}`" :model-value="p.enabled" :name="`pp-fb-${p.id}`" @update:model-value="toggleFallback(p.id)">
              {{ $t(p.name) }}
              <span v-if="!p.configured" class="text-amber-600 dark:text-amber-400 text-xs">({{ $t('needs {hint}', { hint: $t(p.credentialHint) }) }})</span>
            </CheckboxButton>
            <div class="grow" />
            <button v-if="p.enabled" class="button button-normal rounded-full w-7 h-7 text-xs" :disabled="index === 0" @click="move(p.id, -1)">▲</button>
            <button v-if="p.enabled" class="button button-normal rounded-full w-7 h-7 text-xs" :disabled="index === enabledCount - 1" @click="move(p.id, 1)">▼</button>
          </div>
          <div class="mt-2 flex flex-col gap-1">
            <CheckboxButton id="pp-prefer-synced" v-model="settings.preferSynced" name="pp-prefer-synced">
              {{ $t('Keep trying the next provider when one only has plain lyrics') }}
            </CheckboxButton>
            <CheckboxButton id="pp-genius" v-model="settings.geniusPlainFallback" name="pp-genius">
              {{ $t('Use Genius as last resort for plain lyrics') }}
            </CheckboxButton>
          </div>
        </section>

        <section class="flex flex-col gap-3">
          <label class="group-label">{{ $t('Credentials') }}</label>
          <p class="text-xs text-neutral-500 dark:text-neutral-400">
            {{ $t('Stored locally in the LRCGet++ database. Cookies: log in on the service\'s website, open the browser DevTools → Application/Storage → Cookies and copy the value. They are only sent to the respective service.') }}
          </p>

          <div>
            <label class="child-label block mb-1">{{ $t('Musixmatch user token (optional)') }}</label>
            <input v-model="settings.musixmatchToken" type="password" class="input w-full h-8 px-2" :placeholder="$t('usertoken of your logged-in Musixmatch account (guest tokens return scrambled lyrics)')" />
          </div>
          <div class="flex flex-col gap-2">
            <label class="child-label block">Spotify</label>
            <div class="flex items-center gap-2 text-sm flex-wrap">
              <span class="text-xs text-neutral-500">{{ $t('Lyrics: web player token (about one hour)') }}</span>
              <span v-if="spotifyTokenMinutes > 0" class="text-green-700 dark:text-green-400 text-xs">
                {{ $t('valid for {minutes} more minutes', { minutes: spotifyTokenMinutes }) }}
              </span>
              <span v-else-if="settings.spotifyAuthToken" class="text-amber-600 dark:text-amber-400 text-xs">{{ $t('expired') }}</span>
              <span v-else class="text-neutral-500 text-xs">{{ $t('not set') }}</span>
              <button class="button button-primary rounded-full text-xs px-3 py-1" @click="openSpotifyTokenPrompt()">
                {{ settings.spotifyAuthToken ? $t('Paste a new token') : $t('Paste token') }}
              </button>
            </div>
            <div class="grid grid-cols-2 gap-2">
              <div>
                <label class="text-xs text-neutral-500 block mb-1">{{ $t('Your developer app Client ID (optional, for search/albums)') }}</label>
                <input v-model="settings.spotifyClientId" type="text" class="input w-full h-8 px-2" placeholder="developer.spotify.com/dashboard" />
              </div>
              <div>
                <label class="text-xs text-neutral-500 block mb-1">{{ $t('Redirect URI (must match the app settings)') }}</label>
                <input v-model="settings.spotifyRedirectUri" type="text" class="input w-full h-8 px-2" />
              </div>
            </div>
            <div class="flex items-center gap-2 text-sm">
              <template v-if="settings.spotifyRefreshToken">
                <span class="text-green-700 dark:text-green-400">{{ $t('Developer app connected') }}</span>
                <button class="button button-normal rounded-full text-xs px-3 py-1" @click="spotifyLogout">{{ $t('Disconnect') }}</button>
              </template>
              <button
                v-else
                class="button button-primary rounded-full text-xs px-3 py-1"
                :disabled="spotifyLoggingIn || !settings.spotifyClientId"
                @click="spotifyLogin"
              >
                {{ spotifyLoggingIn ? $t('Waiting for the browser…') : $t('Connect developer app') }}
              </button>
              <span class="text-xs text-neutral-500">{{ $t('Without it, search uses the Spotify web player API.') }}</span>
            </div>
          </div>
          <div class="grid grid-cols-4 gap-2">
            <div class="col-span-3">
              <label class="child-label block mb-1">{{ $t('Apple Music —') }} <code>media-user-token</code> {{ $t('cookie (music.apple.com)') }}</label>
              <input v-model="settings.appleMediaUserToken" type="password" class="input w-full h-8 px-2" />
            </div>
            <div>
              <label class="child-label block mb-1">{{ $t('Storefront') }}</label>
              <input v-model="settings.appleStorefront" type="text" class="input w-full h-8 px-2" placeholder="us, it, gb…" />
            </div>
          </div>
          <div>
            <label class="child-label block mb-1">{{ $t('Deezer —') }} <code>arl</code> {{ $t('cookie (deezer.com)') }}</label>
            <input v-model="settings.deezerArl" type="password" class="input w-full h-8 px-2" />
          </div>
          <div>
            <label class="child-label block mb-1">TIDAL</label>
            <div class="flex items-center gap-2 text-sm">
              <template v-if="settings.tidalRefreshToken">
                <span class="text-green-700 dark:text-green-400">{{ $t('Logged in ({country})', { country: settings.tidalCountryCode || '??' }) }}</span>
                <button class="button button-normal rounded-full text-xs px-3 py-1" @click="tidalLogout">{{ $t('Log out') }}</button>
              </template>
              <template v-else-if="tidalLogin">
                <span>{{ $t('Open') }} <a href="#" class="link" @click.prevent="openUrl(tidalLogin.verificationUrl)">{{ tidalLogin.verificationUrl }}</a> {{ $t('and confirm code') }} <b>{{ tidalLogin.userCode }}</b>…</span>
              </template>
              <button v-else class="button button-primary rounded-full text-xs px-3 py-1" @click="startTidalLogin">{{ $t('Log in to TIDAL') }}</button>
            </div>
            <details class="mt-1 text-xs">
              <summary class="cursor-pointer text-neutral-500">{{ $t('Advanced: TIDAL client credentials') }}</summary>
              <div class="grid grid-cols-2 gap-2 mt-1">
                <input v-model="settings.tidalClientId" type="text" class="input h-8 px-2" placeholder="client id" />
                <input v-model="settings.tidalClientSecret" type="password" class="input h-8 px-2" placeholder="client secret" />
              </div>
            </details>
          </div>
        </section>
      </div>

      <!-- AI sync -->
      <div v-if="tab === 'ai'" class="grow overflow-y-auto pr-2 flex flex-col gap-5">
        <p class="text-xs text-neutral-600 dark:text-neutral-400">
          {{ $t('When only plain lyrics exist, Whisper (running locally, offline) listens to the track and places each existing lyric line at the moment it is sung. It never writes lyrics itself: what it hears is only used as a timing reference. Results depend on how clear the vocals are in the mix; always review them for important tracks.') }}
        </p>

        <section>
          <label class="group-label mb-2">{{ $t('Model') }}</label>
          <div v-for="m in models" :key="m.id" class="flex items-center gap-2 py-1.5 border-b border-neutral-100 dark:border-neutral-700">
            <input :id="`pp-model-${m.id}`" v-model="settings.whisperModel" type="radio" :value="m.id" />
            <label :for="`pp-model-${m.id}`" class="grow text-sm">
              <b>{{ m.id }}</b> <span class="text-xs text-neutral-500">{{ m.sizeMb }} MB — {{ m.description }}</span>
            </label>
            <span v-if="downloadingId === m.id" class="text-xs">{{ downloadPercent }}%</span>
            <button v-else-if="!m.downloaded" class="button button-normal rounded-full text-xs px-3 py-1" :disabled="!!downloadingId" @click="downloadModel(m.id)">{{ $t('Download') }}</button>
            <button v-else class="button button-normal rounded-full text-xs px-3 py-1" @click="deleteModel(m.id)">{{ $t('Delete') }}</button>
          </div>
        </section>

        <section class="grid grid-cols-2 gap-3">
          <div>
            <label class="child-label block mb-1">{{ $t('Language (ISO code, empty = auto)') }}</label>
            <input v-model="settings.whisperLanguage" type="text" class="input w-full h-8 px-2" placeholder="auto, en, it, ja…" />
          </div>
          <div>
            <label class="child-label block mb-1">{{ $t('CPU threads (0 = automatic)') }}</label>
            <input v-model.number="settings.whisperThreads" type="number" min="0" max="64" class="input w-full h-8 px-2" />
          </div>
        </section>

        <CheckboxButton id="pp-auto-ai" v-model="settings.autoAiSync" name="pp-auto-ai">
          {{ $t('Auto AI-sync during bulk downloads when only plain lyrics are found (a few seconds to ~1 min per track)') }}
        </CheckboxButton>

        <section class="text-xs text-neutral-600 dark:text-neutral-400">
          <label class="group-label mb-1">{{ $t('Indicative time for a 4-minute song (mid-range 8-thread CPU, AVX2)') }}</label>
          <table class="w-full">
            <tr><td>base</td><td>≈ 10–25 s</td><td>~400 MB RAM</td></tr>
            <tr><td>small-q5_1</td><td>≈ 30–75 s</td><td>~700 MB RAM</td></tr>
            <tr><td>medium-q5_0</td><td>≈ 2–4 min</td><td>~1.5 GB RAM</td></tr>
            <tr><td>large-v3-turbo-q5_0</td><td>≈ 2–5 min</td><td>~2 GB RAM</td></tr>
          </table>
        </section>
      </div>

      <div class="flex-none flex justify-end gap-2">
        <button class="button button-normal rounded-full text-xs px-5 py-2" @click="emit('close')">{{ $t('Cancel') }}</button>
        <button class="button button-primary rounded-full text-xs px-5 py-2" :disabled="saving" @click="save">{{ $t('Save') }}</button>
      </div>
    </div>
  </BaseModal>
</template>

<script setup>
import { t, tBackend } from '@/i18n/index.js'
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { open as openUrl } from '@tauri-apps/plugin-shell'
import { useToast } from 'vue-toastification'
import BaseModal from '@/components/common/BaseModal.vue'
import CheckboxButton from '@/components/common/CheckboxButton.vue'
import { loadProviders, usePlusPlus } from '@/composables/plusplus.js'
import { SUPPORTED_LOCALES, localePreference, setLocalePreference } from '@/i18n/index.js'

const emit = defineEmits(['close'])
const toast = useToast()

const tab = ref('providers')
const { openSpotifyTokenPrompt } = usePlusPlus()
const nowTick = ref(Date.now())
const tickTimer = setInterval(() => (nowTick.value = Date.now()), 30000)
const spotifyTokenMinutes = computed(() => {
  if (!settings.value?.spotifyAuthToken) return 0
  return Math.max(0, Math.round((settings.value.spotifyAuthTokenExpiresAt * 1000 - nowTick.value) / 60000))
})
const refreshSpotifyToken = async () => {
  const fresh = await invoke('get_plus_settings')
  if (settings.value) {
    settings.value.spotifyAuthToken = fresh.spotifyAuthToken
    settings.value.spotifyAuthTokenExpiresAt = fresh.spotifyAuthTokenExpiresAt
  }
}
const settings = ref(null)
const providers = ref([])
const models = ref([])
const saving = ref(false)
const tidalLogin = ref(null)
const downloadingId = ref(null)
const downloadPercent = ref(0)
let tidalTimer = null
let unlisten = null

const orderedFallback = computed(() => {
  if (!settings.value) return []
  const others = providers.value.filter(p => p.id !== 'lrclib')
  const enabled = settings.value.fallbackProviders
    .map(id => others.find(p => p.id === id))
    .filter(Boolean)
    .map(p => ({ ...p, enabled: true }))
  const disabled = others
    .filter(p => !settings.value.fallbackProviders.includes(p.id))
    .map(p => ({ ...p, enabled: false }))
  return [...enabled, ...disabled]
})
const enabledCount = computed(() => settings.value?.fallbackProviders.length || 0)

const toggleFallback = id => {
  const list = settings.value.fallbackProviders
  settings.value.fallbackProviders = list.includes(id) ? list.filter(x => x !== id) : [...list, id]
}

const move = (id, delta) => {
  const list = [...settings.value.fallbackProviders]
  const i = list.indexOf(id)
  const j = i + delta
  if (i < 0 || j < 0 || j >= list.length) return
  ;[list[i], list[j]] = [list[j], list[i]]
  settings.value.fallbackProviders = list
}

const sanitize = () => {
  settings.value.whisperThreads = Math.max(0, parseInt(settings.value.whisperThreads, 10) || 0)
}

const save = async () => {
  saving.value = true
  sanitize()
  try {
    settings.value = await invoke('set_plus_settings', { settings: settings.value })
    toast.success(t('LRCGet++ settings saved'))
    emit('close')
  } catch (e) {
    toast.error(tBackend(String(e)))
  } finally {
    saving.value = false
  }
}

const startTidalLogin = async () => {
  try {
    // Save first so custom client credentials are used.
    sanitize()
    settings.value = await invoke('set_plus_settings', { settings: settings.value })
    tidalLogin.value = await invoke('tidal_login_start')
    openUrl(tidalLogin.value.verificationUrl).catch(() => {})
    const deadline = Date.now() + tidalLogin.value.expiresIn * 1000
    const poll = async () => {
      if (!tidalLogin.value) return
      if (Date.now() > deadline) {
        tidalLogin.value = null
        toast.error(t('TIDAL login expired, try again'))
        return
      }
      try {
        const done = await invoke('tidal_login_poll', { deviceCode: tidalLogin.value.deviceCode })
        if (done) {
          const fresh = await invoke('get_plus_settings')
          Object.assign(settings.value, {
            tidalAccessToken: fresh.tidalAccessToken,
            tidalRefreshToken: fresh.tidalRefreshToken,
            tidalCountryCode: fresh.tidalCountryCode,
            tidalExpiresAt: fresh.tidalExpiresAt,
          })
          tidalLogin.value = null
          toast.success(t('Logged in to TIDAL'))
          return
        }
      } catch (e) {
        tidalLogin.value = null
        toast.error(tBackend(String(e)))
        return
      }
      if (!tidalLogin.value) return
      tidalTimer = setTimeout(poll, Math.max(2, tidalLogin.value.interval) * 1000)
    }
    tidalTimer = setTimeout(poll, Math.max(2, tidalLogin.value.interval) * 1000)
  } catch (e) {
    toast.error(tBackend(String(e)))
  }
}

const spotifyLoggingIn = ref(false)
const spotifyLogin = async () => {
  spotifyLoggingIn.value = true
  try {
    sanitize()
    await invoke('set_plus_settings', { settings: settings.value })
    const fresh = await invoke('spotify_login', {
      clientId: settings.value.spotifyClientId,
      redirectUri: settings.value.spotifyRedirectUri,
    })
    Object.assign(settings.value, {
      spotifyClientId: fresh.spotifyClientId,
      spotifyRedirectUri: fresh.spotifyRedirectUri,
      spotifyAccessToken: fresh.spotifyAccessToken,
      spotifyRefreshToken: fresh.spotifyRefreshToken,
      spotifyExpiresAt: fresh.spotifyExpiresAt,
    })
    toast.success(t('Spotify developer app connected'))
  } catch (e) {
    toast.error(tBackend(String(e)))
  } finally {
    spotifyLoggingIn.value = false
  }
}

const spotifyLogout = async () => {
  const fresh = await invoke('spotify_logout')
  Object.assign(settings.value, {
    spotifyAccessToken: fresh.spotifyAccessToken,
    spotifyRefreshToken: fresh.spotifyRefreshToken,
    spotifyExpiresAt: fresh.spotifyExpiresAt,
  })
}

const tidalLogout = async () => {
  const fresh = await invoke('tidal_logout')
  Object.assign(settings.value, {
    tidalAccessToken: fresh.tidalAccessToken,
    tidalRefreshToken: fresh.tidalRefreshToken,
    tidalExpiresAt: fresh.tidalExpiresAt,
  })
}

const refreshModels = async () => {
  models.value = await invoke('whisper_list_models')
}

const downloadModel = async id => {
  downloadingId.value = id
  downloadPercent.value = 0
  try {
    await invoke('whisper_download_model', { modelId: id })
    toast.success(t('Model {id} downloaded', { id }))
  } catch (e) {
    toast.error(tBackend(String(e)))
  } finally {
    downloadingId.value = null
    await refreshModels()
  }
}

const deleteModel = async id => {
  await invoke('whisper_delete_model', { modelId: id })
  await refreshModels()
}

onMounted(async () => {
  window.addEventListener('focus', refreshSpotifyToken)
  unlisten = await listen('whisper-download-progress', event => {
    const { downloaded, total } = event.payload
    downloadPercent.value = total ? Math.round((downloaded / total) * 100) : 0
  })
  try {
    const [s, p] = await Promise.all([invoke('get_plus_settings'), loadProviders(true)])
    settings.value = s
    providers.value = p
    await refreshModels()
  } catch (e) {
    toast.error(tBackend(String(e)))
  }
})

onUnmounted(() => {
  clearInterval(tickTimer)
  window.removeEventListener('focus', refreshSpotifyToken)
  if (tidalTimer) clearTimeout(tidalTimer)
  tidalLogin.value = null
  if (unlisten) unlisten()
})
</script>
