<script setup lang="ts">
import AppIcon from "@/components/base/AppIcon.vue";
</script>

<template>
  <section class="view">
    <header class="page-header">
      <h1>帮助</h1>
    </header>

    <div class="help-content">
      <section class="panel quick-start">
        <h2>快速开始</h2>
        <ol>
          <li>在「空间分析」选择常用位置或浏览目录。</li>
          <li>勾选要迁移的文件夹。需要比较占用时，先点「扫描」。</li>
          <li>点击「迁移选中项」，核对目标位置和预检结果，再提交迁移。</li>
        </ol>
      </section>

      <div class="module-grid">
        <section class="panel">
          <h2><AppIcon name="space" :size="19" />空间分析</h2>
          <ul>
            <li>“扫描”读取目录大小；小目录直接遍历，较大范围在管理员模式下优先使用 NTFS MFT。</li>
            <li>逻辑占用按文件压缩前的大小统计，包含 DirMover 已迁移目录在目标位置的文件。</li>
            <li>实际占用只统计当前扫描位置的磁盘空间。蓝色条表示占比，点击列标题可排序。</li>
            <li>搜索会匹配所有分页的文件夹名称。清空搜索后仍保留已勾选的目录。</li>
            <li>“较上次”显示该文件夹与上一次有效扫描相比的实际占用变化。首次扫描或测量不完整时显示 —。</li>
            <li>每个位置保留近 3 个月的全部扫描记录。若不足 30 次，会继续保留更早的记录，最多补到 30 次。读取缓存不会新增记录。</li>
            <li>“已迁移”表示联接与迁移记录一致。其他链接会标为普通链接或提示异常。</li>
            <li>目录超过 500 项时可在列表下方翻页，已选择的目录会跨页保留。</li>
            <li>点击顶部“实际占用”旁的“查看曲线”，或右键单击当前路径，查看整个目录的占用变化。总量包含直接存放在该目录下的文件。</li>
            <li>右键单击子文件夹，选择“查看占用曲线”。同一路径的直接扫描和上级目录扫描共用一条曲线。移动鼠标或选中曲线后按左右方向键可查看每次读数。</li>
            <li>双击文件夹可打开位置。右键菜单也可打开文件夹或复制完整路径。</li>
            <li>扫描期间可以切换到其他模块，任务和结果不会丢失。</li>
            <li>百分比表示当前阶段的可测进度；滚动进度条表示正在处理，目录遍历会显示已扫描目录数。</li>
          </ul>
        </section>

        <section class="panel">
          <h2><AppIcon name="moves" :size="19" />目录迁移</h2>
          <ul>
            <li>选中目录后点击“迁移选中项”，无需预先扫描。</li>
            <li>确认页会预检路径、目录权限、文件可读性、内部链接和空间。同一目标盘的需求合并计算，另留 64 MiB。处理阻塞问题后点击“重新预检”。</li>
            <li>点击“检测占用”查看可能正在使用文件的程序和 PID。请手动关闭相关程序后重新检测。部分占用无法识别，程序不会自动结束进程。</li>
            <li>空间按目标分区的分配单元估算。压缩、硬链接和残留备份会影响实际结果。</li>
            <li>确认目标后，程序会依次复制、校验、切换并建立目录联接。</li>
            <li>迁移前应关闭正在使用该目录的程序和服务。</li>
            <li>迁移进度显示当前阶段、步骤和已用时；复制期间的滚动动画不代表已复制的数据比例。</li>
            <li>切换目录后会显示“安全收尾中”，此时不能取消，请等待完成。</li>
          </ul>
        </section>

        <section class="panel">
          <h2><AppIcon name="archive" :size="19" />迁移记录</h2>
          <ul>
            <li>“重新检查”会核对原位置、目标位置和目录联接状态。</li>
            <li>侧栏数字表示需要检查的记录数。勾选“仅显示异常”，点击行内按钮或右键选择修复。启动和检查都不会自动改动目录。</li>
            <li>原链接丢失时，可重建联接或移回原位置。两边都有目录时，先对比大小和修改时间。继续使用目标会将原目录改名保留，文件不会自动合并。</li>
            <li>目标改了位置时，选择带有原迁移标记的数据目录。目标已删除时请先从备份恢复。磁盘不可用、权限不足或身份异常时，请排查原因后重新检查。</li>
            <li>“移除记录”只归档记录。“移除失效联接并归档”还会断开原路径。“已归档”中的“恢复记录”仅恢复记录，无法找回文件或自动重建联接。</li>
            <li>选中状态为“有效”的记录，点击“二次迁移”并选择另一分区的托管根目录。核对新路径后提交，原位置将直接指向新目录。</li>
            <li>有未完成操作时先执行恢复。缺少迁移标记或目录身份信息的记录不能直接二次迁移。</li>
            <li>“还原选中项”把数据复制回原磁盘并移除联接。</li>
            <li>异常中断时使用“恢复中断操作”，程序只执行可安全判断的恢复步骤。</li>
            <li>“诊断日志”可查看各阶段耗时及失败原因；日志保存在本机并自动轮换。</li>
          </ul>
        </section>

        <section class="panel">
          <h2><AppIcon name="links" :size="19" />链接检测</h2>
          <ul>
            <li>选择目录后，仅检查其直接子项中的符号链接和目录联接。</li>
            <li>检测不会进入链接目标，也不会递归扫描普通子目录。</li>
            <li>空间扫描发现的直接链接也会自动加入记录。</li>
          </ul>
        </section>

        <section class="panel">
          <h2><AppIcon name="settings" :size="19" />设置</h2>
          <ul>
            <li>自动托管优先选择系统盘同一物理硬盘的最后一个可用 NTFS 分区。</li>
            <li>无法识别物理磁盘时依次回退到 D 盘和 C 盘。</li>
            <li>可设置统一根目录，也可为 AppData、Program Files 等分类单独设置。</li>
          </ul>
        </section>

        <section class="panel">
          <h2><AppIcon name="shield" :size="19" />权限与安全</h2>
          <ul>
            <li>目录预览、记录、链接检测、设置和帮助无需先扫描。</li>
            <li>MFT 扫描和受保护目录迁移会在需要时请求管理员权限。</li>
            <li>磁盘根目录、系统级根目录、同分区目标和包含链接的目录会被拒绝迁移。</li>
          </ul>
        </section>
      </div>
    </div>
  </section>
</template>

<style scoped>
.view {
  height: 100%;
  overflow: auto;
  padding: var(--space-4) var(--space-5) var(--space-5);
}

.page-header { margin-bottom: var(--space-4); }
.help-content {
  display: grid;
  gap: var(--space-4);
}

.quick-start { padding: var(--space-4); }
.quick-start ol {
  grid-template-columns: repeat(3, minmax(0, 1fr));
  padding: 0;
  margin: 0;
  list-style: none;
  gap: 20px;
}
.quick-start li { display: flex; gap: 9px; counter-increment: step; }
.quick-start li::before {
  content: counter(step);
  flex: 0 0 24px;
  height: 24px;
  color: var(--accent);
  background: var(--accent-subtle);
  border-radius: 50%;
  text-align: center;
  line-height: 24px;
  font-weight: 650;
}
.module-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: var(--space-3);
}

.module-grid section {
  min-height: 150px;
  padding: var(--space-4);
}

h2 svg { color: var(--accent); }
h2 {
  display: flex;
  align-items: center;
  gap: 9px;
  margin-bottom: var(--space-3);
  font-size: var(--font-size-heading);
  font-weight: 650;
}

ol,
ul {
  display: grid;
  gap: var(--space-2);
  padding-left: 20px;
  color: var(--text-secondary);
  font-size: 13px;
  line-height: 1.7;
}

@media (max-width: 1040px) {
  .module-grid {
    grid-template-columns: 1fr;
  }
}
</style>
