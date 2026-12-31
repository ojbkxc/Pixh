# <img src="docs/assets/pixh-wordmark.svg" alt="Pixh" width="144" height="51">

Pixh is an independent AI agent desktop workbench for Windows, macOS, and Linux, with a GPT-style workspace and team collaboration.

**First release: v1.0.1 (in preparation).** Pixh is an independently authored project with a fresh source history. Third-party dependencies are pinned and attributed. The compatibility edition remains available in [pi-agent-desktop](https://github.com/ojbkxc/pi-agent-desktop).

[Releases](https://github.com/ojbkxc/Pixh/releases) · [Architecture](docs/architecture.md) · [Website source](docs/index.html)

---

Pixh 是面向 Windows、macOS 和 Linux 的独立 AI Agent 桌面工作台，采用 GPT 风格界面并保留团队协作能力。

**首版：v1.0.1（准备中）。** Pixh 采用独立实现和全新源码历史；必要的第三方依赖固定版本并保留署名。原 [pi-agent-desktop](https://github.com/ojbkxc/pi-agent-desktop) 仓库继续保留兼容版。正式安装包将在真实平台验收及最终资产校验完成后发布；当前不提供虚构下载地址。

[版本](https://github.com/ojbkxc/Pixh/releases) · [架构](docs/architecture.md) · [官网源码](docs/index.html)

对外品牌及 GitHub 仓库统一为 **Pixh**（`ojbkxc/Pixh`）；应用标识 `com.ojbkxc.pixh` 与可执行文件名 `pixh` 保持不变。 / Pixh is the canonical brand and repository name; the app identifier and executable name remain stable.

## Development / 开发状态

The source includes the Rust execution-state and durable SQLite storage core, a guarded native Tauri workspace boundary, the original GPT-style workbench, team execution primitives, provider transport and plugin contracts. Model and team workflows are being integrated and verified. A compiled or privately inspected candidate alone does not establish a public, installed, signed or notarized release.

源码已包含 Rust 执行状态及 SQLite 持久化核心、原生 Tauri 工作区边界、原创 GPT 风格工作台、团队执行基础、模型传输和插件契约。模型与团队完整工作流仍在集成和验证。编译或私有安装包字节检查通过，并不等于正式发布、真实安装、签名或公证完成。

```sh
cargo test --locked --workspace
node --test apps/desktop/*.test.mjs release/*.test.mjs
```

See [architecture](docs/architecture.md) for the boundaries and next acceptance steps.

## License / 许可证

Pixh's original source is licensed under the [MIT License](LICENSE). Third-party dependencies and incorporated third-party material retain their respective licenses and notices. The [source-lock notice inventory](third-party-notices/rust/manifest.json) includes build-only and target-specific dependencies; it does not establish the actual shipped dependency graph or legal compliance.

Pixh 原创代码采用 [MIT 许可证](LICENSE)。第三方依赖及材料保留各自的许可证和署名。[源码锁定依赖清单](third-party-notices/rust/manifest.json) 包含仅构建时使用或特定平台使用的依赖，不代表实际安装包交付范围或法律合规结论。
