import { ref } from 'vue'
import { useModal } from 'vue-final-modal'
import { invoke } from '@tauri-apps/api/core'
import PlusSettings from '@/components/plusplus/PlusSettings.vue'
import ProviderSearch from '@/components/plusplus/ProviderSearch.vue'
import AlbumLyricsSearch from '@/components/plusplus/AlbumLyricsSearch.vue'
import AiSync from '@/components/plusplus/AiSync.vue'

const providers = ref([])
const providerSearchTrack = ref(null)
const albumSearchAlbum = ref(null)
const aiSyncTrack = ref(null)

const LAST_PROVIDER_KEY = 'lrcgetpp.lastProvider'

export async function loadProviders(force = false) {
  if (force || providers.value.length === 0) {
    providers.value = await invoke('list_lyrics_providers')
  }
  return providers.value
}

export function getLastProvider(fallback = 'lrclib') {
  try {
    return localStorage.getItem(LAST_PROVIDER_KEY) || fallback
  } catch {
    return fallback
  }
}

export function setLastProvider(id) {
  try {
    localStorage.setItem(LAST_PROVIDER_KEY, id)
  } catch {
    /* storage unavailable */
  }
}

export function formatDuration(seconds) {
  if (seconds === null || seconds === undefined || Number.isNaN(seconds)) return '--:--'
  const s = Math.round(seconds)
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}

export function usePlusPlus() {
  const settingsModal = useModal({
    component: PlusSettings,
    attrs: {
      onClose() {
        settingsModal.close()
      },
      onClosed() {
        loadProviders(true).catch(() => {})
      },
    },
  })

  const providerSearchModal = useModal({
    component: ProviderSearch,
    attrs: {
      track: providerSearchTrack,
      onClose() {
        providerSearchModal.close()
      },
      onClosed() {
        providerSearchTrack.value = null
      },
    },
  })

  const albumSearchModal = useModal({
    component: AlbumLyricsSearch,
    attrs: {
      album: albumSearchAlbum,
      onClose() {
        albumSearchModal.close()
      },
      onClosed() {
        albumSearchAlbum.value = null
      },
    },
  })

  const aiSyncModal = useModal({
    component: AiSync,
    attrs: {
      track: aiSyncTrack,
      onClose() {
        aiSyncModal.close()
      },
      onClosed() {
        aiSyncTrack.value = null
      },
    },
  })

  return {
    openPlusSettings: () => settingsModal.open(),
    openProviderSearch: track => {
      providerSearchTrack.value = track
      providerSearchModal.open()
    },
    openAlbumLyricsSearch: album => {
      albumSearchAlbum.value = album
      albumSearchModal.open()
    },
    openAiSync: track => {
      aiSyncTrack.value = track
      aiSyncModal.open()
    },
  }
}
