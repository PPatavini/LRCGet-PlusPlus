<template>
  <BaseModal
    :title="$t('AI sync with Whisper')"
    content-class="w-full h-[85vh] max-w-screen-md"
    background="non-interactive"
    :lock-scroll="true"
    @close="emit('close')"
  >
    <div class="h-full overflow-hidden flex flex-col gap-3">
      <div class="flex-none text-sm text-neutral-700 dark:text-neutral-300">
        <b>{{ track?.title }}</b> — {{ track?.artist_name }} ({{ formatDuration(track?.duration) }})
      </div>

      <div v-if="model && !model.downloaded" class="flex-none p-3 rounded bg-amber-100 dark:bg-amber-900/40 text-sm text-amber-900 dark:text-amber-200 flex items-center justify-between gap-2">
        <span>{{ $t('Model {id} ({size} MB) is not downloaded yet.', { id: model.id, size: model.sizeMb }) }}</span>
        <button class="button button-primary rounded-full text-xs px-4 py-1" :disabled="downloading" @click="downloadModel">
          {{ downloading ? $t('Downloading {percent}%', { percent: downloadPercent }) : $t('Download now') }}
        </button>
      </div>

      <div class="grow overflow-hidden grid grid-cols-2 gap-3">
        <div class="flex flex-col overflow-hidden">
          <label class="group-label mb-1">
            {{ $t('Plain lyrics') }} <span v-if="plainSource" class="font-normal normal-case">({{ $t('from {source}', { source: plainSource }) }})</span>
          </label>
          <textarea
            v-model="plain"
            class="textarea grow text-xs p-2 resize-none"
            :placeholder="loadingPlain ? $t('Looking for plain lyrics (library, LRCLIB, providers, Genius)…') : $t('No plain lyrics found. Paste them here, one line per lyric line: Whisper only syncs existing lyrics.')"
            :disabled="running"
          />
        </div>
        <div class="flex flex-col overflow-hidden">
          <label class="group-label mb-1 flex items-center gap-2">
            {{ $t('Synced result') }}
            <MatchBadge v-if="result" :value="result.matchedPercent" :label="$t('words matched')" :title="$t('Share of lyric words Whisper recognized')" />
          </label>
          <textarea v-model="lrc" class="textarea grow text-xs p-2 resize-none font-mono" :disabled="running" :placeholder="$t('The synced LRC appears here — you can edit it before saving.')" />
        </div>
      </div>

      <div v-if="running" class="flex-none">
        <div class="text-xs text-neutral-600 dark:text-neutral-400 mb-1">{{ stageLabel }} {{ percent }}%</div>
        <div class="h-1.5 rounded bg-neutral-200 dark:bg-neutral-700 overflow-hidden">
          <div class="h-full bg-hoa-1100 transition-all" :style="{ width: `${percent}%` }" />
        </div>
      </div>
      <div v-if="result && result.matchedPercent < 40" class="flex-none text-xs text-amber-700 dark:text-amber-400">
        {{ $t('Low recognition ({percent}%): {interpolated}/{total} lines were interpolated. Check the timings in the editor, or try a larger model.', { percent: Math.round(result.matchedPercent), interpolated: result.interpolatedLines, total: result.totalLines }) }}
      </div>
      <div v-if="error" class="flex-none text-sm text-red-600 dark:text-red-400 break-words">{{ error }}</div>

      <div class="flex-none flex items-center justify-between gap-2">
        <CheckboxButton id="pp-ai-export" v-model="exportSidecar" name="pp-ai-export">
          {{ $t('Write the .lrc next to the audio file') }}
        </CheckboxButton>
        <div class="flex gap-2">
          <button
            class="button rounded-full text-xs px-5 py-2"
            :class="canRun ? 'button-normal' : 'button-disabled'"
            :disabled="!canRun"
            @click="run"
          >
            {{ running ? $t('Syncing…') : result ? $t('Run again') : $t('Synchronize') }}
          </button>
          <button
            class="button rounded-full text-xs px-5 py-2"
            :class="lrc && !running ? 'button-primary' : 'button-disabled'"
            :disabled="!lrc || running"
            @click="save"
          >
            {{ $t('Save') }}
          </button>
        </div>
      </div>
    </div>
  </BaseModal>
</template>

<script setup>
import { t } from '@/i18n/index.js'
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useToast } from 'vue-toastification'
import BaseModal from '@/components/common/BaseModal.vue'
import CheckboxButton from '@/components/common/CheckboxButton.vue'
import MatchBadge from './MatchBadge.vue'
import { formatDuration } from '@/composables/plusplus.js'

const props = defineProps({ track: { type: Object, default: null } })
const emit = defineEmits(['close'])
const toast = useToast()

const plain = ref('')
const plainSource = ref('')
const loadingPlain = ref(true)
const lrc = ref('')
const result = ref(null)
const running = ref(false)
const stage = ref('')
const percent = ref(0)
const error = ref('')
const exportSidecar = ref(true)
const model = ref(null)
const downloading = ref(false)
const downloadPercent = ref(0)
const unlisteners = []

const stageLabel = computed(
  () =>
    ({
      decoding: t('Decoding audio…'),
      transcribing: t('Listening to the vocals (Whisper)…'),
      aligning: t('Aligning lyrics…'),
      done: t('Done'),
    })[stage.value] || t('Working…')
)
const canRun = computed(() => !running.value && plain.value.trim() && model.value?.downloaded)

const loadModel = async () => {
  const [settings, models] = await Promise.all([invoke('get_plus_settings'), invoke('whisper_list_models')])
  model.value = models.find(m => m.id === settings.whisperModel) || models[0]
}

const downloadModel = async () => {
  downloading.value = true
  try {
    await invoke('whisper_download_model', { modelId: model.value.id })
    await loadModel()
  } catch (e) {
    error.value = String(e)
  } finally {
    downloading.value = false
  }
}

const run = async () => {
  running.value = true
  error.value = ''
  percent.value = 0
  try {
    result.value = await invoke('ai_sync_track', { trackId: props.track.id, plainLyrics: plain.value })
    lrc.value = result.value.lrc
  } catch (e) {
    error.value = String(e)
  } finally {
    running.value = false
  }
}

const save = async () => {
  try {
    await invoke('save_generated_lyrics', {
      trackId: props.track.id,
      plain: plain.value,
      synced: lrc.value,
      exportSidecar: exportSidecar.value,
    })
    toast.success(t('AI-synced lyrics saved'))
    emit('close')
  } catch (e) {
    error.value = String(e)
  }
}

onMounted(async () => {
  unlisteners.push(
    await listen('whisper-sync-progress', event => {
      if (event.payload.trackId !== props.track?.id) return
      stage.value = event.payload.stage
      percent.value = event.payload.percent
    })
  )
  unlisteners.push(
    await listen('whisper-download-progress', event => {
      const { downloaded, total } = event.payload
      downloadPercent.value = total ? Math.round((downloaded / total) * 100) : 0
    })
  )
  try {
    await loadModel()
  } catch (e) {
    error.value = String(e)
  }
  try {
    const found = await invoke('find_plain_lyrics', { trackId: props.track.id })
    if (found && !plain.value.trim()) {
      plain.value = found.plain
      plainSource.value = found.source
    }
  } catch (e) {
    error.value = String(e)
  } finally {
    loadingPlain.value = false
  }
})

onUnmounted(() => unlisteners.forEach(u => u()))
</script>
