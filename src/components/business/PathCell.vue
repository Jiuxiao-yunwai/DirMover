<script setup lang="ts">
import { computed } from "vue";

const props = defineProps<{ path: string }>();
const split = computed(() => Math.max(props.path.lastIndexOf("\\"), props.path.lastIndexOf("/")) + 1);
const drive = computed(() => props.path.match(/^[a-z]:[\\/]/i)?.[0] ?? "");
</script>

<template>
  <td :title="path" :aria-label="path">
    <strong>{{ path.slice(split) || path }}</strong>
    <span v-if="split && split < path.length" class="parent">
      <span>{{ drive }}</span>
      <span class="tail"><bdi dir="ltr">{{ path.slice(drive.length, split - 1) }}</bdi></span>
    </span>
  </td>
</template>

<style scoped>
strong, .tail {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
strong { color: var(--text-primary); font-weight: 600; }
.parent { display: flex; margin-top: 1px; font-size: 12px; }
.tail { direction: rtl; text-align: left; }
</style>
