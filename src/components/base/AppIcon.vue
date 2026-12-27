<script setup lang="ts">
const paths = {
  panel: "M4 4h16a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1ZM9 4v16",
  drive: "M3 12.5 5.7 5a1.6 1.6 0 0 1 1.5-1h9.6a1.6 1.6 0 0 1 1.5 1l2.7 7.5M3 13a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Zm4 2.5h.1m3.4 0h.1",
  screen: "M3 5q0-1 1-1h16q1 0 1 1v11H3ZM8 20h8m-4 0v-4",
  shield: "M12 2 4 5v6c0 4.8 3.3 8.2 8 11 4.7-2.8 8-6.2 8-11V5Zm-3 10 2 2 4-5",
  scan: "M3 9V5q0-2 2-2h4m6 0h4q2 0 2 2v4m0 6v4q0 2-2 2h-4m-6 0H5q-2 0-2-2v-4m0-3h18",
  refresh: "M20 9a8.5 8.5 0 0 0-15-2L3 10m0-6v6h6m-5 5a8.5 8.5 0 0 0 15 2l2-3m0 6v-6h-6",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0Zm-2 5 6 6",
  chart: "M3 3v18h18M6 15l5-6 4 3 6-8",
  folder: "M2 6q0-2 2-2h5l2.5 3H20q2 0 2 2v9q0 2-2 2H4q-2 0-2-2ZM2 10h20",
  file: "M14 2H6Q4 2 4 4v16q0 2 2 2h12q2 0 2-2V8Zm0 0v6h6M8 12h8m-8 4h6",
  layers: "m2 7 10-5 10 5-10 5Zm0 5 10 5 10-5M2 17l10 5 10-5",
  archive: "M3 4h18v4H3ZM5 8v12h14V8m-9 5h4",
  tools: "M21 8a6 6 0 0 1-8 6l-7 7a2.2 2.2 0 0 1-3-3l7-7a6 6 0 0 1 7-8l-4 4 4 4 4-4Z",
  check: "m5 12 4.5 4.5L19 7",
  warning: "m10.3 4-8 14A1.7 1.7 0 0 0 4 21h16a1.7 1.7 0 0 0 1.7-3l-8-14a2 2 0 0 0-3.4 0ZM12 10v4m0 3h.01",
  back: "M9 5 3 11l6 6M4 11h10q6 0 6 6v2",
  close: "M6 6l12 12M6 18 18 6",
} as const;
export type IconName = "space" | "moves" | "links" | "settings" | "help" | keyof typeof paths;
withDefaults(defineProps<{ name: IconName; size?: number }>(), { size: 17 });
</script>

<template>
  <svg :width="size" :height="size" viewBox="0 0 24 24" fill="none" aria-hidden="true">
    <template v-if="name === 'space'">
      <rect x="3.5" y="3.5" width="7" height="7" rx="1.5" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1.5" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1.5" />
      <rect x="13.5" y="13.5" width="7" height="7" rx="1.5" />
    </template>
    <template v-else-if="name === 'moves'">
      <path d="M4 7h14m-3.5-3.5L18 7l-3.5 3.5" />
      <path d="M20 17H6m3.5-3.5L6 17l3.5 3.5" />
    </template>
    <template v-else-if="name === 'links'">
      <path d="m9.5 14.5 5-5" />
      <path d="m7.1 16.9-1 1a3.5 3.5 0 0 1-5-5l3-3a3.5 3.5 0 0 1 5 0" />
      <path d="m16.9 7.1 1-1a3.5 3.5 0 1 1 5 5l-3 3a3.5 3.5 0 0 1-5 0" />
    </template>
    <template v-else-if="name === 'settings'">
      <path d="M4 6h5m6 0h5M4 12h9m6 0h1M4 18h2m6 0h8" />
      <circle cx="12" cy="6" r="2" />
      <circle cx="16" cy="12" r="2" />
      <circle cx="9" cy="18" r="2" />
    </template>
    <template v-else-if="name === 'help'">
      <circle cx="12" cy="12" r="9" />
      <path d="M9.6 9a2.6 2.6 0 1 1 3.2 2.5c-.8.3-.8.9-.8 1.5" />
      <path d="M12 17h.01" />
    </template>
    <path v-else :d="paths[name]" />
  </svg>
</template>

<style scoped>
svg {
  display: block;
  flex-shrink: 0;
  stroke: currentColor;
  stroke-width: 1.7;
  stroke-linecap: round;
  stroke-linejoin: round;
}
</style>
