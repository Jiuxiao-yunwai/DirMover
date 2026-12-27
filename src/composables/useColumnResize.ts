import { onBeforeUnmount, ref } from "vue";
import { normalizeColumnRatios, resizeColumnPair } from "@/utils/columnSizing";

export const useColumnResize = (minimums: number[]) => {
  const table = ref<HTMLTableElement | null>(null);
  const ratios = ref<number[]>([]);
  let stopResize: (() => void) | undefined;

  const columnStyle = (index: number) => {
    const ratio = ratios.value[index];
    return ratio ? { width: `${ratio * 100}%` } : undefined;
  };

  const measure = () => {
    const headers = table.value?.querySelectorAll("thead th");
    return minimums.map((min, index) => headers?.[index]?.getBoundingClientRect().width || min);
  };

  const resize = (widths: number[], index: number, delta: number) => {
    ratios.value = normalizeColumnRatios(resizeColumnPair(widths, minimums, index, delta));
  };

  const startResize = (event: PointerEvent, index: number) => {
    if (event.button !== 0) return;
    event.preventDefault();
    stopResize?.();
    const widths = measure();
    const handle = event.currentTarget as HTMLElement;
    handle.setPointerCapture?.(event.pointerId);
    const { cursor, userSelect } = document.body.style;
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";

    const move = (next: PointerEvent) => {
      if (next.pointerId === event.pointerId) resize(widths, index, next.clientX - event.clientX);
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("blur", stop);
      document.body.style.cursor = cursor;
      document.body.style.userSelect = userSelect;
      stopResize = undefined;
    };
    stopResize = stop;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("blur", stop);
  };

  const resizeHandle = (index: number, label: string) => ({
    class: "resize-handle",
    role: "separator",
    tabindex: 0,
    "aria-label": `调整${label}列宽度`,
    "aria-orientation": "vertical" as const,
    title: "拖动调整列宽，双击恢复默认",
    onPointerdown: (event: PointerEvent) => startResize(event, index),
    onKeydown(event: KeyboardEvent) {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      resize(measure(), index, event.key === "ArrowLeft" ? -12 : 12);
    },
    onDblclick() {
      stopResize?.();
      ratios.value = [];
    },
  });

  onBeforeUnmount(() => stopResize?.());
  return { table, columnStyle, resizeHandle };
};
