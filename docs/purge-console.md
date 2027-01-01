# Pixh 破甲控制台：内置还是插件？

## 结论

**推荐内置，已按内置形式实现。**

原因来自 Pixh 当前架构，而不是功能名字：

1. 破甲控制台处理的是**即将发往模型提供商的请求内容**。Pixh 的 `pixh-runtime` 在 `RuntimeOwner` 中构造请求，`pixh-provider` 对请求做校验并计算实际 HTTP body 哈希，原生确认框展示的就是这份请求的消息数与内容字节数。请求治理必须在这个受信任路径里完成，才能继续保证“确认的就是发送的”。
2. Pixh 的插件系统目前是**管理面**：`plugin-manager` 只做已审核包的安装、停用、回滚和终端确认，不执行 WASM 载荷，也没有向模型请求链注入中间件的运行时接口。把破甲做成插件，需要先新增一套可执行的请求拦截/审批协议，成本远高于内置一个纯函数治理层。
3. 破甲配置本身是安全敏感设置。内置后可以由 `ModelHost` 保管并持久化到应用私有 profile 目录，渲染进程只提交经过严格结构校验的配置，不能指定任意请求体、目标地址或凭据。

## 实现范围

- 核心治理：`crates/pixh-store/src/purge.rs`
  - `enabled` 默认关闭；关闭时请求逐字节不变。
  - `presetText`：预设正文，最大 64 KiB，拒绝 NUL。
  - `presetPosition`：`head` / `tail` / `both`；`both` 头部保留全文、尾部只追加短锚，避免重复整份正文。
  - `rewriteRules`：最多 64 条 `{from,to,enabled}`，仅改写 `user` 消息文本；空 `from` 在规范化时丢弃。
  - 不新增 `system` 角色、不改写 `assistant` 历史、不修改原生对话记录；治理后的消息仍满足现有原生确认框的 `user`/`assistant` 文本形状和 1 MiB 上下文上限。
  - 预设已存在时幂等跳过注入，适配同一请求重建/恢复场景。
- 运行时接入：
  - `RuntimeOwner::with_purge` 在构造确认预览和实际执行请求时应用同一份治理配置；`context_sha256` 仍绑定未改写的持久化上下文，`request_sha256` 绑定治理后的实际请求体。
  - `NativeRuntimeWorker` 持有共享的 `PurgeSettings` 快照；每次预览/执行读取同一份配置，运行中修改只影响之后发起的请求。
- 原生宿主：
  - `ModelHost` 在应用私有 profile 目录保存 `purge.json`（读取/写入上限 256 KiB，读取后重新规范化；损坏或超限回退为默认关闭）。
  - 新增受限 IPC：`get_purge_settings` 与 `set_purge_settings`，仅主窗口可调用，只接受严格的 `{settings}` 结构。
- 桌面 UI：
  - 设置页新增“破甲控制台”卡片：启用开关、注入位置、预设正文、逐行改写规则与保存状态。
  - `bridge.mjs` 对返回/提交的配置做独立校验，不把畸形配置或未知字段送进原生层。

## 与 AIGX 破甲控制台的差异

- AIGX 是网关，可直接在 system 消息前插预设；Pixh 的确认协议只接受 `user`/`assistant` 消息，因此 Pixh 把预设治理放在 `user` 消息文本上，以保持确认范围与请求形状不变。
- Pixh 是独立实现的全新源码历史，本功能不复制 AIGX 的第三方预设库、Rust 模块或静态资源；预设正文由用户在本地填写。
- 首版聚焦可验证的请求治理与显式确认，不引入自动重试、异源回退、隐式改档或静默请求改写。

## 验证边界

仓库约定不在本地编译 Rust；本次只运行了 `cargo fmt --all -- --check`、桌面 Node 测试和 JS 语法检查，Rust 编译/测试/clippy 由 Pixh CI 验证。
