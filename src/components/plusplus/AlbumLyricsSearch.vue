<template>
  <BaseModal
    :title="$t('Album lyrics — {name}', { name: album?.name || '' })"
    content-class="w-full h-[90vh] max-w-screen-xl"
    background="non-interactive"
    :lock-scroll="true"
    @close="emit('close')"
  >
    <div class="h-full overflow-hidden flex flex-col gap-3">
      <!-- Query -->
      <div class="flex-none grid grid-cols-12 gap-2 items-end">
        <div class="col-span-3">
          <label class="group-label mb-1">{{ $t('Provider') }}</label>
          <select v-model="provider" class="select w-full h-8" :disabled="busy">
            <option v-for="p in providers" :key="p.id" :value="p.id">
              {{ $t(p.name) }}{{ p.configured ? '' : ' ' + $t('(no credentials)') }}
            </option>
          </select>
        </div>
        <div class="col-span-4">
          <label class="group-label mb-1">{{ $t('Album name on the provider') }}</label>
          <input v-model="albumName" type="text" class="input w-full py-1.5 px-2" :disabled="busy" />
        </div>
        <div class="col-span-3">
          <label class="group-label mb-1">{{ $t('Artist') }}</label>
          <input v-model="artistName" type="text" class="input w-full py-1.5 px-2" :disabled="busy" />
        </div>
        <div class="col-span-2 flex gap-1">
          <button
            v-if="selectedProvider?.supportsAlbumLookup"
            class="button button-primary rounded-full text-xs px-3 py-2 grow"
            :disabled="busy"
            :title="$t('Search the provider\'s album catalogue and use the exact tracklist')"
            @click="findAlbums"
          >
            {{ $t('Find album') }}
          </button>
          <button
            class="button button-normal rounded-full text-xs px-3 py-2 grow"
            :disabled="busy"
            :title="$t('Search every track individually using the album name as a hint')"
            @click="runMatch(null)"
          >
            {{ $t('Track by track') }}
          </button>
        </div>
      </div>

      <div class="flex-none text-xs text-neutral-500 dark:text-neutral-400">
        {{ $t('Tip: type the exact edition name used on the provider (e.g.') }} <i>Hail to the Thief (Bonus Tracks)</i>{{ $t('). Duration match: 100% within ±1 s of your file, 0% at ±15 s.') }}
        <span v-if="selectedProvider && !selectedProvider.configured" class="text-amber-600 dark:text-amber-400">
          {{ $t('{provider} lyrics need: {hint} (LRCGet++ settings).', { provider: selectedProvider.name, hint: $t(selectedProvider.credentialHint) }) }}
        </span>
      </div>

      <div v-if="error" class="flex-none text-sm text-red-600 dark:text-red-400 break-words">{{ error }}</div>

      <!-- Album candidates -->
      <div v-if="albumCandidates.length && !rows.length" class="grow overflow-y-auto">
        <div class="group-label mb-2">{{ $t('Pick the album edition') }}</div>
        <div v-if="albumCandidates.some(a => a.trackCountPartial)" class="text-xs text-neutral-500 dark:text-neutral-400 mb-2">
          {{ $t('LRCLIB only shows 20 search results at a time, so the counts below are partial. After you pick an edition, every track of your album is searched one by one.') }}
        </div>
        <div
          v-for="a in albumCandidates"
          :key="a.id"
          class="flex items-center justify-between gap-2 p-2 mb-1 rounded border border-neutral-200 dark:border-neutral-700"
        >
          <div class="min-w-0">
            <div class="font-bold text-sm text-neutral-800 dark:text-neutral-200 truncate">{{ a.title }}</div>
            <div class="text-xs text-neutral-500 dark:text-neutral-400">
              {{ a.artist }}<span v-if="a.year"> · {{ a.year }}</span>
              <span v-if="a.trackCount && a.trackCountPartial" :title="$t('LRCLIB returns at most 20 search results: the next step searches every track of your album individually')">
                · {{ $t('{count}+ tracks seen', { count: a.trackCount }) }}</span>
              <span v-else-if="a.trackCount"> · {{ $t('{count} tracks', { count: a.trackCount }) }}</span>
              <span class="ml-1">({{ $t('your album: {count} tracks', { count: album?.tracks_count }) }})</span>
            </div>
          </div>
          <button class="button button-primary rounded-full text-xs px-4 py-1" :disabled="busy" @click="runMatch(a)">
            {{ $t('Use this album') }}
          </button>
        </div>
      </div>

      <!-- Progress -->
      <div v-if="busy && progress.total" class="flex-none">
        <div class="text-xs text-neutral-600 dark:text-neutral-400 mb-1">{{ progressLabel }} {{ progress.done }}/{{ progress.total }}</div>
        <div class="h-1.5 rounded bg-neutral-200 dark:bg-neutral-700 overflow-hidden">
          <div class="h-full bg-hoa-1100 transition-all" :style="{ width: `${(progress.done / progress.total) * 100}%` }" />
        </div>
      </div>

      <!-- Match table -->
      <div v-if="rows.length" class="grow overflow-auto">
        <table class="w-full text-xs">
          <thead class="sticky top-0 bg-white dark:bg-neutral-800 text-neutral-500 dark:text-neutral-400">
            <tr class="text-left">
              <th class="p-1 w-6"><input type="checkbox" :checked="allSelected" @change="toggleAll" /></th>
              <th class="p-1 w-8 text-right">#</th>
              <th class="p-1">{{ $t('Your file') }}</th>
              <th class="p-1 w-12 text-right">{{ $t('Dur.') }}</th>
              <th class="p-1">{{ $t('Match on {provider}', { provider: selectedProvider?.name }) }}</th>
              <th class="p-1 w-12 text-right">{{ $t('Dur.') }}</th>
              <th class="p-1 w-40">{{ $t('Match') }}</th>
              <th class="p-1 w-24">{{ $t('Result') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="row in rows"
              :key="row.local.trackId"
              class="border-t border-neutral-100 dark:border-neutral-700 align-top"
            >
              <td class="p-1"><input v-model="row.selected" type="checkbox" :disabled="!row.choice" /></td>
              <td class="p-1 text-right text-neutral-500">{{ row.local.trackNumber ?? '–' }}</td>
              <td class="p-1">
                <div class="font-bold text-neutral-800 dark:text-neutral-200">{{ row.local.title }}</div>
                <div class="text-[0.65rem] text-neutral-500 truncate max-w-[16rem]" :title="row.local.fileName">{{ row.local.fileName }}</div>
              </td>
              <td class="p-1 text-right">{{ formatDuration(row.local.duration) }}</td>
              <td class="p-1">
                <select v-if="row.options.length" v-model="row.choice" class="select select-xs w-full max-w-[22rem]" @change="row.selected = !!row.choice">
                  <option :value="null">{{ $t('— skip —') }}</option>
                  <option v-for="o in row.options" :key="o.candidate.id" :value="o.candidate.id">
                    {{ o.candidate.title }}{{ o.candidate.album ? ` — ${o.candidate.album}` : '' }} ({{ formatDuration(o.candidate.duration) }}, {{ Math.round(o.overall) }}%)
                  </option>
                </select>
                <span v-else class="text-neutral-400">{{ $t('no candidates') }}</span>
              </td>
              <td class="p-1 text-right">{{ formatDuration(chosen(row)?.candidate.duration) }}</td>
              <td class="p-1">
                <div v-if="chosen(row)" class="flex flex-wrap gap-1">
                  <MatchBadge :value="chosen(row).durationMatch" :label="$t('dur')" :title="$t('Duration match with your file')" />
                  <MatchBadge :value="chosen(row).titleMatch" :label="$t('title')" />
                </div>
              </td>
              <td class="p-1">
                <span v-if="row.status === 'working'" class="text-neutral-500">…</span>
                <span v-else-if="row.status === 'synced'" class="text-green-200 font-bold bg-green-800 rounded px-1 py-0.5">{{ $t('Synced') }}</span>
                <span v-else-if="row.status === 'ai'" class="text-violet-100 font-bold bg-violet-700 rounded px-1 py-0.5" :title="row.message">{{ $t('AI synced') }}</span>
                <span v-else-if="row.status === 'plain'" class="text-gray-200 font-bold bg-gray-800 rounded px-1 py-0.5">{{ $t('Plain') }}</span>
                <span v-else-if="row.status === 'instrumental'" class="text-gray-200 font-bold bg-gray-500 rounded px-1 py-0.5">{{ $t('Instr.') }}</span>
                <span v-else-if="row.status === 'error'" class="text-red-600 dark:text-red-400" :title="row.message">{{ $t('Error') }}</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- Footer -->
      <div v-if="rows.length" class="flex-none flex flex-wrap items-center gap-4 justify-between">
        <div class="flex flex-col gap-1">
          <CheckboxButton id="pp-album-export" v-model="exportSidecar" name="pp-album-export">
            {{ $t('Write .lrc next to each audio file (same file name)') }}
          </CheckboxButton>
          <CheckboxButton id="pp-album-ai" v-model="aiSyncPlain" name="pp-album-ai">
            {{ $t('AI-sync tracks that only get plain lyrics (Whisper, slow)') }}
          </CheckboxButton>
        </div>
        <div class="flex gap-2">
          <button class="button button-normal rounded-full text-xs px-4 py-2" :disabled="busy" @click="resetMatch">
            {{ $t('Back') }}
          </button>
          <button
            class="button rounded-full text-xs px-6 py-2"
            :class="busy || !selectedCount ? 'button-disabled' : 'button-primary'"
            :disabled="busy || !selectedCount"
            @click="applySelected"
          >
            {{ $t('Download {count} selected', { count: selectedCount }) }}
          </button>
        </div>
      </div>
    </div>
  </BaseModal>
</template>

<script setup>
import { t, tBackend } from '@/i18n/index.js'
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useToast } from 'vue-toastification'
import BaseModal from '@/components/common/BaseModal.vue'
import CheckboxButton from '@/components/common/CheckboxButton.vue'
import MatchBadge from './MatchBadge.vue'
import { loadProviders, getLastProvider, setLastProvider, formatDuration, usePlusPlus } from '@/composables/plusplus.js'

const props = defineProps({ album: { type: Object, default: null } })
const emit = defineEmits(['close'])
const toast = useToast()
const { handleProviderError } = usePlusPlus()

const providers = ref([])
const provider = ref(getLastProvider())
const albumName = ref(props.album?.name || '')
const artistName = ref(props.album?.artist_name || '')
const albumCandidates = ref([])
const rows = ref([])
const busy = ref(false)
const error = ref('')
const progress = ref({ done: 0, total: 0 })
const progressLabel = ref('')
const exportSidecar = ref(true)
const aiSyncPlain = ref(false)
let unlisten = null

const selectedProvider = computed(() => providers.value.find(p => p.id === provider.value))
const selectedCount = computed(() => rows.value.filter(r => r.selected && r.choice).length)
const allSelected = computed(() => rows.value.length > 0 && rows.value.every(r => r.selected || !r.choice))

const chosen = row => row.options.find(o => o.candidate.id === row.choice) || null

const toggleAll = () => {
  const value = !allSelected.value
  rows.value.forEach(r => {
    r.selected = value && !!r.choice
  })
}

const findAlbums = async () => {
  busy.value = true
  error.value = ''
  rows.value = []
  setLastProvider(provider.value)
  try {
    albumCandidates.value = await invoke('provider_search_albums', {
      provider: provider.value,
      album: albumName.value,
      artist: artistName.value,
    })
    if (!albumCandidates.value.length) error.value = t('No albums found. Try "Track by track" or a different album name.')
  } catch (e) {
    error.value = handleProviderError(e)
  } finally {
    busy.value = false
  }
}

const runMatch = async remoteAlbum => {
  busy.value = true
  error.value = ''
  progress.value = { done: 0, total: 0 }
  progressLabel.value = t('Matching tracks')
  setLastProvider(provider.value)
  try {
    const result = await invoke('provider_match_album', {
      provider: provider.value,
      albumId: props.album.id,
      albumName: remoteAlbum ? remoteAlbum.title : albumName.value,
      artistName: artistName.value,
      remoteAlbumId: remoteAlbum ? remoteAlbum.id : null,
    })
    rows.value = result.map(r => {
      const options = [...r.alternatives]
      if (r.best && !options.some(o => o.candidate.id === r.best.candidate.id)) options.unshift(r.best)
      return {
        local: r.local,
        options,
        choice: r.best ? r.best.candidate.id : null,
        selected: !!r.best,
        status: null,
        message: '',
      }
    })
    rows.value.sort((a, b) => (a.local.trackNumber ?? 999) - (b.local.trackNumber ?? 999))
  } catch (e) {
    error.value = handleProviderError(e)
  } finally {
    busy.value = false
    progress.value = { done: 0, total: 0 }
  }
}

const resetMatch = () => {
  rows.value = []
  error.value = ''
}

const applySelected = async () => {
  busy.value = true
  const targets = rows.value.filter(r => r.selected && r.choice)
  progress.value = { done: 0, total: targets.length }
  progressLabel.value = t('Downloading lyrics')
  let ok = 0
  for (const row of targets) {
    row.status = 'working'
    const option = chosen(row)
    try {
      const res = await invoke('provider_apply_lyrics', {
        trackId: row.local.trackId,
        provider: option.candidate.provider,
        candidateId: option.candidate.id,
        exportSidecar: exportSidecar.value,
      })
      row.status = res.hasSynced ? 'synced' : res.hasPlain ? 'plain' : 'instrumental'
      row.message = res.message
      if (row.status === 'plain' && aiSyncPlain.value) {
        progressLabel.value = t('AI-syncing "{title}"', { title: row.local.title })
        try {
          const synced = await invoke('ai_sync_track', { trackId: row.local.trackId, plainLyrics: null })
          await invoke('save_generated_lyrics', {
            trackId: row.local.trackId,
            plain: synced.plain,
            synced: synced.lrc,
            exportSidecar: exportSidecar.value,
          })
          row.status = 'ai'
          row.message = t('Whisper matched {percent}% of the words', { percent: Math.round(synced.matchedPercent) })
        } catch (e) {
          row.message = t('AI sync failed: {error}', { error: tBackend(String(e)) })
        }
        progressLabel.value = t('Downloading lyrics')
      }
      ok += 1
    } catch (e) {
      row.status = 'error'
      row.message = handleProviderError(e)
    }
    row.selected = false
    progress.value = { ...progress.value, done: progress.value.done + 1 }
  }
  busy.value = false
  toast.success(t('{done}/{total} tracks updated', { done: ok, total: targets.length }))
}

onMounted(async () => {
  unlisten = await listen('album-match-progress', event => {
    progress.value = event.payload
  })
  try {
    providers.value = await loadProviders(true)
    if (!providers.value.some(p => p.id === provider.value)) provider.value = 'lrclib'
  } catch (e) {
    error.value = handleProviderError(e)
  }
})

onUnmounted(() => {
  if (unlisten) unlisten()
})
</script>
