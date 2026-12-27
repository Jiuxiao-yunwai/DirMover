# DirMover

DirMover 是一个轻量、高性能的 Windows 目录空间分析与安全迁移工具，基于 **Tauri 2 + Rust + Vue 3 + TypeScript** 构建。Rust 负责 NTFS 扫描、文件迁移、目录联接和本地记录，Vue 负责响应式桌面界面。

![应用截图](assets/image.png)

## 下载与安装

前往 [Releases](https://github.com/Jiuxiao-yunwai/DirMover/releases/latest) 下载最新版本。当前仅提供 Windows x64 版本，建议使用 Windows 10 或 Windows 11。

从 2.2.2 起提供 MSI 安装包和便携版，应用功能相同：

| 下载文件 | 使用方式 |
| --- | --- |
| `DirMover_*_x64_zh-CN.msi` | 安装版，默认安装到 `C:\Program Files\DirMover`，安装时需要管理员权限 |
| `DirMover_*_portable.exe` | 便携版，无需安装，下载后直接运行 |

安装步骤：

1. 从 Releases 下载最新的 `.msi` 安装包。
2. 退出正在运行的旧版 DirMover。
3. 双击安装包并按照中文向导完成安装。
4. 已安装 MSI 版时，可使用新版 MSI 覆盖升级。若旧版使用 EXE 安装包，请先卸载旧版，再安装 MSI。

从包含应用内更新功能的版本起，可在「设置 → 软件更新」检查 GitHub 正式版。点击「下载并安装」后，应用会核对 GitHub 发布资产的 SHA-256，再启动 MSI 安装。便携版使用此入口会转为系统安装版。

如需继续使用便携版，退出旧程序后用新版 `portable.exe` 替换即可。便携版同样需要系统已安装 Microsoft Edge WebView2 Runtime。

迁移记录保存在 `%USERPROFILE%\.dirmover`，更换安装包格式无需还原已经迁移的目录。

安装器会在系统缺少 Microsoft Edge WebView2 Runtime 时联网下载安装。Windows 10 和 Windows 11 通常已自带该组件。

## 功能

- 预览并扫描指定位置的一级目录，显示逻辑大小、磁盘占用和文件数量。
- 在“空间分析”顶部点击“查看曲线”可查看当前目录的实际占用、峰值和期间净变化。右键单击路径或子文件夹也能查看对应的占用曲线。
- 小目录优先直接遍历；较大范围在管理员模式下优先顺序读取 NTFS MFT，不可用时自动回退到按子目录分配任务的并行遍历。
- 把目录安全迁移到另一固定 NTFS 分区，并在原位置创建目录联接。
- 迁移确认页自动检查路径、目录权限、文件可读性、链接和批量空间。点击“检测占用”可查看 Windows 报告的程序和 PID，关闭相关程序后可重新检测。
- 从“迁移记录”选中有效记录，点击“二次迁移”选择另一固定 NTFS 分区的托管根目录。数据直接从当前分区复制到新位置，原路径、记录编号和还原入口保持不变。
- 检查 Robocopy 复制返回码，并通过最终镜像同步和模拟同步检查差异；失败时尝试回滚并保留可恢复记录。
- 检查迁移状态、恢复中断操作，并把已迁移数据还原到原磁盘。
- 启动时检查迁移异常。进入“迁移记录”勾选“仅显示异常”，可通过行内按钮或右键重建丢失的联接、重新定位已移动的数据、处理目录冲突或归档失效记录。
- 检测直接子项中的符号链接与目录联接，不递归进入链接目标。
- 默认托管根优先选择系统盘同一物理硬盘上分区编号最大的可用 NTFS 分区；无法识别时回退到 D 盘，没有 D 盘则回退到 C 盘。
- 左侧菜单可折叠；集中帮助页提供各模块操作说明。
- 空间扫描为可选操作，未扫描也能规划迁移；扫描期间可继续使用其他模块。
- 自动、浅色、深色三种主题；窗口大小和位置自动恢复。
- 扫描和迁移使用后台任务、进度通道和取消信号，界面保持响应。
- 迁移记录页可打开本机诊断日志，查看阶段耗时及 Robocopy 失败信息；日志自动轮换。

## 安全边界

- 只允许迁移目录；禁止磁盘根目录、整个用户目录、AppData、Program Files、ProgramData 和 Windows 目录。
- 源与目标必须位于不同的固定 NTFS 分区，目标不能已经存在。
- 源目录包含链接、存在不可读项目或目标空间不足时拒绝迁移。
- 不调用 `cmd.exe` 创建链接；目录联接由 Rust 原生库完成。
- 迁移使用明确的准备、复制、校验、切换、联接、清理阶段。提交点之后会优先恢复可用的源路径。
- 同一数据目录的多个实例通过文件锁串行执行迁移、还原和恢复，记录读写也使用跨进程锁。切换提交后会显示“安全收尾中”并禁用取消。
- 不把管理员权限写入应用清单；仅在用户发起 MFT 扫描时按需重启提权。

## 数据兼容

数据继续保存在隐藏目录 `%USERPROFILE%\.dirmover`：

- `settings.json`
- `moves.json`
- `moves-archive.json` 存放手动移除的记录，可在“已归档”中恢复。归档不备份文件，恢复记录也不会创建联接。
- `links.json`
- `scan-history.json` 按扫描位置保存近 3 个月内的全部记录，并始终保留最近 30 次。扫描不足 30 次时保留已有的全部记录。
- `logs/diagnostics.jsonl` 及一个轮换日志（合计不超过约 2 MiB）

Rust 存储层保留旧版 PascalCase JSON 结构；前端 IPC 使用独立的 camelCase DTO，因此已有记录可直接读取，界面模型也保持类型一致。写入采用临时文件、刷新落盘和原子替换。

## 使用提醒

迁移目录前请退出正在使用该目录的应用，并确认重要数据已有备份。不要迁移驱动程序、反作弊组件、系统服务或明确不支持目录联接的软件。第三方程序是否支持目录联接取决于其自身实现。

## 本地开发

需要 Node.js 20+、Rust 1.85+、Microsoft C++ Build Tools 与 WebView2。

分支、开发版本号和正式发布流程见 [开发与发布规范](docs/development.md)。日常修改在 `develop` 完成，`main` 仅保存正式发布版本。

```powershell
npm install
npm run tauri -- dev
```

质量检查：

```powershell
npm run typecheck
npm run lint
npm test
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

## 构建发布包

```powershell
npm run package
```

构建完成后，NSIS EXE 与 MSI 安装包会统一汇总到 `artifacts\releases\<版本号>\`。Windows 安装界面固定使用简体中文。

## 许可证

本项目基于 [MIT License](LICENSE) 开源。

更多设计说明见 [架构文档](docs/architecture.md)。
