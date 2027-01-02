# <img src="docs/assets/pixh-wordmark.svg" alt="Pixh" width="144" height="51">

Pixh is an independent AI agent desktop workbench for Windows, macOS, and Linux, with a GPT-style workspace and team collaboration.

**Latest release: [v1.0.3](https://github.com/ojbkxc/Pixh/releases/tag/v1.0.3) (detached signatures included).** Pixh is an independently authored project with a fresh source history. Third-party dependencies are pinned and attributed. The compatibility edition remains available in [pi-agent-desktop](https://github.com/ojbkxc/pi-agent-desktop).

[Releases](https://github.com/ojbkxc/Pixh/releases) · [Architecture](docs/architecture.md) · [Website source](docs/index.html)

---

Pixh 是面向 Windows、macOS 和 Linux 的独立 AI Agent 桌面工作台，采用 GPT 风格界面并保留团队协作能力。

**最新版本：[v1.0.3](https://github.com/ojbkxc/Pixh/releases/tag/v1.0.3)（附独立签名）。** Pixh 采用独立实现和全新源码历史；必要的第三方依赖固定版本并保留署名。原 [pi-agent-desktop](https://github.com/ojbkxc/pi-agent-desktop) 仓库继续保留兼容版。

## 界面预览 / Screenshots

开发版界面，点击图片查看原图。 / Click any screenshot of the development build to view it at full size.

<p align="center">
  <a href="docs/assets/screenshots/desktop.png"><img src="docs/assets/screenshots/desktop.png" width="50%" alt="Pixh 浅色版对话首页 / Light mode" title="浅色版 · Light mode"></a>
  <a href="docs/assets/screenshots/dark.png"><img src="docs/assets/screenshots/dark.png" width="47%" alt="Pixh 深色版对话首页 / Dark mode" title="深色版 · Dark mode"></a>
</p>
<p align="center">
  <a href="docs/assets/screenshots/narrow.png"><img src="docs/assets/screenshots/narrow.png" width="23%" alt="Pixh 窄屏版对话布局 / Narrow layout" title="窄屏版 · Narrow layout"></a>
  <a href="docs/assets/screenshots/settings.png"><img src="docs/assets/screenshots/settings.png" width="74%" alt="Pixh 设置页中的外观与模型连接 / Appearance and model settings" title="设置页 · Settings"></a>
</p>

## 下载 / Downloads

| 平台 / Platform | 下载 / Download | 说明 / Note |
| --- | --- | --- |
| Windows x64 | [Pixh-1.0.3-windows-x64.exe](https://github.com/ojbkxc/Pixh/releases/download/v1.0.3/Pixh-1.0.3-windows-x64.exe) | NSIS · 简体中文 · `currentUser` |
| macOS Apple Silicon (arm64) | [Pixh-1.0.3-macos-arm64.dmg](https://github.com/ojbkxc/Pixh/releases/download/v1.0.3/Pixh-1.0.3-macos-arm64.dmg) | DMG · 未验证公证 |
| macOS Intel (x64) | [Pixh-1.0.3-macos-x64.dmg](https://github.com/ojbkxc/Pixh/releases/download/v1.0.3/Pixh-1.0.3-macos-x64.dmg) | DMG · 未验证公证 |
| Linux x64 | [Pixh-1.0.3-linux-x64.deb](https://github.com/ojbkxc/Pixh/releases/download/v1.0.3/Pixh-1.0.3-linux-x64.deb) | Debian 包 |
| SHA-256 校验和 | [SHA256SUMS.txt](https://github.com/ojbkxc/Pixh/releases/download/v1.0.3/SHA256SUMS.txt) | 校验下载字节一致性（安装包与 `.sig`） |

> v1.0.3 附带四个安装包各自的 Tauri 格式独立签名（`.sig`）和 SHA-256 校验和。Windows 代码签名、Apple 签名和公证及自动更新均未验证。[v1.0.2](https://github.com/ojbkxc/Pixh/releases/tag/v1.0.2) 与 [v1.0.1](https://github.com/ojbkxc/Pixh/releases/tag/v1.0.1) 仍可下载。

[版本](https://github.com/ojbkxc/Pixh/releases) · [架构](docs/architecture.md) · [官网源码](docs/index.html)

对外品牌及 GitHub 仓库统一为 **Pixh**（`ojbkxc/Pixh`）；应用标识 `com.ojbkxc.pixh` 与可执行文件名 `pixh` 保持不变。 / Pixh is the canonical brand and repository name; the app identifier and executable name remain stable.

## 使用本机 pi / Local pi

源码版支持通过 `/pixh` 连接已安装的 pi，在浏览器里查看当前分支、发送消息和停止运行。模型、工具和版本由本机 pi 管理。[桌面端连接指南](docs/pi-desktop.md) · [源码扩展与权限说明](apps/pi/README.md)

## Development / 开发状态

当前开发目标为 **v1.0.4**。上方下载仍指向已发布的 v1.0.3。

The v1.0.3 installers above were built, verified and published by the protected four-platform GitHub Actions workflow. The earlier v1.0.2 and v1.0.1 releases remain available and were not modified.

上述 v1.0.3 安装包由受保护的四平台 GitHub Actions 流程构建、校验并发布；旧版 v1.0.2 与 v1.0.1 保持可下载且未被修改。

### 模型对话入门

1. 在桌面端创建或选择原生工作区。在「设置 → 服务商与模型」启用原生模型服务，阅读并确认系统提示。
2. 填写服务商提供的完整 HTTPS Chat Completions 地址（包含接口路径）和模型 ID。选择认证方式，按需输入 API Key，确认创建并启用配置。
3. 在「工作区对话」中选择「发送给模型」并确认。本地笔记不会发送给模型。密钥只在当前会话有效，重启后需重新输入。

The source includes the Rust execution-state and durable SQLite storage core, a guarded native Tauri workspace boundary, the original GPT-style workbench, team execution primitives, provider transport and plugin contracts. v1.0.3 adds bounded project search and workspace tools, Anthropic Messages streaming, model discovery, a six-way team execution pool, credential custody, the sandboxed LSP stdio host and a broader reviewed plugin lifecycle. OS code signing, notarization and automatic updates remain disabled; detached updater-format signatures are not OS-trusted signatures.

源码已包含 Rust 执行状态及 SQLite 持久化核心、原生 Tauri 工作区边界、原创 GPT 风格工作台、团队执行基础、模型传输和插件契约。v1.0.3 新增有界项目搜索与工作区工具、Anthropic Messages 流式协议、模型发现、六路团队执行池、凭据保管、沙箱化 LSP stdio 宿主及更完整的受审核插件生命周期。操作系统代码签名、公证和自动更新仍未启用；独立更新签名不等同于系统信任的签名。

```sh
cargo test --locked --workspace
node --test apps/desktop/*.test.mjs release/*.test.mjs
```

[开发版对话操作指南](apps/desktop/README.md#对话操作开发版) · [Workbench shortcuts and conversation tools](apps/desktop/README.md)

See [architecture](docs/architecture.md) for the boundaries and next acceptance steps.

The built-in request-governance console ("破甲控制台") is documented in [docs/purge-console.md](docs/purge-console.md): why it is built into the trusted runtime instead of a plugin, what it can rewrite, and how native consent still binds the governed request.

## License / 许可证

Pixh's original source is licensed under the [MIT License](LICENSE). Third-party dependencies and incorporated third-party material retain their respective licenses and notices. The [source-lock notice inventory](third-party-notices/rust/manifest.json) includes build-only and target-specific dependencies; it does not establish the actual shipped dependency graph or legal compliance.

Pixh 原创代码采用 [MIT 许可证](LICENSE)。第三方依赖及材料保留各自的许可证和署名。[源码锁定依赖清单](third-party-notices/rust/manifest.json) 包含仅构建时使用或特定平台使用的依赖，不代表实际安装包交付范围或法律合规结论。
