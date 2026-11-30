<template>
  <span
    class="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[0.67rem] font-bold whitespace-nowrap"
    :class="colorClass"
    :title="title"
  >
    <span v-if="label" class="opacity-80 font-normal">{{ label }}</span>
    <span>{{ value === null || value === undefined ? 'n/a' : `${Math.round(value)}%` }}</span>
  </span>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({
  value: { type: Number, default: null },
  label: { type: String, default: '' },
  title: { type: String, default: '' },
})

const colorClass = computed(() => {
  const v = props.value
  if (v === null || v === undefined) return 'bg-neutral-300 text-neutral-700 dark:bg-neutral-700 dark:text-neutral-300'
  if (v >= 90) return 'bg-green-700 text-green-50'
  if (v >= 70) return 'bg-lime-600 text-lime-50'
  if (v >= 50) return 'bg-amber-500 text-amber-950'
  return 'bg-red-700 text-red-50'
})
</script>
