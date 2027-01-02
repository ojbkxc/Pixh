# Pixh 功能对等审计（Wave 1 / v1.0.2 开发态）

- **审计基准提交**：`ojbkxc/Pixh` `main` @ `48a3bcf`（在 `21ead2a` 之后增加 Track 6 的 LSP stdio 宿主与插件生命周期测试；源码存在不代表当前提交的四平台 CI 和安装交互验收已经完成）
- **本地已核对参考仓库**：
  - `pi-agent-desktop`：`/home/antigravity/ojbkxc/pi-agent-desktop`（Next.js/React + Tauri + Rust 私有 crates）
  - `hint`：`/home/antigravity/ojbkxc/hint-src`（Tauri + `hint-core`/`hint-store`/`hint-audio`/`hint-stt`）
- **本地未克隆参考仓库（诚实标注）**：
  - `earendil-works/pi` 与 `stablyai/orca` **未在当前工作区克隆**；本表仅基于公开已知基线能力做对照标注，不虚构任何本地文件路径或源码行号。
- **状态分类**：
  - `已实现`：源码与自动化测试均已落地且在当前默认或受控路径可用。
  - `部分实现`：核心协议/原语/单平台或受控演练已落地，但尚未打通全部平台、默认 UI 或完整运行时闭环。
  - `待实现`：当前仓库尚未实现对应功能模块或真实端到端能力。
  - `有意替代（含理由）`：出于安全、最小权限、可审计或洁净室架构边界，Pixh 刻意采用不同实现而非 1:1 复刻。

---

## 总览统计（11 大领域）

| # | 领域 | 结论摘要 | Wave 2 关键缺口 |
| --- | --- | --- | --- |
| 1 | 文件操作 (File Ops) | 部分实现 | Windows/macOS 普通 `ProjectGrant`、安全写入/补丁编辑与 diff 预览 |
| 2 | 终端 / 命令执行 (Terminal/Command) | 待实现 | 无 PTY/交互式终端面板与受控命令执行器 |
| 3 | 会话 / 聊天 (Sessions/Chat) | 已实现 / 部分实现 | 分支树导航、自动压缩/摘要与附件上传尚未落地 |
| 4 | 模型提供商 (Model Providers) | 部分实现 | 默认启动仍关闭运行时；Anthropic 尚未接入桌面主流程与完整模型发现 |
| 5 | Agent 工具 (Agent Tools) | 部分实现 | 仍以只读/fixture broker 为主，缺真实可写工具与多步自主调用 UI |
| 6 | 6 路团队协作 (6-Way Teams) | 部分实现 | 编排/DAG/并发上限 6 已就绪；桌面默认关闭执行，缺 autopilot/回退链 |
| 7 | 插件 / WASM (Plugins/WASM) | 部分实现 | 签名验证、审核安装、禁用/重开/升级/回滚/卸载已完成；**刻意未接 WASM 运行时执行**（仅管理库和 Linux 合成 PTY 测试，不代表正常安装包 UI 已验收） |
| 8 | 语言服务 (LSP) | 部分实现 | 协议层 + `stdio_host` 真实子进程管道原语已落地（Linux 非阻塞有界管道与自有进程组清理候选；不是 OS 沙盒，逃离进程组的后代不在保证内；Windows/macOS 暂拒绝）；缺内置语言服务器管理与编辑器 UI 联动 |
| 9 | 设置 (Settings) | 部分实现 | 具备 Purge Governance、Provider 配置与主题；缺完整通用设置中心、快捷键与代理/日志设置 |
| 10 | 更新 / 签名 (Updater/Signing) | 部分实现 | 签名/校验/回执离线工具完备；`release/identity.json` 仍禁用签名、公证与自动更新端点 |
| 11 | 4 平台交付 (4-Platform Delivery) | 部分实现 | 四目标 CI 构建/校验存在；v1.0.1 为无签名公开包；v1.0.2 已公开四平台安装包及四个 Tauri 分离签名、SHA256SUMS（不等于 OS 代码签名或 macOS 公证）；新交付仍须验收 |

---

## 逐项对照表

### 1. 文件操作 (File Ops)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 只读项目目录列举与文本读取 | 部分实现 | Linux 句柄相对 `openat2`（禁 symlink/bind mount/xdev）：`crates/pixh-project/src/linux.rs`；Windows NTFS 内核演练：`crates/pixh-project/src/windows_ntfs.rs`、`windows_owned_grant.rs`；macOS APFS 演练：`crates/pixh-project/src/darwin_rehearsal.rs`；普通 `ProjectGrant` 非 Linux 仍拒绝 | `lib/file-access.ts`、`lib/chat-file-access.ts`、`lib/file-dirent.ts` | 无通用工作区文件浏览器（仅录音/导入：`src-tauri/src/import.rs`） | `earendil-works/pi` 公开基线支持读文件工具；本地未克隆 |
| 受界限项目文本搜索 | 已实现（Linux） | `crates/pixh-project/src/search.rs`（查询/深度/文件数/命中数/摘录长度有界）+ `crates/pixh-project/tests/project_search.rs` | `lib/file-fuzzy.ts` | 无代码搜索 | 公开基线支持 grep/find 工具；本地未克隆 |
| 原子写入 / 补丁编辑 (`apply_patch`) / Diff 预览 | 待实现 | `crates/pixh-project/src/lib.rs` 明确为 read-only，无写文件/补丁接口 | `lib/apply-patch.ts`、`lib/atomic-file.ts`、`lib/edit-preview.ts` | 不适用 | 公开基线支持 write/edit 工具；本地未克隆 |
| 附件拖放 / 外部文件上传 | 待实现 | `apps/desktop/app.mjs`、`crates/pixh-project/src/lib.rs` 未接入附件上传 | `lib/chat-attachment-files.ts`、`lib/chat-file-drop.ts`、`components/AttachedFileList.tsx` | `crates/hint-core/src/import.rs`（文档导入） | 公开基线支持上下文文件引用；本地未克隆 |
| 任意渲染器路径访问 | 有意替代（含理由） | 禁止渲染进程直接传绝对路径；所有访问必须经由 `pixh-host` + `pixh-project` 句柄授权（防路径穿越/符号链接劫持） | `lib/file-access.ts`（较宽松本地路径策略） | N/A | Pixh 选择 OS 句柄隔离优先 |

### 2. 终端 / 命令执行 (Terminal/Command)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 交互式 PTY 终端面板 | 待实现 | `apps/desktop/` 无 xterm/PTY 前端或命令执行 IPC | `components/AppShell.terminal.test.mjs`、`lib/custom-ui-terminal.ts`、`components/AnsiText.tsx` | 不适用 | `stablyai/orca` 公开定位含终端/多 Agent 工作台；本地未克隆 |
| 受控 Shell/命令执行工具 | 待实现 | `crates/pixh-tool-broker/src/lib.rs` 无 shell 执行工具；Track 6 `crates/language-service/src/stdio_host.rs` 显式禁止 `sh`/`bash`/`cmd`/`powershell` | `lib/chat-shell-block.ts`、`lib/windows-bash-fallback.ts` | 不适用 | `earendil-works/pi` 公开基线含 bash 执行工具；本地未克隆 |
| 无 Shell 直接子进程启动（非 OS 沙盒） | 部分实现（LSP 原语） | `crates/language-service/src/stdio_host.rs`（`env_clear()` + 调用方指定环境 + 路径末端 symlink 检查；Linux 候选采用有界非阻塞双向管道和未回收首进程的自有进程组终止；完整进程树隔离未证明） | `src-tauri/crates/language-service/`（无真实 `stdio_host`） | 无 | 非通用终端替代；不得视为不可信程序的权限隔离 |

### 3. 会话 / 聊天 (Sessions/Chat)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 单 SQLite 持久目录与多工作区管理 | 已实现 | `crates/pixh-store/src/lib.rs`、`crates/pixh-store/src/service.rs`、`crates/pixh-store/src/model.rs`、`crates/pixh-host/src/lib.rs` | `lib/independent-session-storage.ts`、`src-tauri/crates/session-history/` | `crates/hint-store/src/lib.rs` | Pixh 采用单 SQLite + 哈希链日志 + 排他文件锁 |
| 追加消息、分页读取、搜索与删除 | 已实现 | `crates/pixh-store/src/transcript.rs`、`apps/desktop/app.mjs`、`apps/desktop/transcript-window.test.mjs` | `lib/session-entry-read.ts`、`components/ChatWindow.load-older.test.mjs` | `src/sessions/useSessions.ts`、`src/sessions/SessionReview.tsx` | 满足基础对话持久化 |
| Markdown 渲染与本地导出 | 已实现 | `apps/desktop/markdown.mjs`、`apps/desktop/local-export.test.mjs` | `components/ArtifactView.tsx`、`lib/artifact-index.ts` | `src/lib/sessionCopy.ts` | 零依赖实现 |
| 取消运行与恢复候选对账 | 已实现 | `crates/pixh-core/src/lib.rs`、`crates/pixh-runtime/src/lib.rs`、`apps/desktop/src-tauri/permissions/autogenerated/cancel_model_run.toml`、`prior_model_recovery_candidates.toml` | `components/chat-input-stop.test.mjs` | `src/lib/useCaptureAnswer.ts` | 未知结果保持 uncertain，不自动重试 |
| 对话分支树导航（Fork/Branch） | 待实现 | `crates/pixh-store/src/transcript.rs` 为线性台账，无分支树 UI | `components/BranchNavigator.tsx`、`components/AppShell.fork-open-guards.test.mjs` | 不适用 | `earendil-works/pi` 公开基线支持树状会话分支；本地未克隆 |
| 上下文自动压缩 / 摘要（Compaction） | 待实现 | `crates/pixh-runtime/src/lib.rs` 超预算直接拒绝，不做静默截断或自动压缩 | `lib/rpc-manager-compaction-queue.test.mjs`、`lib/compaction-settings-api.ts` | 不适用 | `earendil-works/pi` 公开基线支持 compaction；本地未克隆 |

### 4. 模型提供商 (Model Providers)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| OpenAI 兼容 SSE 流式协议与传输 | 已实现 | `crates/pixh-provider/src/lib.rs`、`sse.rs`、`transport.rs`、`endpoint_admission.rs` | `lib/rpc-manager.ts` | `crates/hint-core/src/llm.rs` | 有界 SSE 解码 + DNS 端点准入 |
| Anthropic Messages 流式协议 | 部分实现 | `crates/pixh-provider/src/anthropic.rs`（纯协议层已完成；注释注明尚未接入原生密钥头策略与主 UI 调度） | `lib/deferred-provider-models.ts` | `crates/hint-core/src/llm.rs` | 公开基线均支持多协议；本地未克隆 |
| 多 Profile 配置、内存凭据托管与激活 | 部分实现 | `crates/pixh-provider/src/custody.rs`、`profile.rs`、`registry.rs`、`crates/pixh-store/src/provider_profiles.rs`、`crates/pixh-runtime/src/profile_activation.rs`；但 `docs/architecture.md` 明确默认启动仍禁用运行时 | `lib/enabled-models-runtime.ts`、`lib/model-discovery.ts` | `src/settings/ModelCard.tsx`、`src/settings/ModelNamePicker.tsx` | 待 Wave 2 在默认桌面启动中打通向导与首启体验 |
| 模型列表自动发现 / Fallback 链 | 待实现（主路径） | `crates/pixh-provider/src/models.rs` 已有基础模型结构，但缺自动发现与团队 fallback 运行时 | `lib/model-discovery.ts`、`lib/agent-teams-model-fallback-runtime.ts` | `src/settings/useModelManager.ts` | 公开基线支持模型发现；本地未克隆 |
| 凭据不明文落盘与原生确认 | 有意替代（含理由） | `crates/pixh-provider/src/custody.rs`、`crates/pixh-host/src/credentials.rs`、`apps/desktop/src-tauri/src/native_consent.rs`（内存托管 + 每次请求 hash 绑定原生同意） | `lib/rpc-manager-model-config.integration.test.mjs` | `crates/hint-core/src/secret.rs` | 降低凭据泄露与静默外发面 |

### 5. Agent 工具 (Agent Tools)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 工具契约与防重放 Broker | 部分实现 | `crates/pixh-tool-broker/src/lib.rs`、`durable.rs`、`project_protocol.rs`（目前仅内置 `fixture_metadata` 与 feature-gated project tool 协议） | `lib/mcp-override.ts`、`lib/mcp-read-only-policy.ts` | 不适用 | 具备安全收据骨架，缺真实工具集 |
| 只读项目读取工具（模型侧） | 部分实现 | `crates/pixh-provider/src/project_tool.rs`、`crates/pixh-runtime/src/project_evidence.rs`、`apps/desktop/src-tauri/src/project_local_tool.rs`（feature-gated） | `lib/chat-file-access.ts` | 不适用 | 待接入默认启用开关与 UI 呈现 |
| MCP 客户端与工具市场 | 待实现 | 仓库内无 MCP client/transport crate | `lib/mcp-override.ts`、`lib/mcp-read-only-policy.ts` | 不适用 | 公开基线支持 MCP 生态；本地未克隆 |
| 写文件/执行命令等多步 Agent Loop | 待实现 | `crates/pixh-runtime/src/lib.rs` 尚无自主循环工具执行器 | `lib/app-session-factory.ts`、`components/ChatWindow.process-details.test.mjs` | 不适用 | `earendil-works/pi` 核心能力；本地未克隆 |

### 6. 6 路团队协作 (6-Way Teams)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 团队目录、DAG 依赖与 6 路并发常量 | 已实现 | `crates/pixh-team/src/lib.rs`（`DEFAULT_TEAM_CONCURRENCY = 6`、`MAX_TEAM_CONCURRENCY = 6`）、`crates/pixh-store/src/team.rs` | `src-tauri/crates/team-domain/src/lib.rs`、`lib/agent-teams-assignments.ts`、`lib/agent-teams-critical-path.ts` | 不适用 | `stablyai/orca` 公开定位含多 Agent 协作；本地未克隆 |
| 成员 Profile 绑定、任务派发与结果审核 | 部分实现 | `crates/pixh-store/src/team_dispatch.rs`、`team_member_profile.rs`、`crates/pixh-runtime/src/team_product.rs`、`apps/desktop/src-tauri/src/model_host/team_execution_host.rs`（feature-gated，默认关闭） | `lib/agent-teams-members.ts`、`lib/agent-teams-plan-approval.ts`、`lib/agent-teams-runtime-control.ts` | 不适用 | 已有多项 `release/team_execution_*.py` 验收脚本，待默认入口集成 |
| 团队 UI 工作台与手动任务板 | 已实现（基础） | `apps/desktop/team-manual-lifecycle.mjs`、`apps/desktop/team-catalog.test.mjs`、`apps/desktop/team-execution-workbench.test.mjs` | `components/AgentTeams/`、`lib/agent-teams-formation-layout.ts`、`lib/agent-teams-swimlane.ts` | 不适用 | 缺泳道可视化与关键路径高亮 |
| Autopilot / 无人值守与模型回退 | 待实现 | 无 autopilot 调度器或 member fallback 策略 | `lib/agent-teams-autopilot.ts`、`lib/agent-teams-unattended-config.ts`、`lib/agent-teams-model-fallback.ts` | 不适用 | 有意推迟至核心团队验收完成之后 |

### 7. 插件 / WASM (Plugins/WASM)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 插件清单契约与能力声明 | 已实现 | `crates/plugin-contract/src/manifest.rs`、`schema.rs`、`tests/contract_invariants.rs` | `src-tauri/crates/plugin-contract/` | 不适用 | 强 schema 与能力边界声明 |
| Ed25519 签名包校验与防回滚存储 | 已实现 | `crates/plugin-package/src/package.rs`、`catalog.rs`、`store.rs`、`tests/package_store.rs` | `src-tauri/crates/plugin-package/` | 不适用 | 拒绝篡改包、未受信签名者与降级 |
| 审核态生命周期（发现/权限 diff/安装/禁用/重开/升级/回滚/卸载） | 部分实现（Linux 管理库及合成 PTY 测试） | `crates/plugin-manager/src/lib.rs`（`ManagerAction`: `Install`/`Update`/`Disable`/`ReopenInactive`/`Remove`/`Rollback`）、`tests/terminal_confirmation.rs`、`tests/lifecycle_e2e.rs`（Track 6 新增） | `lib/plugin-marketplace.ts`、`lib/plugin-marketplace.test.mjs` | 不适用 | 非 Linux 明确返回 `ManagerError::UnsupportedPlatform`，待补 Windows/macOS 原生确认 UI |
| 插件市场在线浏览与远程下载 | 待实现 | `crates/plugin-manager/src/lib.rs` 显式无网络下载 | `lib/plugin-marketplace.ts` | 不适用 | 离线签名包优先 |
| WASM 运行时执行与 `Enable`/`Activate` | 有意替代（含理由） | `crates/plugin-manager/src/lib.rs` 顶部注释明确 “zero WASM execution ... no `Enable` or `Activate` operation”（Wave 1 先固化供应链与审核边界，避免未审计沙盒执行） | `lib/plugin-marketplace.ts` | 不适用 | Wave 2 需独立评审 Wasmtime/fuel/memory 沙盒后再开放执行 |

### 8. 语言服务 (LSP)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 有界 LSP 3.17 帧编解码与 JSON-RPC 分类 | 已实现 | `crates/language-service/src/lib.rs`、`jsonrpc.rs` | `src-tauri/crates/language-service/src/lib.rs`、`jsonrpc.rs` | 不适用 | 畸形流终态拒绝，禁重新同步 |
| 生命周期 Tracker、文档同步与位置编码 | 已实现 | `crates/language-service/src/lifecycle.rs`、`documents.rs`、`positions.rs`、`query.rs`、`connection.rs` | `src-tauri/crates/language-service/src/{lifecycle,documents,positions,query,connection}.rs` | 不适用 | 支持 UTF-8/16/32 与 14 种只读查询 |
| 真实子进程 Stdio 宿主 (`LspClient`) | 部分实现（Track 6 新增） | `crates/language-service/src/stdio_host.rs`、`crates/language-service/tests/stdio_host.rs`（清理环境、禁部分 shell 名称/末端 symlink/NUL、诊断队列；Linux 后续 QA 候选增加写入/读取绝对超时和进程组清理；未做 OS 隔离，其他平台暂拒绝，逃离进程组的后代不在保证内） | `src-tauri/crates/language-service/` 无此模块 | 不适用 | 合成子进程新增阻塞输入、帧洪泛、畸形 JSON、保留 stdout 的同组后代测试；实际候选 CI 证据仍需核验，不证明任意敌对程序隔离或逃离进程组的后代回收 |
| 内置语言服务器探测/管理与编辑器 UI | 待实现 | `apps/desktop/` 尚未接入 LSP 诊断/跳转/悬停 UI | 未接入完整编辑器 LSP UI | 不适用 | 仅在可信程序选择、权限隔离和有界生命周期验收后接入 Tauri 的受控所有者入口及前端；禁止渲染器任意启动 |

### 9. 设置 (Settings)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 浅色/深色主题与简洁工作台 | 已实现 | `apps/desktop/styles.css`、`apps/desktop/index.html`、`apps/desktop/browser-smoke.mjs` | `components/AppearanceSettings.tsx` | `src/lib/theme.ts` | 对齐 ChatGPT 风格简洁排版 |
| 破甲控制台 / 请求治理 (`PurgeSettings`) | 已实现 | `crates/pixh-store/src/purge.rs`、`apps/desktop/purge-view.test.mjs`、`docs/purge-console.md` | 无对应功能 | 不适用 | 默认关闭，启用后仍绑定原生同意哈希 |
| 模型/提供商配置入口 | 部分实现 | `apps/desktop/model-workbench.test.mjs`、`apps/desktop/src-tauri/src/model_host.rs`（依赖构建期 opt-in feature） | `lib/pi-web-settings.test.mjs`、`components/ChatsSettingsSection.tsx` | `src/settings/ModelCard.tsx`、`src/settings/ProfileCard.tsx` | 默认启动体验待打通 |
| 通用设置中心（代理、快捷键、诊断导出、存储管理） | 待实现 | 无统一设置页面覆盖代理/日志导出/快捷键 | `lib/chat-settings.ts`、`lib/artifact-settings.ts`、`lib/subagent-settings.ts`、`lib/agent-guide-settings.ts` | `src/settings/BehaviorCard.tsx`、`DevicesCard.tsx`、`VersionCard.tsx`、`src-tauri/src/doctor.rs`、`crates/hint-core/src/proxy.rs` | 后续 Wave 2/3 补齐 |

### 10. 更新 / 签名 (Updater/Signing)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 发布身份一致性与包校验工具 | 已实现 | `release/identity.json`、`crates/pixh-package/src/lib.rs`、`crates/pixh-package/src/bin/verify-candidate.rs`、`release/verify_detached_signature.py` | `lib/app-updates.ts` | `crates/hint-core/src/integrity.rs` | Cargo 版本 Drift 单测拦截 |
| 离线加密交接、签名与回滚脚本 | 已实现（离线工具） | `release/encrypted_handoff.py`、`release/sign_verified_candidate.py`、`release/publisher_rollback.py`、`release/staging_install_preflight.py` | 无同级别多阶段密文交接脚本 | `crates/hint-core/src/update.rs` | 安全标准高于普通桌面工具 |
| 正式代码签名 / macOS 公证 / 线上更新端点 | 待实现 | `release/identity.json` 中 `publication.state: "disabled"`、`updateEndpoint: null`、`updaterPublicKey: null`、`signingEnabled: false` | `lib/desktop-updater.ts`、`components/AppUpdatesSection.tsx` | `crates/hint-core/src/update.rs`、`src/UpdateGate.test.tsx` | v1.0.2 已有 Tauri 分离签名并独立核验；OS 签名/公证和自动更新仍未验证，需另行明确授权及配置 |

### 11. 4 平台交付 (4-Platform Delivery)

| 子项 | Pixh 状态 | Pixh 代码证据 | `pi-agent-desktop` 参考 | `hint` 参考 | `earendil-works/pi` / `stablyai/orca` 基线说明 |
| --- | --- | --- | --- | --- | --- |
| 目标平台声明（`windows-x64`、`linux-x64`、`macos-x64`、`macos-arm64`） | 已实现 | `release/identity.json`（`.exe`、`.deb`、`.dmg`）、`crates/pixh-package/src/lib.rs` | `src-tauri/tauri.linux.conf.json`、`src-tauri/Info.plist`、`src-tauri/installer-hooks.nsh` | `src-tauri/tauri.conf.json` | 4 目标全部纳入清单校验 |
| 四平台 CI 构建与私密安装/卸载演练 | 已实现（无签名） | `.github/workflows/checks.yml`、`native.yml`、`release.yml`、`new-release.yml`、`reset-v101-candidate.yml`、`release/private_system_install.py` | `.github/`、`scripts/` | `.github/`、`scripts/` | `docs/architecture.md` 注明 v1.0.1 为无签名公开包 |
| macOS 原生菜单与退出/渲染器演练 | 部分实现 | `apps/desktop/src-tauri/src/macos_menu.rs`、`macos_renderer.rs`、`src/bin/macos-quit-rehearsal.rs` | `src-tauri/src/shell/macos_menu.rs`、`window_appkit.rs` | 不适用 | 缺正式 notarization |
| 4 平台一致的本地项目/插件权限保管 | 部分实现 | Linux 完整；Windows/macOS 项目权限仍为 feature-gated 演练（`windows_ntfs.rs`、`darwin_rehearsal.rs`）；`plugin-manager` 仅 Linux 支持 `open`/`confirm_on_terminal` | `src-tauri/crates/team-store/WINDOWS-OWNED-STORAGE-DESIGN.md` | N/A | Wave 2 重点消除平台功能差距 |

---

## Wave 2 优先级建议

1. **P0 — 默认桌面主流程闭环**：在正常启动路径中安全集成 `native-model-runtime`（含首启配置、Anthropic `x-api-key` 策略接入、模型列表发现、流式发送/取消/恢复），避免仅靠隔离演练二进制验证。
2. **P0 — 4 平台权限一致性**：将 `windows_ntfs.rs` 与 `darwin_rehearsal.rs` 推进到正式 `ProjectGrant`；为 `plugin-manager` 增加 Windows/macOS 原生确认通道（不再返回 `UnsupportedPlatform`）。
3. **P1 — LSP 与工具链产品化**：先完成 Track 6 的 `language_service::stdio_host::LspClient` 可信程序身份、OS 权限隔离、阻塞管道超时和子进程树回收验收，再经受控原生所有者入口接入编辑器/工作台 UI（不开放渲染器任意启动），并补齐受控文件编辑（带 diff 确认）与可审计 MCP 客户端。
4. **P1 — 正式发布门禁**：保留现有 v1.0.1/v1.0.2 直到下一次四平台真实同安装包验收及签名证据完成；v1.0.2 已公开 Tauri 分离签名，并非 OS 代码签名或公证。新发布与清理旧版本严格遵循所有者明确授权，自动更新另行验收。。
5. **P2 — 体验增强**：会话分支树导航、上下文压缩、受控终端面板、团队泳道与 fallback 链、WASM 沙盒执行器（独立安全评审后启用）。
