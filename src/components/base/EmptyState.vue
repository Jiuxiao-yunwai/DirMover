<script setup lang="ts">
import AppIcon from "./AppIcon.vue";
defineProps<{
  title: string;
  description: string;
}>();
</script>

<template>
  <div class="empty-state">
    <div class="empty-mark"><AppIcon name="folder" :size="27" /></div>
    <strong>{{ title }}</strong>
    <p>{{ description }}</p>
    <slot />
  </div>
</template>

<style scoped>
.empty-state {
  display: grid;
  min-height: min(180px, 100%);
  height: 100%;
  overflow: auto;
  place-items: center;
  align-content: center;
  gap: var(--space-2);
  padding: var(--space-5);
  color: var(--text-secondary);
  text-align: center;
}

.empty-mark {
  display: grid;
  width: 50px;
  height: 50px;
  place-items: center;
  border-radius: var(--radius-large);
  background: var(--accent-subtle);
  color: var(--accent);
}

strong {
  color: var(--text-primary);
  font-weight: 600;
}

p {
  max-width: 420px;
  font-size: var(--font-size-small);
}
</style>
