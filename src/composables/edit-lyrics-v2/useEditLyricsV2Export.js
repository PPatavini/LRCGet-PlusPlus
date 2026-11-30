import { t, tBackend } from '@/i18n/index.js'
import { invoke } from '@tauri-apps/api/core'
import { ref } from 'vue'

export function useEditLyricsV2Export({ audioSource, saveLyrics, serializedLyricsfile, toast }) {
  const isExporting = ref(false)

  const exportLyrics = async ({ plainText, syncedLrc, embedIntoTrack }) => {
    const formats = []

    if (plainText) {
      formats.push('txt')
    }

    if (syncedLrc) {
      formats.push('lrc')
    }

    if (embedIntoTrack) {
      formats.push('embedded')
    }

    if (formats.length === 0) {
      toast.error(t('Select at least one export format.'))
      return false
    }

    const didSave = await saveLyrics()
    if (!didSave) {
      return false
    }

    isExporting.value = true

    try {
      // Only library tracks can use embedIntoTrack
      const isLibraryTrack = audioSource.value?.type === 'library'

      const results = await invoke('export_lyrics', {
        trackId: isLibraryTrack ? audioSource.value.id : null,
        formats,
        lyricsfile: serializedLyricsfile.value,
      })

      const succeeded = results.filter(result => result.status.type === 'success')
      const failed = results.filter(result => result.status.type !== 'success')

      if (succeeded.length > 0 && failed.length === 0) {
        toast.success(
          succeeded.length === 1
            ? t('Exported to {format} successfully.', { format: succeeded[0].format })
            : t('Exported {count} lyrics targets successfully.', { count: succeeded.length })
        )
        return true
      }

      if (succeeded.length > 0) {
        toast.warning(t('Export completed with partial failures.'))
        return true
      }

      toast.error(failed.map(result => tBackend(result.status.message) || t('Unknown error')).join('; '))
      return false
    } catch (error) {
      console.error(error)
      toast.error(tBackend(error))
      return false
    } finally {
      isExporting.value = false
    }
  }

  return {
    exportLyrics,
    isExporting,
  }
}
