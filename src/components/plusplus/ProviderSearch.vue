<template>
  <BaseModal
    title="Search lyrics — all providers"
    content-class="w-full h-[85vh] max-w-screen-md"
    background="non-interactive"
    :lock-scroll="true"
    @close="emit('close')"
  >
    <div class="h-full overflow-hidden flex flex-col gap-4">
      <form class="flex-none grid grid-cols-6 gap-2" @submit.prevent="doSearch">
        <div class="col-span-2">
          <label class="group-label mb-1">Provider</label>
          <select v-model="provider" class="select w-full h-8" :disabled="loading">
            <option v-for="p in providers" :key="p.id" :value="p.id">
              {{ p.name }}{{ p.configured ? '' : ' (no credentials)' }}
            </option>
          </select>
        </div>
        <div class="col-span-4">
          <label class="group-label mb-1">Title</label>
          <input v-model="title" type="text" class="input w-full py-1.5 px-2" :disabled="loading" />
        </div>
        <div class="col-span-3">
          <label class="group-label mb-1">Artist</label>
          <input v-model="artist" type="text" class="input w-full py-1.5 px-2" :disabled="loading" />
        </div>
        <div class="col-span-3">
          <label class="group-label mb-1">Album (exact edition helps, e.g. "… (Bonus Tracks)")</label>
          <input v-model="album" type="text" class="input w-full py-1.5 px-2" :disabled="loading" />
        </div>
        <div class="col-span-6 flex items-center justify-between">
          <span class="text-xs text-neutral-500 dark:text-neutral-400">
            Local duration: <b>{{ formatDuration(track?.duration) }}</b>
            <span v-if="selectedProvider && !selectedProvider.configured" class="ml-2 text-amber-600 dark:text-amber-400">
              {{ selectedProvider.name }} lyrics need: {{ selectedProvider.credentialHint }}
            </span>
          </span>
          <button
            class="button rounded-full text-xs px-6 py-2"
            :class="loading ? 'button-disabled' : 'button-primary'"
            :disabled="loading"
          >
            {{ loading ? 'Searching…' : 'Search' }}
          </button>
        </div>
      </form>

      <div v-if="error" class="flex-none text-sm text-red-600 dark:text-red-400 break-words">{{ error }}</div>

      <div class="grow overflow-hidden grid gap-3" :class="preview ? 'grid-cols-2' : 'grid-cols-1'">
        <div class="overflow-y-auto pr-1">
          <div v-if="!loading && searched && results.length === 0" class="text-sm text-neutral-500 p-4 text-center">
            No results.
          </div>
          <div
            v-for="r in results"
            :key="r.candidate.id"
            class="p-2 mb-1 rounded border border-transparent hover:border-neutral-200 hover:bg-neutral-50 dark:hover:bg-neutral-900 dark:hover:border-neutral-700 cursor-pointer"
            :class="{ 'border-neutral-300 bg-neutral-50 dark:bg-neutral-900 dark:border-neutral-600': previewId === r.candidate.id }"
            @click="doPreview(r)"
          >
            <div class="flex justify-between gap-2">
              <div class="min-w-0">
                <div class="font-bold text-sm text-neutral-800 dark:text-neutral-200 truncate">{{ r.candidate.title }}</div>
                <div class="text-xs text-neutral-500 dark:text-neutral-400 truncate">
                  {{ r.candidate.artist }}<span v-if="r.candidate.album"> · {{ r.candidate.album }}</span>
                </div>
              </div>
              <div class="flex-none text-xs font-bold text-neutral-700 dark:text-neutral-300">
                {{ formatDuration(r.candidate.duration) }}
              </div>
            </div>
            <div class="flex flex-wrap items-center gap-1 mt-1">
              <MatchBadge :value="r.durationMatch" label="duration" title="Duration match with the local file" />
              <MatchBadge :value="r.titleMatch" label="title" />
              <MatchBadge v-if="r.albumMatch !== null && r.albumMatch !== undefined" :value="r.albumMatch" label="album" />
              <span v-if="r.candidate.instrumental" class="text-gray-200 font-bold text-[0.67rem] bg-gray-500 rounded px-1 py-0.5">Instrumental</span>
              <span v-else-if="r.candidate.hasSynced" class="text-green-200 font-bold text-[0.67rem] bg-green-800 rounded px-1 py-0.5">Synced</span>
              <span v-else-if="r.candidate.hasPlain" class="text-gray-200 font-bold text-[0.67rem] bg-gray-800 rounded px-1 py-0.5">Plain</span>
              <div class="grow" />
              <button
                class="button button-primary rounded-full text-[0.7rem] px-3 py-0.5"
                :disabled="applying"
                @click.stop="doApply(r)"
              >
                Apply
              </button>
            </div>
          </div>
        </div>

        <div v-if="preview" class="overflow-hidden flex flex-col gap-2">
          <div class="flex-none flex items-center gap-2 text-xs">
            <span v-if="previewLoading" class="text-neutral-500">Loading preview…</span>
            <template v-else>
              <span v-if="preview.synced" class="text-green-200 font-bold bg-green-800 rounded px-1 py-0.5">Synced</span>
              <span v-else-if="preview.plain" class="text-gray-200 font-bold bg-gray-800 rounded px-1 py-0.5">Plain only</span>
              <span v-else-if="preview.instrumental" class="text-gray-200 font-bold bg-gray-500 rounded px-1 py-0.5">Instrumental</span>
              <span v-else class="text-red-500">No lyrics returned</span>
            </template>
          </div>
          <pre class="grow overflow-auto text-xs whitespace-pre-wrap p-2 rounded bg-neutral-100 dark:bg-neutral-900 text-neutral-800 dark:text-neutral-300">{{ preview.synced || preview.plain || '' }}</pre>
        </div>
      </div>

      <div class="flex-none flex items-center justify-between">
        <CheckboxButton id="pp-export-sidecar" v-model="exportSidecar" name="pp-export-sidecar">
          Also write the .lrc/.txt file next to the audio file (same file name)
        </CheckboxButton>
      </div>
    </div>
  </BaseModal>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { useToast } from 'vue-toastification'
import BaseModal from '@/components/common/BaseModal.vue'
import CheckboxButton from '@/components/common/CheckboxButton.vue'
import MatchBadge from './MatchBadge.vue'
import { loadProviders, getLastProvider, setLastProvider, formatDuration } from '@/composables/plusplus.js'

const props = defineProps({ track: { type: Object, default: null } })
const emit = defineEmits(['close'])
const toast = useToast()

const providers = ref([])
const provider = ref(getLastProvider())
const title = ref(props.track?.title || '')
const artist = ref(props.track?.artist_name || '')
const album = ref(props.track?.album_name || '')
const results = ref([])
const loading = ref(false)
const searched = ref(false)
const error = ref('')
const preview = ref(null)
const previewId = ref(null)
const previewLoading = ref(false)
const applying = ref(false)
const exportSidecar = ref(true)

const selectedProvider = computed(() => providers.value.find(p => p.id === provider.value))

const doSearch = async () => {
  loading.value = true
  error.value = ''
  preview.value = null
  previewId.value = null
  setLastProvider(provider.value)
  try {
    results.value = await invoke('provider_search_tracks', {
      provider: provider.value,
      title: title.value,
      artist: artist.value,
      album: album.value,
      duration: props.track?.duration ?? null,
    })
  } catch (e) {
    results.value = []
    error.value = String(e)
  } finally {
    loading.value = false
    searched.value = true
  }
}

let previewSeq = 0
const doPreview = async r => {
  const seq = ++previewSeq
  previewId.value = r.candidate.id
  preview.value = {}
  previewLoading.value = true
  try {
    const lyrics = await invoke('provider_fetch_lyrics', {
      provider: r.candidate.provider,
      candidateId: r.candidate.id,
    })
    if (seq === previewSeq) preview.value = lyrics
  } catch (e) {
    if (seq === previewSeq) {
      preview.value = null
      error.value = String(e)
    }
  } finally {
    if (seq === previewSeq) previewLoading.value = false
  }
}

const doApply = async r => {
  if (!props.track) return
  applying.value = true
  try {
    const res = await invoke('provider_apply_lyrics', {
      trackId: props.track.id,
      provider: r.candidate.provider,
      candidateId: r.candidate.id,
      exportSidecar: exportSidecar.value,
    })
    toast.success(res.message)
    if (!res.hasSynced && res.hasPlain) {
      toast.info('Only plain lyrics: right-click the track → "AI sync (Whisper)" to synchronize them.')
    }
    emit('close')
  } catch (e) {
    toast.error(String(e))
  } finally {
    applying.value = false
  }
}

onMounted(async () => {
  try {
    providers.value = await loadProviders(true)
    if (!providers.value.some(p => p.id === provider.value)) provider.value = 'lrclib'
  } catch (e) {
    error.value = String(e)
  }
  if (title.value) doSearch()
})
</script>
