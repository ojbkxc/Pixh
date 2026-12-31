# Pixh

Pixh is an independent AI agent desktop workbench for Windows, macOS, and Linux, with a GPT-style workspace and team collaboration.

**First release: v1.0.1 (in preparation).** Pixh is being built as a new, independently authored project. We are not importing the legacy repository or its upstream source history. Third-party dependencies will be explicitly identified and attributed. The compatibility edition remains available in [pi-agent-desktop](https://github.com/ojbkxc/pi-agent-desktop).

---

Pixh 是面向 Windows、macOS 和 Linux 的独立 AI Agent 桌面工作台，采用 GPT 风格界面并保留团队协作能力。

**首版：v1.0.1（准备中）。** Pixh 将由独立实现的代码组成，不整仓导入旧项目及其上游源码历史；必要的第三方依赖将明确标注版本和署名。原 [pi-agent-desktop](https://github.com/ojbkxc/pi-agent-desktop) 仓库继续保留兼容版。正式安装包将在真实平台验收完成后发布。

## Development / 开发状态

The initial source foundation consists of a Rust execution-state core, a Rust profile-lock host, the original static workbench, and release-identity validation. The workbench is currently a local prototype; native IPC, real model execution, installation and signing are not yet enabled.

```sh
cargo test --locked --workspace
node --test apps/desktop/*.test.mjs release/*.test.mjs
```

See [architecture](docs/architecture.md) for the boundaries and next acceptance steps.

## License / 许可证

Pixh's original source is licensed under the [MIT License](LICENSE). Third-party dependencies and incorporated third-party material retain their respective licenses and notices.

Pixh 原创代码采用 [MIT 许可证](LICENSE)。第三方依赖及材料保留各自的许可证和署名。
