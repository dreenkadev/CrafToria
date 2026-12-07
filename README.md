<p align="center">
  <img src="./assets/public/craftoria-previewgif.gif" alt="CrafToria Preview" width="640" />
</p>

# CrafToria

**U World. U Agents. U Quests.**

CrafToria is an open-source, self-hosted AI agent platform that turns autonomous AI workflows into an interactive fantasy world.

Manage AI agents, delegate tasks, explore a pixel-art world, and watch your agents bring their work to life.

## ✦ What makes CrafToria different?

- **Autonomous Agents** — Execute tasks, use tools, manage workflows, and work through multi-step objectives.
- **Multi-Agent Orchestration** — A main agent coordinates specialized subagents.
- **Interactive World** — Agent activities are represented through a living 2D pixel-art environment.
- **Control Dashboard** — Manage providers, agents, tasks, tools, permissions, and system activity.
- **Persistent Workspace** — Organize projects, files, memories, and task history.
- **User-Controlled AI** — Connect supported cloud or local model providers using your own credentials.
- **Self-Hosted** — Run locally or deploy on your own server.

## 🌍 Explore the World

The world is designed around eight distinct biomes:

| Biome         | Environment                             |
| ------------- | --------------------------------------- |
| Grassland     | Open fields and green landscapes        |
| Dense Forest  | Deep forests and vegetation             |
| Snow          | Frozen landscapes and snowy forests     |
| Desert        | Sand dunes and ancient formations       |
| Autumn Forest | Warm foliage and woodland paths         |
| Swamp         | Dark water and moss-covered terrain     |
| Volcanic      | Volcanic rock and flowing lava          |
| Crystal       | Ancient formations and glowing crystals |

Explore, gather resources, craft, complete quests, and progress through the world.

World progression is separate from agent capabilities. Your agents never need player levels or biome unlocks to perform their work.

## ⚙️ How It Works

CrafToria has two complementary experiences:

**World View**

An interactive pixel-art environment where agent activities become visible through characters, events, and world interactions.

**Control View**

A dedicated control interface for managing agents, tasks, providers, workspaces, tools, permissions, and system operations.

The world visualizes agent execution. It does not control or determine whether a task succeeds.

## 🏗️ Architecture

CrafToria follows a modular monolith architecture.

| Component    | Technology           |
| ------------ | -------------------- |
| Frontend     | Svelte 5, TypeScript |
| 2D Rendering | PixiJS               |
| Backend      | Rust, Tokio, Axum    |
| API          | HTTP & WebSocket     |
| Database     | SQLite               |
| Deployment   | Docker Compose       |

Designed for local and self-hosted deployments, with provider adapters for cloud and local AI models.

## 🔒 Security Principles

- Default-deny permissions
- Least-privilege access
- Explicit approval for sensitive actions
- Workspace and filesystem isolation
- Secret protection
- Auditable execution
- Safe task recovery
- No implicit trust in model-generated output

## 🚧 Development Status

CrafToria is under active development.

Core architecture, agent capabilities, world systems, and visual assets are being developed incrementally.

Features are not considered complete until their implementation, persistence, security, tests, and acceptance criteria are verified.

## 📚 Documentation

Project documentation covers:

- Implementation Reference
- Feature Catalog and Specifications
- UI/UX Specification
- World Design
- NPC and Wildlife Systems
- Asset Production Guidelines
- Security Architecture

See the repository documentation for technical details and development guidelines.

## 🤝 Contributing

Contributions, ideas, bug reports, and discussions are welcome.

Please read the project's contribution guidelines before submitting changes.

## 📜 License

CrafToria uses a strictly separated dual-licensing model:

- **Source Code & Documentation:** Licensed under the **MIT License** ([LICENSE-MIT](./LICENSE-MIT)). The MIT License **explicitly excludes** all files under `assets/`.
- **Original CrafToria Assets (`assets/audio/`, `assets/sprites/`):** Governed by the custom **CrafToria Asset License 1.0** ([LICENSE-CAL-1.0.md](./LICENSE-CAL-1.0.md)) — not an OSI-approved or open-content license. Small selections may be used in personal or commercial games with attribution; standalone asset-pack redistribution, branding/trademark reuse, and bulk category/clone reproduction are prohibited.
- **Third-Party Fonts (`assets/branding_typography/fonts/`):** `Inter` and `Noto Sans Mono` remain under the **SIL Open Font License 1.1** (`assets/branding_typography/fonts/licenses/`).

See [LICENSES.md](./LICENSES.md) and [assets/LICENSE](./assets/LICENSE) for the complete license mapping, third-party exclusions, and asset provenance notes.

---

<p align="center">
  <strong>CrafToria</strong>
  <br/>
  U World. U Agents. U Quests.
</p>
