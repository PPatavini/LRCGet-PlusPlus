<template>
  <BaseModal
    :title="$t('Spotify token')"
    content-class="w-full max-w-lg"
    body-class="flex flex-col gap-3"
    @close="emit('close')"
  >
    <p v-if="reason" class="text-sm text-amber-700 dark:text-amber-400">{{ reason }}</p>
    <p class="text-sm text-neutral-700 dark:text-neutral-300">
      {{ $t('Spotify lyrics need the token of your web player session. It lasts about one hour.') }}
    </p>
    <ol class="list-decimal pl-5 text-sm text-neutral-700 dark:text-neutral-300 flex flex-col gap-1">
      <li>
        {{ $t('Open') }}
        <a href="#" class="link" @click.prevent="openUrl('https://open.spotify.com')">open.spotify.com</a>
        {{ $t('and play any song with lyrics.') }}
      </li>
      <li>{{ $t('Press F12 → Network tab → type "color-lyrics" in the filter, then open the lyrics view.') }}</li>
      <li>{{ $t('Click the request → Headers → "authorization".') }}</li>
      <li>{{ $t('Copy everything after "Bearer " (it starts with BQ…) and paste it below.') }}</li>
    </ol>
    <input
      v-model="token"
      type="password"
      class="input w-full h-9 px-2"
      :placeholder="$t('Paste the token here')"
      @keydown.enter="save"
    />
    <div v-if="error" class="text-sm text-red-600 dark:text-red-400">{{ error }}</div>
    <div class="flex justify-end gap-2">
      <button class="button button-normal rounded-full text-xs px-5 py-2" @click="emit('close')">{{ $t('Cancel') }}</button>
      <button
        class="button rounded-full text-xs px-5 py-2"
        :class="token.trim() && !saving ? 'button-primary' : 'button-disabled'"
        :disabled="!token.trim() || saving"
        @click="save"
      >
        {{ $t('Save token') }}
      </button>
    </div>
  </BaseModal>
</template>

<script setup>
import { ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { open as openUrl } from '@tauri-apps/plugin-shell'
import { useToast } from 'vue-toastification'
import BaseModal from '@/components/common/BaseModal.vue'
import { t, tBackend } from '@/i18n/index.js'

defineProps({ reason: { type: String, default: '' } })
const emit = defineEmits(['close', 'saved'])
const toast = useToast()
const token = ref('')
const error = ref('')
const saving = ref(false)

const save = async () => {
  if (!token.value.trim()) return
  saving.value = true
  error.value = ''
  try {
    const settings = await invoke('set_spotify_auth_token', { token: token.value })
    toast.success(t('Spotify token saved: valid for about one hour'))
    emit('saved', settings)
    window.dispatchEvent(new Event('focus'))
    emit('close')
  } catch (e) {
    error.value = tBackend(String(e))
  } finally {
    saving.value = false
  }
}
</script>
