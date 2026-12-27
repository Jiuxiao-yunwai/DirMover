<script setup lang="ts">
import { computed, ref } from "vue";
import AppIcon from "@/components/base/AppIcon.vue";
import BaseButton from "@/components/base/BaseButton.vue";
import { api } from "@/services/api";
import { invokeCommand, normalizeAppError } from "@/services/tauri";
import type { AppSettings, BootstrapData } from "@/types/domain";
import { formatBytes } from "@/utils/format";

const props = defineProps<{ bootstrap: BootstrapData }>();
const emit = defineEmits<{
  status: [message: string];
  busy: [busy: boolean];
  refreshData: [];
  notify: [message: string, tone?: "info" | "success" | "warning" | "error"];
}>();

const busy = ref(false);
const updateVersion = ref<string | null>(null);
const updateMessage = ref("");
const updating = ref(false);

async function updateApp(install: boolean): Promise<void> {
  if (updating.value) return;
  updating.value = true;
  try {
    if (install && updateVersion.value) {
      updateMessage.value = "正在下载安装包，校验完成后将退出并启动安装…";
      await invokeCommand("install_update", { version: updateVersion.value });
    } else {
      updateVersion.value = null;
      updateMessage.value = "正在检查 GitHub 正式版…";
      updateVersion.value = await invokeCommand<string | null>("check_update");
      updateMessage.value = updateVersion.value
        ? `发现新版本 v${updateVersion.value}。`
        : "当前没有更高的正式版本。";
    }
  } catch (error: unknown) {
    updateVersion.value = null;
    updateMessage.value = normalizeAppError(error).message;
  } finally {
    updating.value = false;
  }
}

const hasOnlySystemDrive = computed(
  () => props.bootstrap.drives.filter((drive) => drive.fixed).length <= 1,
);

const updateSettings = async (
  transform: (settings: AppSettings) => AppSettings,
  message: string,
): Promise<void> => {
  busy.value = true;
  emit("busy", true);
  try {
    await api.saveSettings(transform(structuredClone(props.bootstrap.settings)));
    emit("notify", message, "success");
    emit("refreshData");
  } catch (error: unknown) {
    emit("notify", normalizeAppError(error).message, "error");
  } finally {
    busy.value = false;
    emit("busy", false);
  }
};

const chooseManagedRoot = async (): Promise<void> => {
  const selected = await api.chooseDirectory("选择统一托管根目录");
  if (!selected) return;
  await updateSettings(
    (settings) => ({ ...settings, managedRoot: selected }),
    "统一托管位置已更新。",
  );
};

const chooseCategoryRoot = async (key: string, label: string): Promise<void> => {
  const selected = await api.chooseDirectory(`选择 ${label} 的托管位置`);
  if (!selected) return;
  await updateSettings(
    (settings) => ({
      ...settings,
      categoryRoots: { ...settings.categoryRoots, [key]: selected },
    }),
    `${label} 的独立位置已更新。`,
  );
};

const useAutomatic = async (): Promise<void> => {
  await updateSettings(
    (settings) => ({ ...settings, managedRoot: null }),
    "已恢复自动选择统一根目录。",
  );
};

const clearCategoryRoots = async (): Promise<void> => {
  await updateSettings(
    (settings) => ({ ...settings, categoryRoots: {} }),
    "已清除所有分类独立位置。",
  );
};

const openManagedRoot = async (): Promise<void> => {
  try {
    await api.openManagedRoot();
  } catch (error: unknown) {
    emit("notify", normalizeAppError(error).message, "error");
  }
};
</script>

<template>
  <section class="view">
    <header class="page-header">
      <h1>设置</h1>
    </header>

    <section class="panel settings-section update-section">
      <header>
        <div>
          <h2><AppIcon name="refresh" />软件更新</h2>
          <span>当前版本 v{{ bootstrap.version }}</span>
        </div>
        <div class="actions">
          <BaseButton :disabled="updating" @click="updateApp(false)">检查更新</BaseButton>
          <BaseButton v-if="updateVersion" variant="primary" :disabled="updating" @click="updateApp(true)">
            下载并安装
          </BaseButton>
        </div>
      </header>
      <p v-if="updateMessage" role="status">{{ updateMessage }}</p>
      <p v-if="updateVersion">下载完成后将退出并启动 MSI 安装。使用便携版时，新版本会安装到系统，原 EXE 仍保留。</p>
    </section>

    <div v-if="hasOnlySystemDrive" class="warning-strip">
      当前只检测到一个固定 NTFS 分区，默认托管将回退到 C 盘；迁移同分区目录时仍需另选其他分区。
    </div>

    <section class="panel settings-section">
      <header>
        <div class="managed-root">
          <h2><AppIcon name="drive" />托管位置</h2>
          <span>{{ bootstrap.settings.managedRoot ? '统一根目录' : '自动选择' }} · {{ bootstrap.settings.managedRoot ?? bootstrap.automaticManagedRoot ?? "暂无可用磁盘" }}</span>
        </div>
        <div class="actions">
          <BaseButton variant="primary" :disabled="busy" @click="chooseManagedRoot">
            更改统一根目录
          </BaseButton>
          <BaseButton :disabled="busy" @click="useAutomatic">恢复自动选择</BaseButton>
          <BaseButton :disabled="busy" @click="openManagedRoot">打开目录</BaseButton>
        </div>
      </header>

      <div class="drive-strip">
        <div v-for="drive in bootstrap.drives" :key="drive.root">
          <strong>{{ drive.root }} · {{ formatBytes(drive.totalBytes) }}</strong>
          <span>{{ drive.fileSystem }} · 可用 {{ formatBytes(drive.freeBytes) }}</span>
        </div>
      </div>
    </section>

    <section class="panel settings-section">
      <header><h2><AppIcon name="folder" />分类托管位置</h2></header>
      <div class="category-list">
        <div
          v-for="location in bootstrap.managedLocations"
          :key="location.key"
          class="category-row"
        >
          <div>
            <strong>{{ location.label }}</strong>
            <span :class="{ overridden: location.overridden }">{{ location.overridden ? "独立设置" : "跟随统一根目录" }}</span>
          </div>
          <code :title="location.path ?? '不可用'">
            {{ location.path ?? "不可用（没有其他固定 NTFS 分区）" }}
          </code>
          <BaseButton
            size="small"
            :disabled="busy"
            @click="chooseCategoryRoot(location.key, location.label)"
          >
            更改
          </BaseButton>
        </div>
      </div>

      <footer>
        <BaseButton
          :disabled="
            busy || Object.keys(bootstrap.settings.categoryRoots).length === 0
          "
          @click="clearCategoryRoots"
        >
          清除分类独立设置
        </BaseButton>
      </footer>
    </section>
  </section>
</template>

<style scoped>
.view {
  height: 100%;
  overflow: auto;
  padding: var(--space-4) var(--space-5) var(--space-5);
}

.page-header { margin-bottom: var(--space-4); }
.managed-root { min-width: 0; overflow-wrap: anywhere; }
.managed-root span { color: var(--text-secondary); font-size: 13px; user-select: text; }
.category-row span.overridden { color: var(--accent); }
.warning-strip {
  margin-bottom: var(--space-3);
  padding: var(--space-3);
  border: 1px solid color-mix(in srgb, var(--warning) 40%, var(--border-subtle));
  border-radius: var(--radius-medium);
  color: var(--warning);
  background: var(--warning-subtle);
  font-size: var(--font-size-small);
}

.settings-section + .settings-section,
.update-section {
  margin-bottom: var(--space-3);
}

.settings-section:has(+ .settings-section) {
  margin-bottom: var(--space-3);
}

.update-section span,
.update-section p {
  color: var(--text-secondary);
  font-size: var(--font-size-small);
}

.update-section p {
  padding: var(--space-2) var(--space-4);
}

.settings-section > header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-4);
  padding: var(--space-4);
  border-bottom: 1px solid var(--border-subtle);
}

h2 {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--font-size-heading);
  font-weight: 600;
}

h2 svg { color: var(--accent); }
.actions {
  display: flex;
  flex-shrink: 0;
  gap: var(--space-2);
}

.drive-strip {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-5);
  padding: var(--space-3) var(--space-4);
  border-bottom: 1px solid var(--border-subtle);
  background: var(--surface-secondary);
}

.drive-strip div {
  display: grid;
}

.drive-strip span {
  color: var(--text-secondary);
  font-size: 12px;
}

.category-list {
  padding: 0 var(--space-4);
}

.category-row {
  display: grid;
  min-height: 58px;
  grid-template-columns: 160px minmax(0, 1fr) auto;
  align-items: center;
  gap: var(--space-3);
  border-bottom: 1px solid var(--border-subtle);
}

.category-row { font-size: 13px; }
.category-row > div {
  display: grid;
}

.category-row span {
  color: var(--text-secondary);
  font-size: 12px;
}

code {
  user-select: text;
  overflow: hidden;
  color: var(--text-secondary);
  font-family: var(--font-family);
  font-size: 12px;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.settings-section > footer {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-4);
  background: var(--surface-secondary);
}
</style>
