<script setup lang="ts">
import { computed, ref, watch } from "vue";
import AppIcon from "@/components/base/AppIcon.vue";
import appIcon from "../../src-tauri/icons/app-icon.svg";
import { formatBytes } from "@/utils/format";
import type { BootstrapData, ThemePreference } from "@/types/domain";

export type ViewKey = "space" | "moves" | "links" | "settings" | "help";

const props = defineProps<{
  bootstrap: BootstrapData;
  activeView: ViewKey;
  isAdministrator: boolean;
  theme: ThemePreference;
  status: string;
  busy: boolean;
}>();

defineEmits<{
  navigate: [view: ViewKey];
  "update:theme": [theme: ThemePreference];
}>();

const navigation: Array<{ key: ViewKey; label: string; icon: ViewKey }> = [
  { key: "space", label: "空间分析", icon: "space" },
  { key: "moves", label: "迁移记录", icon: "moves" },
  { key: "links", label: "链接检测", icon: "links" },
  { key: "settings", label: "设置", icon: "settings" },
  { key: "help", label: "帮助", icon: "help" },
];

const drives = computed(() => props.bootstrap.drives
  .filter(drive => drive.ready && drive.fixed && drive.totalBytes > 0)
  .map(drive => ({ ...drive, used: Math.max(0, Math.min(100, 100 * (1 - drive.freeBytes / drive.totalBytes))) })));

const sidebarStorageKey = "dirmover.sidebar.collapsed";
const collapsed = ref(localStorage.getItem(sidebarStorageKey) === "true");
const anomalies = computed(() => props.bootstrap.moves.filter(row => row.repairLabel || row.recoveryAvailable).length);

watch(collapsed, (value) => {
  localStorage.setItem(sidebarStorageKey, String(value));
});
</script>

<template>
  <div class="app-layout" :class="{ collapsed }">
    <aside class="sidebar">
      <div class="brand">
        <button
          class="brand-logo"
          type="button"
          :disabled="!collapsed"
          :title="collapsed ? '展开菜单' : undefined"
          :aria-label="collapsed ? '展开菜单' : 'DirMover'"
          @click="collapsed = false"
        >
          <img class="brand-mark" :src="appIcon" alt="" width="38" height="38" />
          <span class="expand-chevron" aria-hidden="true">
            <svg viewBox="0 0 10 16" fill="none">
              <path d="m3 3 5 5-5 5" />
            </svg>
          </span>
        </button>
        <div class="brand-copy">
          <strong>DirMover</strong>
          <span class="version-label">v{{ bootstrap.version }}</span>
        </div>
        <button
          class="collapse-toggle"
          type="button"
          :title="collapsed ? '展开菜单' : '折叠菜单'"
          :aria-label="collapsed ? '展开菜单' : '折叠菜单'"
          @click="collapsed = !collapsed"
        >
          <AppIcon name="panel" :size="18" />
        </button>
      </div>

      <nav aria-label="主导航">
        <button
          v-for="item in navigation"
          :key="item.key"
          type="button"
          :title="item.key === 'moves' && anomalies ? `有 ${anomalies} 条迁移记录需要检查` : collapsed ? item.label : undefined"
          :class="{ active: activeView === item.key }"
          :aria-current="activeView === item.key ? 'page' : undefined"
          @click="$emit('navigate', item.key)"
        >
          <span class="nav-icon" aria-hidden="true">
            <AppIcon :name="item.icon" :size="19" />
          </span>
          <strong class="nav-label">{{ item.label }}</strong>
          <span v-if="item.key === 'moves' && anomalies" class="anomaly-count" :aria-label="`${anomalies} 条异常`">{{ anomalies }}</span>
        </button>
      </nav>

      <section v-if="!collapsed && drives.length" class="volumes" aria-label="本机磁盘">
        <h2>本机磁盘</h2>
        <div
          v-for="drive in drives" :key="drive.root" class="volume"
          :title="`${drive.root} · ${drive.fileSystem} · 已用 ${Math.round(drive.used)}% · 总计 ${formatBytes(drive.totalBytes)}`"
        >
          <div class="volume-title">
            <AppIcon name="drive" :size="16" />
            <strong>{{ drive.root.slice(0, 2) }}</strong>
            <span>{{ formatBytes(drive.freeBytes) }} 可用</span>
          </div>
          <div class="track" aria-hidden="true">
            <span :class="{ low: drive.used >= 90 }" :style="{ width: drive.used + '%' }" />
          </div>
        </div>
      </section>

      <div v-if="!collapsed" class="sidebar-footer">
        <label class="theme-control">
          <AppIcon name="screen" /><span>主题</span>
          <select
            :value="theme"
            @change="
              $emit(
                'update:theme',
                ($event.target as HTMLSelectElement).value as ThemePreference,
              )
            "
          >
            <option value="system">跟随系统</option>
            <option value="light">浅色</option>
            <option value="dark">深色</option>
          </select>
        </label>
      </div>
    </aside>

    <section class="workspace">
      <main>
        <slot />
      </main>
      <footer class="statusbar">
        <span class="status-dot" :class="{ busy }" />
        <span class="status-message" role="status" :title="status">{{ status }}</span>
        <span class="status-spacer" />
        <span class="engine-state">
          <AppIcon name="shield" :size="15" />{{ isAdministrator ? "管理员模式" : "普通模式" }}
        </span>
        <span v-if="collapsed">v{{ bootstrap.version }}</span>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.app-layout {
  display: flex;
  height: 100vh;
  background: var(--surface-app);
  overflow: hidden;
}
.sidebar {
  display: grid;
  grid-template-rows: auto 1fr auto auto;
  min-width: 0;
  flex: 0 0 var(--sidebar-width);
  padding: 0 12px;
  border-right: 1px solid var(--border-subtle);
  background: var(--surface-sidebar);
  user-select: none;
}
.brand, .volume-title, .theme-control, .engine-state, .statusbar, nav button {
  display: flex;
  align-items: center;
}
.brand { gap: 10px; min-height: 84px; padding: 0 6px; }
.brand-logo, .collapse-toggle {
  display: grid;
  position: relative;
  place-items: center;
  background: transparent;
  padding: 0;
  border-radius: var(--radius-small);
}
.brand-mark { display: block; filter: drop-shadow(0 2px 2px rgb(13 34 70 / 10%)); }
.brand-copy { display: grid; flex: 1; white-space: nowrap; }
.brand strong { font: 700 17px/1.35 "Segoe UI", sans-serif; letter-spacing: -0.4px; }
.version-label { font-size: 12px; color: var(--text-secondary); user-select: text; }
.collapse-toggle { width: 27px; height: 30px; color: var(--text-secondary); }
.collapse-toggle:hover, nav button:hover { background: var(--surface-hover); color: var(--text-primary); }
.expand-chevron { display: none; }
nav { display: flex; flex-direction: column; gap: 5px; }
nav button {
  position: relative;
  min-height: 42px;
  padding: 0 14px;
  gap: 12px;
  color: var(--text-secondary);
  background: transparent;
  border-radius: 8px;
  white-space: nowrap;
  transition: color var(--duration-fast), background var(--duration-fast);
}
nav button:nth-child(4) { margin-top: 20px; }
nav button:nth-child(4)::before {
  content: "";
  position: absolute;
  top: -13px;
  inset-inline: 6px;
  border-top: 1px solid var(--border-subtle);
}
nav button.active { background: var(--accent-subtle); color: var(--accent); }
.nav-label { font-weight: 500; }
.active .nav-label { font-weight: 650; }
.anomaly-count {
  margin-left: auto;
  min-width: 20px;
  padding: 1px 5px;
  border-radius: 6px;
  color: var(--warning);
  background: var(--warning-subtle);
  font-size: 12px;
  font-weight: 650;
}
.volumes {
  min-height: 0;
  max-height: 34vh;
  overflow: auto;
  padding: 0 10px 20px;
  font-variant-numeric: tabular-nums;
}
.volumes h2 { font-size: 12px; font-weight: 500; color: var(--text-secondary); }
.volume { margin-top: 15px; }
.volume-title { gap: 6px; font-size: 13px; }
.volume-title span { margin-left: auto; font-size: 12px; color: var(--text-secondary); }
.track { height: 5px; background: var(--surface-tertiary); margin-top: 7px; border-radius: 4px; }
.track span { display: block; height: 100%; background: var(--data-blue); border-radius: inherit; }
.track .low { background: var(--warning); }
.sidebar-footer { padding: 16px 6px; border-top: 1px solid var(--border-subtle); }
.theme-control { gap: 7px; color: var(--text-secondary); font-size: 13px; }
select {
  margin-left: auto;
  padding: 0 6px;
  height: 30px;
  color: var(--text-primary);
  border: 1px solid var(--border-subtle);
  background: var(--surface-primary);
  border-radius: var(--radius-small);
}
.collapsed .sidebar { flex-basis: 68px; padding: 0 10px; }
.collapsed .brand, .collapsed nav button { justify-content: center; padding: 0; }
.collapsed .brand-copy, .collapsed .collapse-toggle { display: none; }
.collapsed .nav-label { position: absolute; width: 1px; clip-path: inset(50%); }
.collapsed .anomaly-count { position: absolute; top: 0; right: 0; font-size: 10px; min-width: 16px; padding: 0 4px; }
.collapsed .brand-logo:is(:hover,:focus-visible) .expand-chevron {
  display: grid;
  position: absolute;
  place-items: center;
  inset: 0;
  background: var(--accent-subtle);
  border-radius: 8px;
}
.expand-chevron svg { width: 10px; height: 16px; stroke: var(--accent); stroke-width: 1.8; }
.workspace {
  display: grid;
  flex: 1;
  min-width: 0;
  grid-template-rows: minmax(0, 1fr) var(--status-height);
}
main { min-width: 0; min-height: 0; overflow: hidden; }
.statusbar {
  gap: 8px;
  padding: 0 var(--space-5);
  border-top: 1px solid var(--border-subtle);
  color: var(--text-secondary);
  background: var(--surface-sidebar);
  font-size: 12px;
  white-space: nowrap;
  min-width: 0;
}
.status-message { overflow: hidden; text-overflow: ellipsis; }
.status-spacer { flex: 1; }
.engine-state { gap: 5px; }
.status-dot { flex: 0 0 7px; height: 7px; border-radius: 50%; background: var(--success); }
.status-dot.busy { background: var(--accent); animation: pulse 1.2s ease-in-out infinite; }
@keyframes pulse { 50% { opacity: 0.35; } }
@media (max-width: 1100px) {
  .sidebar { padding-inline: 9px; }
  .brand { gap: 7px; padding-inline: 2px; }
  .volumes { padding-inline: 6px; }
  .sidebar-footer { padding-inline: 3px; }
}
</style>
