# Pixh original workbench prototype

The workbench is implemented locally without frontend dependencies. Its transparent icon comes from [LanXing Network](https://github.com/ojbkxc/ClashMetaForAndroid/tree/b1927358/brand). The UI uses the 192 px launcher PNG, and the website favicon uses the 128 px web PNG. The desktop PNG and multi-size Windows ICO are scaled from the official 1254 px artwork. The website wordmark embeds the same UI icon and uses the Pixh lettering from `index.html`.

Serve the directory through a local HTTP origin or embed it in a host that supports ES modules. `node --test apps/desktop/*.test.mjs` tests the local state. The static UI uses localStorage, which is **not** interchangeable with the Rust native database. It labels every saved message as a local note and never sends HTTP requests, executes tasks or pretends to receive assistant replies. Local browser storage cannot be used for secrets.

## 对话操作（开发版）

| 想做什么 | 操作 |
| --- | --- |
| 找到本地对话 | 按 `Ctrl/⌘ + K` 搜索标题或正文。用 ↑ 和 ↓ 选择结果，按 Enter 打开。直接在搜索框里按 Enter 会打开首条结果。 |
| 快速切换或新建 | 按 `Ctrl/⌘ + Shift + P` 打开快速导航，可跳转页面、工作区、本地笔记、任务，或新建笔记、切换浅色/深色外观。 |
| 整理本地对话 | 在历史列表点 ☆ 置顶，再点 ★ 取消置顶。点 ✎ 修改标题，按 Enter 保存，Esc 取消。 |
| 编辑或删除本地消息 | 在本地消息下方点「编辑」行内修改（`Ctrl/⌘ + Enter` 保存，Esc 取消），或点「删除」移除该条本地记录。代码块、列表与引用按只读安全 Markdown 渲染。 |
| 切换本地分支 | 创建分支后，从对话上方选择原对话或任意子分支。删除父对话会让直接子分支独立，已复制的笔记不受影响。旧版本创建的分支保留为独立对话。 |
| 从某条记录继续 | 在本地消息下方点「分支」。新对话包含截至该条的记录，之后的改动互不影响。 |
| 筛选本地任务 | 在「团队任务」的本地任务看板使用「全部 / 待办 / 进行中 / 已完成」状态筛选，支持键盘操作。 |
| 查找当前对话 | 按 `Ctrl/⌘ + F`。Enter 跳到下一条，Shift + Enter 返回上一条，Esc 关闭。每条匹配消息计一次。原生对话只查已加载的记录。 |
| 引用消息 | 选中一条消息中的文字后点「引用」，或直接点「引用」插入整条消息。引用只写入当前输入框，仍需手动保存或发送。 |

切换本地对话会保留各自的草稿和光标位置。草稿只保存在本次窗口的内存中，刷新或关闭前请先保存。置顶、重命名、编辑、删除、筛选和分支只影响本地记录。原生工作区的消息不会随本地记录一起导出。

在原生桌面端的「设置」中，模型连接提供 OpenAI / DeepSeek / OpenRouter（及本机传输能力可用时的 Ollama / LM Studio）快速填入模板，破甲控制台提供「直接结论 / 代码审查 / 根因排障」内置治理预设草稿。模板仅填入表单，绝不自动提交、跳过原生确认或携带/保存 API Key。

## Native integration

Implemented read-only native snapshot/cancellation adapter (window.pixhHost.invoke('get_snapshot', {}), window.pixhHost.invoke('request_cancel', {workspaceId,workspaceEpoch,runId,expectedRevision})). IDs use canonical unsigned 64-bit decimal strings; workspace epoch and revision must match the durable scope. Validate snapshot before use; cancel only allowed for queued/running entries when teams capability is true, no automatic retries. Host capabilities are displayed separately from local manual tasks. Native host integration boundary: the host must supply an authenticated, scoped service adapter for conversation listing/loading, message submission, streamed assistant response, task CRUD, cancellation, and settings. Do not expose raw API keys to the UI. Never mark message/agent action successful before a real host acknowledgement. Pending and uncertain actions must remain distinguishable, and retry must not repeat a potentially admitted write. Treat text and task metadata as untrusted display text; no innerHTML injection. Host must validate identities/authority independently. This local prototype is not a released native application.


## Browser smoke (development only)
Install the pinned test runner locally without changing runtime dependencies: `npm install --prefix apps/desktop --no-save --package-lock=false playwright@1.62.1`, then `npx --prefix apps/desktop playwright install chromium` and `node apps/desktop/browser-smoke.mjs`. The smoke test serves only fixed original assets from a temporary loopback origin, never uses a model/provider or real host data. It checks desktop + narrow light/dark, local records through reload, keyboard modality, task status focus and no external requests. An existing approved Chromium can be used with PIXH_TEST_CHROMIUM, and PIXH_TEST_PLAYWRIGHT_MODULE can select an already installed Playwright module. Browser evidence is separate from native WebView verification.
Native queue command: `queue_run {workspaceId,workspaceEpoch,expectedRevision}` creates a real queued run through the native actor only when the host declares teams capability. The host allocates IDs and enforces capacity. No task title/owner metadata is invented or copied from local manual tasks. The adapter waits for a newer scoped snapshot after every mutation and leaves failure/uncertain operations locked until explicit refresh; it never automatically retries. This initial native command supports cancellation of queued runs only; live cancellation requires a separate admitted host contract.

Multi-workspace control is capability-gated independently: `capabilities.workspaces === true`, with absent capability disabled. `create_workspace {title,expectedRevision}` allocates workspace and epoch through native actor; `select_workspace {workspaceId,workspaceEpoch,expectedRevision}` must target a current retained non-selected scope. Renderer never invents identity/capacity or sends no-op selection. The original bridge mutation/readback mechanism requires newer revision and actual new workspace/title or exact selected workspace+epoch, preserving a typed draft until confirmed. Unknown outcomes never retry automatically.

Native transcript: optional `capabilities.transcript` must be true, selected workspace/epoch and pinned global revision required. The new 工作区对话 view leaves old browser notes intact and never sends model requests. `read_transcript` loads bounded pages; `append_user_message` commits exact text up to 2000 UTF-8 bytes and returns native receipt. The composer clears only after an exact authoritative row matches that receipt. Acknowledge-unknown writes remain held and are never automatically retried; explicit manual reconciliation clears the draft. No assistant write route is exposed in UI. Browser local storage not used for transcript drafts or data.

## Normal model workbench (feature-gated, first product candidate)

The native model entry point must be compiled explicitly with the exact product capability overlay, not a private smoke overlay:

```sh
TAURI_CONFIG="$(cat apps/desktop/src-tauri/tauri.model-runtime-overlay.json)" cargo build --locked -p pixh-desktop --release --features native-model-runtime,tauri/custom-protocol
```

Ordinary startup does not grant model execution, migrate storage, or create provider metadata. Enable model runtime through the local native consent flow, then configure the complete canonical HTTPS Chat Completions endpoint, model ID and optional bearer key. A key remains volatile and must be entered again after restart; the renderer never reads it back. Browser notes stay separate. The original v2 record limit is unchanged, while explicitly migrated body storage allows larger messages even when the runtime is disabled. A real send is admitted only after a durable user row and an affirmative native confirmation. A final reply is shown from verified stored assistant data; a separate live preview shows provisional text while a run is active. Only the verified response becomes transcript history. Cancellation, lost readback or a terminal result removes the preview. The native transcript window reads at most 100 recent rows and supports earlier pages without changing the full model context. Cancel requests and an uncertain remote outcome are not represented as a successful reply and are never silently resubmitted. A crash with unresolved remote admission blocks new model execution until the exact prior-session task has been reconciled. The newly leased native session can show the scoped durable task and, after explicit native consent, close only the local task with remote outcome still unknown. This does not prove remote cancellation, refund, or completion, and the old user message is never automatically sent again. Other unresolved tasks in any workspace remain blockers. Model runtime and credentials must be explicitly enabled again.

The published unsigned v1.0.1 packages do not contain this product feature. Native CI must compile and exercise the product-enabled normal binary on each platform. Local loopback and synthetic bridge tests do not establish external provider or actual OS-dialog acceptance.

### 查询可用模型

在启用模型服务后打开「设置 → 服务商与模型」。先填写完整的 Chat Completions 地址，再展开「查询可用模型」。例如，对话地址为 `https://api.example.com/v1/chat/completions` 时，查询地址应为 `https://api.example.com/v1/models`。两者必须使用相同的协议、主机、端口和路径前缀。仅支持用户明确填写的地址。

查询可单独输入一次性 Bearer 密钥。本机回环 HTTP 只允许匿名查询。核对原生窗口中的 GET 地址和认证方式后再批准。查询不会复用已保存配置的密钥，不会发送工作区内容，也不会自动创建或切换配置。返回列表最多显示 512 个可保存的模型 ID。选择后仍需单独确认创建配置。如果服务没有该接口，可以直接填写模型 ID。

## 查看 pi 会话

在本地笔记输入框点「＋ → 预览本地文件」，选择 pi 的 v3 会话文件（`.jsonl`）。下拉框可以切换分支，查看共同历史、工具调用名称、结果和压缩摘要。结构化视图最多读取 1 MiB、4096 条记录。无法识别的文件会按普通文本预览，原文可能包含敏感内容。请先核对再复制。

该视图只读，不执行工具，也不恢复模型运行。它是 v1.0.3 发布后的开发版功能。GitHub 的 `Pixh pi session compatibility` 每天用官方 `@earendil-works/pi-coding-agent` 基线版和 npm 最新稳定版分别生成会话，核对分支和摘要。SDK 只用于兼容性验证，不随当前安装包分发。
