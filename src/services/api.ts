import { Channel } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  AppSettings,
  BootstrapData,
  FolderRow,
  FileUsage,
  FolderUsagePoint,
  LinkRow,
  MigrationPlan,
  MigrationRequest,
  MoveRow,
  RepairPreview,
  RepairRequest,
  ScanPage,
  ScanQuery,
  SpaceEstimate,
  TaskDescriptor,
  TaskEvent,
} from "@/types/domain";
import { invokeCommand } from "./tauri";
import { mergeTaskState } from "@/utils/taskState";

export const api = {
  bootstrap(): Promise<BootstrapData> {
    return invokeCommand("get_bootstrap_data");
  },

  saveSettings(settings: AppSettings): Promise<BootstrapData> {
    return invokeCommand("save_settings", { settings });
  },

  preview(path: string): Promise<FolderRow[]> {
    return invokeCommand("list_child_folders", { path });
  },

  startScan(
    root: string,
    force: boolean,
    onEvent: (event: TaskEvent) => void,
  ): Promise<TaskDescriptor> {
    return startTask("start_scan", { root, force }, onEvent);
  },

  cancelTask(taskId: string): Promise<TaskDescriptor> {
    return invokeCommand("cancel_task", { taskId });
  },

  scanPage(resultId: string, query: ScanQuery): Promise<ScanPage> {
    return invokeCommand("query_scan_result", { resultId, query });
  },

  folderUsageHistory(path: string): Promise<FolderUsagePoint[]> {
    return invokeCommand("folder_usage_history", { path });
  },

  detectLinks(root: string): Promise<LinkRow[]> {
    return invokeCommand("detect_links", { root });
  },

  planMigration(
    source: string,
    customRoot: string | null,
  ): Promise<MigrationPlan> {
    return invokeCommand("plan_migration", { source, customRoot });
  },

  estimateMigration(request: MigrationRequest, recordId?: string): Promise<SpaceEstimate> {
    return invokeCommand("estimate_migration", { request, recordId: recordId ?? null });
  },

  detectFileUsage(path: string): Promise<FileUsage> {
    return invokeCommand("detect_file_usage", { path });
  },

  startRelocation(recordId: string, request: MigrationRequest, onEvent: (event: TaskEvent) => void): Promise<TaskDescriptor> {
    return startTask("start_relocation", { recordId, ...request }, onEvent);
  },

  startMigration(
    source: string,
    destination: string,
    onEvent: (event: TaskEvent) => void,
  ): Promise<TaskDescriptor> {
    return startTask(
      "start_migration",
      { source, destination },
      onEvent,
    );
  },

  startMigrations(
    requests: MigrationRequest[],
    onEvent: (event: TaskEvent) => void,
    onPreflight?: (event: [string, number, string]) => void,
  ): Promise<TaskDescriptor[]> {
    const progress = new Channel<[string, number, string]>();
    progress.onmessage = event => onPreflight?.(event);
    const { channel, latest } = taskChannel(onEvent);
    return invokeCommand<TaskDescriptor[]>("start_migrations", {
      requests,
      onPreflight: progress,
      onEvent: channel,
    }).then((tasks) => tasks.map((task) => latest.get(task.id) ?? task));
  },

  startRestore(
    recordId: string,
    onEvent: (event: TaskEvent) => void,
  ): Promise<TaskDescriptor> {
    return startTask("start_restore", { recordId }, onEvent);
  },

  recoverMove(recordId: string): Promise<string> {
    return invokeCommand("recover_move", { recordId });
  },

  inspectMove(recordId: string, candidate: string | null = null): Promise<RepairPreview> {
    return invokeCommand("inspect_move", { recordId, candidate });
  },

  repairMove(request: RepairRequest): Promise<string> {
    return invokeCommand("repair_move", { request });
  },

  archivedMoves(): Promise<MoveRow[]> {
    return invokeCommand("archived_moves");
  },

  measureMove(recordId: string): Promise<number> {
    return invokeCommand("measure_move", { recordId });
  },
  listMoves(): Promise<MoveRow[]> {
    return invokeCommand("list_moves");
  },

  openPath(path: string, select = false): Promise<void> {
    return invokeCommand("open_path", { path, select });
  },

  openManagedRoot(): Promise<void> {
    return invokeCommand("open_managed_root");
  },

  openDiagnostics(): Promise<void> {
    return invokeCommand("open_diagnostics");
  },

  requestElevation(scanRoot: string | null): Promise<boolean> {
    return invokeCommand("request_elevation", { scanRoot });
  },

  async chooseDirectory(title: string, defaultPath?: string): Promise<string | null> {
    const selected = await open({
      title,
      directory: true,
      multiple: false,
      ...(defaultPath ? { defaultPath } : {}),
    });
    return typeof selected === "string" ? selected : null;
  },
};

async function startTask(
  command: string,
  args: Record<string, unknown>,
  onEvent: (event: TaskEvent) => void,
): Promise<TaskDescriptor> {
  const { channel, latest } = taskChannel(onEvent);
  const response = await invokeCommand<TaskDescriptor>(command, { ...args, onEvent: channel });
  return latest.get(response.id) ?? response;
}

function taskChannel(onEvent: (event: TaskEvent) => void) {
  const latest = new Map<string, TaskDescriptor>();
  const channel = new Channel<TaskEvent>();
  channel.onmessage = (event) => {
    const current = latest.get(event.task.id);
    const task = mergeTaskState(current, event.task);
    if (task === current) return;
    latest.set(task.id, task);
    onEvent({ ...event, task });
  };
  return { channel, latest };
}
