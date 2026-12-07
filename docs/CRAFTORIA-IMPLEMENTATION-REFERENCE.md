# CRAFTORIA — IMPLEMENTATION REFERENCE

**Status:** Draft acuan pengembangan  
**Versi:** 0.1  
**Tanggal:** 26 November 2026  
**Produk:** Craftoria  
**Tagline:** U World. U Agents. U Quests.

---

# 1. PRODUCT FOUNDATION

## 1.1 Product Definition

Craftoria adalah AI Agent Platform yang merepresentasikan aktivitas agent melalui dunia 2D pixel-art interaktif.

Agent merupakan produk utama. World merupakan lapisan visual dan interaksi yang membuat aktivitas automation lebih mudah dipahami dan tidak monoton.

Craftoria bukan game yang kebetulan memiliki AI agent.

## 1.2 Product Principles

1. Agent-first, world-powered.
2. Agent execution menjadi sumber kebenaran status pekerjaan.
3. World Simulation hanya merepresentasikan event dari sistem agent.
4. Semua pekerjaan agent tetap berjalan tanpa pengguna harus mengawasi World View.
5. Pengguna dapat berpindah ke Control Dashboard kapan saja.
6. Progression tidak boleh mengunci fitur inti agent.
7. Survival tidak boleh memengaruhi pekerjaan agent.
8. Sistem harus mendukung pemula dan advanced user.
9. Local dan self-hosted cloud sama-sama didukung.
10. Sistem harus tetap bisa dibuka ketika tidak ada koneksi AI provider.

## 1.3 Product Domains

Craftoria memiliki empat domain utama:

- Agent Domain — seluruh 111 fitur agent.
- World Domain — seluruh 42 fitur world.
- Progression Domain — XP pengguna, quest, achievement, dan unlock.
- Presentation Domain — World View, Quick Control Popup, dan Control Dashboard.

Keempatnya berjalan dalam satu modular monolith pada MVP.

---

# 2. SYSTEM ARCHITECTURE

## 2.1 Technology Stack

| Layer | Technology |
|---|---|
| Frontend | Svelte 5 |
| Language | TypeScript |
| 2D Renderer | PixiJS |
| Backend | Rust |
| Async Runtime | Tokio |
| HTTP API | Axum |
| Realtime | WebSocket |
| HTTP Client | Reqwest |
| Serialization | Serde |
| Database | SQLite |
| Database Access | SQLx |
| Logging | tracing |
| CLI | Clap |
| Configuration | TOML / Figment |
| Deployment | Docker Compose |

Versi dependency harus dikunci dalam project dan diperbarui melalui proses pengujian.

## 2.2 High-Level Architecture

```text
                 CRAFTORIA CLIENT
                       |
        +--------------+--------------+
        |              |              |
     World View    Quick Control   Dashboard
        |              |              |
        +--------------+--------------+
                       |
                 HTTP / WebSocket
                       |
                AXUM API GATEWAY
                       |
             APPLICATION SERVICES
                       |
       +---------------+----------------+
       |               |                |
   AGENT DOMAIN     WORLD DOMAIN    PROGRESSION
       |               |                |
   Agent Runtime    World Engine     Player XP
   Orchestrator     World Events     Quest
   Tool Registry    Simulation       Achievement
   Memory           NPC/Worker       Unlocks
   Skills           Environment
   Automation       Inventory
       |               |                |
       +---------------+----------------+
                       |
                SHARED INFRASTRUCTURE
                       |
       +---------------+----------------+
       |               |                |
     SQLite        Filesystem       Event Bus
       |               |                |
       +---------------+----------------+
                       |
               PROVIDER ADAPTERS
                       |
       OpenAI / Anthropic / Compatible
             / Ollama / Custom
```

## 2.3 Architectural Rules

- Frontend tidak boleh menjalankan agent runtime secara langsung.
- Semua perubahan data penting melewati backend.
- World Engine tidak boleh menentukan keberhasilan task.
- Agent Runtime tidak boleh bergantung pada animasi atau kondisi World.
- Progression tidak boleh menjadi dependency Agent Runtime.
- Event penting harus memiliki identifier dan timestamp.
- Task state harus tersimpan secara persisten.
- Proses agent harus dapat dipulihkan setelah restart.
- Komponen internal berkomunikasi melalui application service dan event contract.

## 2.4 Event Flow

Contoh ketika pengguna memberikan task:

```text
User Request
    |
    v
Agent Runtime
    |
    v
Task Created
    |
    v
Orchestrator
    |
    +----> Subagent Delegation
    |
    v
Tool Execution
    |
    v
Task Progress Events
    |
    +----> Observability
    |
    +----> World Event Adapter
    |             |
    |             v
    |        World Simulation
    |             |
    |             v
    |        Character Animation
    |
    v
Task Completion
    |
    +----> Artifact Storage
    |
    +----> Task Result
    |
    +----> Optional Progression Reward
```

World Event Adapter harus menerjemahkan event backend menjadi representasi visual tanpa mengubah status task.

## 2.5 Initial Repository Structure

```text
craftoria/
├── apps/
│   └── web/
│       ├── src/
│       │   ├── routes/
│       │   ├── components/
│       │   ├── world/
│       │   ├── dashboard/
│       │   ├── controls/
│       │   └── services/
│       └── static/
│
├── crates/
│   └── craftoria/
│       └── src/
│           ├── api/
│           ├── agent/
│           ├── world/
│           ├── progression/
│           ├── providers/
│           ├── tools/
│           ├── memory/
│           ├── skills/
│           ├── automation/
│           ├── security/
│           ├── storage/
│           ├── events/
│           ├── observability/
│           └── main.rs
│
├── assets/
├── migrations/
├── config/
├── docs/
├── scripts/
├── tests/
├── docker/
├── Cargo.toml
├── compose.yaml
└── README.md
```

Struktur ini merupakan titik awal. Jangan memecah setiap modul menjadi crate terpisah sebelum memang dibutuhkan.

---

# 3. FEATURE SPECIFICATION

## 3.1 Agent Features

Seluruh 111 fitur yang sudah disepakati menjadi master feature inventory.

Kategori A–L tetap dipertahankan:

A. Agent Runtime & Intelligence  
B. Memory System  
C. Skills System  
D. Tool & Integration System  
E. Multi-Agent System  
F. Automation & Scheduling  
G. Workspace & File Operations  
H. Communication & Gateway  
I. Security & Permissions  
J. Multimodal  
K. Observability & Reliability  
L. Extensibility & Developer Platform  

Ditambah sembilan fitur tambahan:

- Self-Learning Skills
- Goal Management
- Human-in-the-Loop
- Session Steering
- Batch Execution
- Workflow Pipelines
- Tool Schema Discovery
- Data Export
- Backup & Restore

Jumlah tetap 111 fitur.

## 3.2 World Features

Seluruh 42 world features tetap dipertahankan sesuai master inventory.

Implementasinya dibagi menjadi:

- World Environment
- World Navigation
- Characters & NPC
- Agent Representation
- Gathering & Crafting
- Farming & Resources
- Combat & Exploration
- Quest & Loot
- Progression Representation
- Workspace & Compute Representation

## 3.3 Feature Specification Template

Setiap fitur wajib memiliki dokumentasi:

| Field | Description |
|---|---|
| Feature ID | Identifier unik |
| Feature Name | Nama fitur |
| Domain | Agent / World / Progression / UI |
| Purpose | Tujuan fitur |
| User Flow | Cara pengguna menggunakannya |
| Backend Logic | Proses internal |
| Frontend UI | Tampilan dan interaksi |
| Data Model | Data yang diperlukan |
| Dependencies | Ketergantungan fitur |
| Security | Permission dan batas akses |
| Error Handling | Penanganan kegagalan |
| Testing | Pengujian |
| Acceptance Criteria | Kriteria selesai |
| Status | Planned / In Progress / Testing / Done |

Tidak boleh menandai fitur Done hanya karena tampilannya sudah ada. Backend, persistence, security, testing, dan dokumentasi harus sesuai acceptance criteria.

---

# 4. AGENT BEHAVIOR DESIGN

## 4.1 Agent Hierarchy

```text
                 USER
                   |
                   v
            MAIN AGENT
             /   |   \
            /    |    \
       Worker A Worker B Worker C
            \    |    /
             \   |   /
           RESULT AGGREGATOR
                   |
                   v
               USER RESULT
```

Main Agent bertugas menerima permintaan, menentukan strategi, membagi pekerjaan, mengawasi hasil, dan menggabungkan output.

Subagent memiliki:

- Role.
- Permission profile.
- Isolated context.
- Workspace scope.
- Tool access.
- Execution state.
- Result reporting.

## 4.2 Execution Lifecycle

```text
CREATED
   |
   v
PLANNING
   |
   v
AWAITING_APPROVAL (if required)
   |
   v
RUNNING
   |
   +----> PAUSED
   |
   +----> WAITING_FOR_INPUT
   |
   +----> FAILED
   |
   v
COMPLETED
```

Task yang gagal tidak boleh dilaporkan berhasil.

## 4.3 Failure Handling

Sistem harus menangani:

- Provider timeout.
- Rate limit.
- Invalid tool arguments.
- Tool execution failure.
- Network interruption.
- Process crash.
- Context overflow.
- Subagent failure.
- Partial result.
- User cancellation.

Gunakan retry policy yang dibatasi, exponential backoff jika sesuai, idempotency untuk operasi yang mendukungnya, dan persistent task state.

## 4.4 Approval Policy

Operasi dibagi berdasarkan tingkat risiko:

- Low risk: dapat berjalan otomatis sesuai permission.
- Medium risk: mengikuti permission profile dan konfigurasi pengguna.
- High risk: memerlukan approval eksplisit.
- Prohibited: selalu ditolak.

Approval tidak boleh dilewati hanya karena agent memiliki tingkat autonomy tinggi.

---

# 5. DATA ARCHITECTURE

## 5.1 Database Strategy

SQLite menjadi database utama untuk MVP.

Gunakan:

- Foreign key.
- Migration versioning.
- Transaction.
- WAL mode.
- Indexing.
- Backup dan restore.
- Persistent job state.

WAL bukan pengganti backup. Backup harus menggunakan metode yang aman terhadap transaksi aktif.

## 5.2 Core Data Entities

| Entity | Purpose |
|---|---|
| users | Identitas pengguna lokal |
| settings | Konfigurasi aplikasi |
| providers | Provider AI |
| models | Model yang tersedia |
| agents | Konfigurasi agent |
| agent_roles | Role agent |
| sessions | Sesi percakapan |
| messages | Riwayat pesan |
| tasks | Task utama |
| task_events | Riwayat perubahan task |
| subagent_runs | Eksekusi subagent |
| tool_registry | Daftar tool |
| tool_executions | Riwayat penggunaan tool |
| permissions | Permission profile |
| approvals | Permintaan persetujuan |
| memories | Data memory |
| skills | Skill registry |
| workflows | Workflow definitions |
| scheduled_jobs | Job terjadwal |
| artifacts | Output pekerjaan |
| workspaces | Workspace pengguna |
| world_state | State dunia |
| world_entities | Entitas dunia |
| world_locations | Lokasi dunia |
| player_state | State karakter pengguna |
| inventory | Item pengguna |
| quests | Quest |
| progression | XP dan level pengguna |
| achievements | Achievement |
| custom_map_pins | Pin buatan pengguna |
| audit_logs | Aktivitas keamanan |

Daftar ini adalah entity inventory awal, bukan schema SQL final. Relasi, constraints, indexes, dan strategi migrasi perlu didefinisikan saat database design.

## 5.3 Data Ownership

- Agent Domain memiliki task dan execution state.
- World Domain memiliki simulation state.
- Progression Domain memiliki player XP dan unlock.
- Artifact Storage memiliki file hasil pekerjaan.
- Audit System memiliki catatan aktivitas keamanan.

Tidak boleh ada dua domain yang menjadi pemilik utama data yang sama.

## 5.4 Event Model

Setiap event minimal memiliki:

- event_id
- event_type
- aggregate_id
- timestamp
- schema_version
- payload
- correlation_id
- causation_id

Event yang sama tidak boleh menghasilkan reward atau perubahan state berulang akibat duplikasi pengiriman.

---

# 6. SECURITY ARCHITECTURE

## 6.1 Security Principles

1. Default deny.
2. Least privilege.
3. Explicit approval.
4. Workspace isolation.
5. Secret isolation.
6. Auditability.
7. Safe recovery.
8. No implicit trust in model output.

## 6.2 Required Security Components

- Authentication.
- Authorization.
- Permission profiles.
- Tool allowlist dan denylist.
- Secret manager.
- Sandboxed execution.
- Filesystem boundaries.
- Process isolation.
- Approval service.
- Audit logs.
- Prompt-injection defense.
- API authentication.
- Session authentication.
- Rate limiting.
- Secure WebSocket authentication.

## 6.3 Threat Scenarios

| Threat | Required Mitigation |
|---|---|
| Prompt injection | Untrusted content isolation dan tool policy |
| Malicious skill | Validation, permission review, approval |
| Unauthorized filesystem access | Workspace sandbox |
| Secret leakage | Secret redaction dan isolated storage |
| Dangerous command | Command policy dan approval |
| Unauthorized API access | Authentication dan authorization |
| Malicious plugin | Plugin lifecycle dan permission |
| Task replay | Idempotency dan event validation |

Skill, plugin, MCP server, dan custom tool tidak boleh otomatis dipercaya hanya karena berhasil di-install.

---

# 7. UI/UX SPECIFICATION

## 7.1 Main Experience

Saat Craftoria dibuka, pengguna langsung masuk ke World View.

```text
+------------------------------------------------+
| Minimap                       Notifications    |
|                                                |
|                                                |
|                                                |
|                  WORLD VIEW                   |
|                                                |
|                                                |
|                                                |
|                                                |
| Character / Agent / NPC / Environment         |
|                                                |
|-----------------------------------------------|
| Quick Actions                 Quick Control   |
+------------------------------------------------+
```

## 7.2 Quick Control Popup

Berisi:

- Agent status.
- Active provider dan model.
- Active task.
- Notification.
- Quick settings.
- Pause/resume jika didukung.
- Shortcut menuju Control Dashboard.

Popup bukan pengganti dashboard.

## 7.3 Control Dashboard

Memuat:

- Agent management.
- Sessions.
- Tasks.
- Providers.
- Models.
- Skills.
- Tools.
- Subagents.
- Memory.
- Automation.
- Workflows.
- Permissions.
- Logs.
- Costs.
- Artifacts.
- Workspace.
- System settings.

## 7.4 World HUD

Elemen:

- Minimap.
- Player status.
- Current biome.
- Active quest.
- Agent activity indicator.
- Inventory shortcut.
- Map shortcut.
- Quick Control.

Elemen yang tidak relevan dengan pekerjaan agent tidak boleh mendominasi layar.

## 7.5 UX Rules

- Dashboard tetap dapat diakses tanpa masuk ke World View.
- World View tidak boleh menghalangi penyelesaian task.
- Animasi dapat dikurangi atau dinonaktifkan.
- Status task harus tersedia dalam bentuk teks.
- Pengguna dapat melihat detail task dari representasi agent di dunia.
- Notifikasi tidak boleh mengganggu pekerjaan secara berlebihan.
- Responsive layout harus diuji pada desktop dan layar kecil.

---

# 8. GAME DESIGN DOCUMENT

## 8.1 World Structure

Model dunia: Hybrid Open World.

Overworld terhubung, sedangkan dungeon, cave, secret area, dan boss arena dapat menggunakan sub-area terpisah.

Delapan biome:

| Biome | Proposed Unlock |
|---|---:|
| Meadow | Lv 1 |
| Forest | Lv 2 |
| Coast | Lv 3 |
| Swamp | Lv 5 |
| Desert | Lv 7 |
| Snowfield | Lv 9 |
| Enchanted Forest | Lv 12 |
| Volcanic | Lv 15 |

Level tersebut merupakan rancangan awal dan perlu balancing.

## 8.2 Location Types

1. Village
2. Town
3. Hub
4. Cave
5. Dungeon
6. Secret Area
7. Mine
8. Ruins
9. Outpost
10. Boss Arena

Lokasi langka harus ditemukan melalui eksplorasi, bukan otomatis muncul hanya karena level pengguna cukup.

## 8.3 World Simulation

Sistem dunia harus mendukung:

- Day-night cycle.
- Regional weather.
- Procedural generation.
- Pathfinding.
- Collision dan hitbox.
- Environment interaction.
- NPC behavior.
- Character animation.
- Resource spawning.
- Inventory.
- Crafting.
- Farming.
- Gathering.
- Mining.
- Combat.
- Quest.
- Loot.

Cuaca yang sudah disepakati:

Clear, Cloudy, Rain, Thunderstorm, Snow, Fog, Heatwave.

Tidak ada seasonal cycle.

## 8.4 Survival

Casual difficulty dengan sistem:

- HP.
- Stamina.
- Temperature.
- Hunger.
- Thirst.
- Environmental damage.
- Status effects.
- Equipment resistance.
- Recovery.

Tidak ada permanent death atau kehilangan seluruh inventory.

Survival tidak boleh menghentikan atau merusak agent execution.

## 8.5 Progression

Craftoria memiliki progression pengguna yang terpisah dari agent skills.

Reward dapat berupa:

- Player XP.
- Achievement.
- Cosmetics.
- New location.
- New biome.
- World Skills.
- Optional world features.

Core agent capabilities tidak boleh dikunci melalui progression.

## 8.6 World Map

Map harus memiliki:

- Player marker.
- Biome boundaries.
- Location pins.
- Fog of war.
- Quest markers.
- Custom pins.
- Pin categories.
- Pin notes.
- Zoom dan pan.
- Map legend.

World coordinate harus konsisten dengan World Simulation.

Custom pins harus tersimpan secara persisten.

---

# 9. ASSET PRODUCTION DOCUMENT

## 9.1 Visual Direction

Acuan visual: cozy top-down 2D pixel-art RPG.

Referensi visual dapat mengambil inspirasi dari bahasa visual Stardew Valley, tetapi Craftoria harus memiliki identitas visual sendiri.

Target:

- Top-down 2D.
- Consistent pixel density.
- Readable sprites.
- Consistent palette.
- Seamless tiles.
- Reusable assets.
- Low rendering overhead.
- No unnecessary visual effects.

## 9.2 Initial Asset Standards

Rekomendasi awal, bukan keputusan final:

| Property | Initial Standard |
|---|---|
| Tile size | 16×16 atau 32×32 px |
| World view | Top-down 2D |
| Character style | Pixel-art spritesheet |
| Texture filtering | Nearest-neighbor |
| Static image | PNG |
| Sprite animation | Spritesheet + JSON metadata |
| Audio | OGG / WAV |
| Map data | JSON atau format map editor |
| Naming | lowercase-kebab-case |

Gunakan satu ukuran tile utama untuk konsistensi. Ukuran 32×32 dapat menjadi kandidat awal, tetapi harus diuji melalui prototype sebelum dikunci.

## 9.3 Asset Categories

### A. Terrain & Environment

- Grass tiles.
- Dirt tiles.
- Stone tiles.
- Sand tiles.
- Snow tiles.
- Water tiles.
- Lava tiles.
- River.
- Beach.
- Cliffs.
- Bridges.
- Paths.
- Terrain transitions.
- Ground decorations.

### B. Flora

- Oak tree.
- Pine tree.
- Birch tree.
- Palm tree.
- Dead tree.
- Bush.
- Flower.
- Grass tufts.
- Mushroom.
- Crop plants.
- Fruit trees.
- Swamp vegetation.
- Desert vegetation.
- Snow vegetation.
- Enchanted vegetation.

### C. Rocks & Resources

- Small rocks.
- Large rocks.
- Ore deposits.
- Coal.
- Iron.
- Copper.
- Gold.
- Rare minerals.
- Crystals.
- Wood logs.
- Branches.
- Collectible resources.

### D. Buildings

- Small houses.
- Large houses.
- Town hall.
- General store.
- Blacksmith.
- Workshop.
- Farmhouse.
- Guild hall.
- Tavern.
- Storage building.
- Laboratory.
- Outpost.
- Dungeon entrance.
- Mine entrance.
- Ruins.
- Bridge.
- Fences.
- Doors and windows.

### E. Characters

- Player character.
- NPC villagers.
- Merchant.
- Farmer.
- Blacksmith.
- Guild NPC.
- Worker.
- Main Agent.
- Subagent.
- Enemy.
- Boss.
- Animals.

### F. Character Animations

Minimal animation set:

- Idle.
- Walk.
- Run.
- Interact.
- Gather.
- Chop.
- Mine.
- Farm.
- Craft.
- Attack.
- Hurt.
- Cast.
- Death / defeat animation for non-player entities where needed.

### G. Animals

- Chicken.
- Cow.
- Sheep.
- Pig.
- Horse.
- Cat.
- Dog.
- Deer.
- Rabbit.
- Bird.
- Fish.
- Frog.
- Wolf.
- Bear.
- Biome-specific creatures.

### H. Monsters & Bosses

- Slime.
- Skeleton.
- Goblin.
- Bat.
- Spider.
- Swamp monster.
- Desert monster.
- Snow monster.
- Enchanted creature.
- Volcanic creature.
- Dungeon boss.
- Regional boss.

### I. Items & Equipment

- Wood.
- Stone.
- Ore.
- Fiber.
- Food.
- Seeds.
- Potions.
- Pickaxe.
- Axe.
- Hoe.
- Watering can.
- Fishing rod.
- Sword.
- Shield.
- Armor.
- Helmet.
- Boots.
- Accessories.
- Crafting stations.
- Quest items.
- Loot.

### J. UI & Icons

- Inventory slots.
- Item icons.
- Quest markers.
- Map markers.
- Biome icons.
- Agent status icons.
- Tool icons.
- Task indicators.
- HP bar.
- Stamina bar.
- Temperature indicator.
- Hunger indicator.
- Thirst indicator.
- XP bar.
- Level indicator.
- Notification icons.
- Interaction prompts.
- Menus.
- Buttons.
- Panels.
- Tooltips.

### K. VFX

- Dust.
- Rain.
- Snowfall.
- Fog.
- Lightning.
- Heat distortion.
- Water splash.
- Mining particles.
- Gathering particles.
- Crafting particles.
- Magic effects.
- Combat impact.
- Level-up effect.
- Quest completion effect.
- Task completion indicator.

### L. Audio

- Meadow ambience.
- Forest ambience.
- Coast ambience.
- Swamp ambience.
- Desert ambience.
- Snowfield ambience.
- Enchanted forest ambience.
- Volcanic ambience.
- Footsteps.
- Water.
- Rain.
- Thunder.
- Wind.
- Interaction.
- Gathering.
- Mining.
- Crafting.
- Combat.
- UI feedback.
- Notifications.
- Background music.

## 9.4 Asset Manifest

Setiap asset harus terdaftar dalam manifest.

| Field | Description |
|---|---|
| asset_id | Unique identifier |
| asset_name | Asset name |
| category | Category |
| biome | Related biome |
| file_path | Local path |
| format | PNG / JSON / OGG |
| dimensions | Width × height |
| animation | Animation metadata |
| source_url | Original source |
| author | Asset creator |
| license | License |
| attribution | Attribution requirement |
| status | Required / Found / Validated / Integrated |
| notes | Additional information |

Contoh:

```json
{
  "asset_id": "env.meadow.oak_tree",
  "asset_name": "oak-tree",
  "category": "environment",
  "biome": "meadow",
  "file_path": "assets/world/flora/oak-tree.png",
  "format": "png",
  "dimensions": "32x48",
  "animation": null,
  "source_url": null,
  "author": null,
  "license": null,
  "attribution": null,
  "status": "required",
  "notes": "Static oak tree sprite"
}
```

## 9.5 Asset Acquisition Rules

Prioritaskan:

1. Free assets.
2. Open-license assets.
3. Public-domain assets.
4. Self-generated assets.
5. Commissioned assets hanya jika memang diperlukan.

Sumber riset yang dapat digunakan:

- Kenney
- OpenGameArt
- itch.io Free Game Assets
- CraftPix Free Assets
- GameDev Market Free Assets

Setiap asset harus melalui pemeriksaan:

- License compatibility.
- Commercial-use permission.
- Attribution requirements.
- Modification permission.
- Redistribution permission.
- Visual consistency.
- Technical compatibility.
- Duplicate detection.

Jangan menganggap semua asset berlabel free otomatis boleh digunakan untuk semua tujuan.

## 9.6 Asset Validation

Sebelum asset masuk ke game:

- Periksa ukuran.
- Periksa transparansi.
- Periksa sprite boundaries.
- Periksa animasi.
- Periksa tile seams.
- Periksa palette.
- Periksa pixel density.
- Periksa lisensi.
- Periksa rendering di PixiJS.
- Periksa penggunaan memori.

## 9.7 Asset Loading Strategy

Kelompokkan asset berdasarkan kebutuhan:

- Core UI.
- Player.
- Meadow.
- Forest.
- Coast.
- Swamp.
- Desert.
- Snowfield.
- Enchanted Forest.
- Volcanic.
- NPC.
- Monsters.
- Audio.
- VFX.

Jangan memuat semua biome sekaligus. Gunakan asset bundles, caching, background loading, dan unloading asset yang sudah tidak dibutuhkan.

---

# 10. TESTING & QUALITY STRATEGY

## 10.1 Testing Layers

| Test | Purpose |
|---|---|
| Unit | Menguji fungsi individual |
| Integration | Menguji komunikasi antar modul |
| API | Menguji endpoint |
| Database | Menguji persistence dan migration |
| E2E | Menguji alur pengguna |
| Security | Menguji batas akses dan serangan |
| Performance | Menguji CPU, RAM, rendering |
| Recovery | Menguji pemulihan setelah crash |
| Compatibility | Menguji browser dan OS |

## 10.2 Critical Scenarios

- Agent tetap berjalan saat World View ditutup.
- Task tetap tersimpan setelah backend restart.
- Pengguna dapat membatalkan task.
- Subagent tidak dapat mengakses workspace di luar permission.
- Provider timeout tidak membuat task palsu berstatus completed.
- World Simulation tidak mengubah hasil agent.
- Progression reward tidak diberikan dua kali untuk event yang sama.
- Custom pins tetap tersimpan setelah restart.
- Locked biome tidak dapat dimasuki.
- World View tetap dapat dibuka tanpa AI provider.
- Asset yang gagal dimuat tidak membuat aplikasi crash.
- Docker volume tetap menyimpan data setelah container diganti.

## 10.3 Performance Targets

Target awal yang harus divalidasi melalui prototype:

- Smooth rendering pada perangkat kelas bawah.
- Hindari full-world rendering.
- Culling untuk objek di luar viewport.
- Batasi jumlah entity aktif.
- Lazy-load assets.
- Hindari animasi berat yang tidak diperlukan.
- Batasi ukuran texture atlas.
- Pantau memory usage.
- Batasi event yang dikirim ke frontend.
- Hindari rerender UI berlebihan.

Jangan menetapkan angka FPS atau RAM final sebelum melakukan benchmark pada perangkat target.

---

# 11. DEVELOPMENT ROADMAP

Roadmap ini merupakan urutan implementasi yang direkomendasikan. Seluruh 111 Agent Features dan 42 World Features tetap berada dalam master scope.

## Phase 0 — Specification

- Finalisasi seluruh dokumen.
- Feature inventory.
- Architecture decisions.
- Asset manifest.
- Security requirements.
- Acceptance criteria.

**Exit criteria:** Tidak ada fitur utama tanpa definisi dan kriteria selesai.

## Phase 1 — Technical Foundation

- Rust backend.
- Svelte frontend.
- PixiJS initialization.
- SQLite.
- API gateway.
- WebSocket.
- Configuration.
- Logging.
- Local installation.

**Exit criteria:** Aplikasi dapat dijalankan secara lokal dan menampilkan World View.

## Phase 2 — Agent Core

- Provider adapters.
- Agent runtime.
- Tool registry.
- Tool calling.
- Session management.
- Context management.
- Basic memory.
- Execution state.
- Task persistence.

**Exit criteria:** Agent dapat menerima, menjalankan, dan menyelesaikan task dengan hasil yang dapat diverifikasi.

## Phase 3 — World Foundation

- World coordinates.
- Camera.
- Tile rendering.
- Collision.
- Player movement.
- Basic biome.
- Basic NPC.
- Asset loading.
- World state persistence.

**Exit criteria:** World dapat dijelajahi dan state penting tersimpan.

## Phase 4 — Agent-World Integration

- Agent representation.
- Worker representation.
- Task event mapping.
- Activity visualization.
- Task status indicators.
- Artifact representation.

**Exit criteria:** Aktivitas agent tercermin di World View tanpa mengubah sumber kebenaran task.

## Phase 5 — Agent Platform Expansion

- Memory improvements.
- Skills.
- Subagents.
- Automation.
- Workflows.
- Browser.
- MCP.
- Communication channels.
- Multimodal.
- Security expansion.

**Exit criteria:** Fitur sesuai spesifikasi dan acceptance criteria masing-masing.

## Phase 6 — World Expansion

- Eight biomes.
- Village and town.
- Caves and dungeons.
- Resources.
- Farming.
- Crafting.
- Mining.
- Inventory.
- Combat.
- Weather.
- Day-night cycle.
- Quest.
- Progression.

**Exit criteria:** Seluruh sistem World Feature yang ditargetkan telah terintegrasi.

## Phase 7 — Control Dashboard

- Agent management.
- Provider management.
- Tool management.
- Skill management.
- Permissions.
- Automation.
- Logs.
- Cost tracking.
- Workspace.
- Artifacts.

**Exit criteria:** Pengguna dapat mengoperasikan seluruh fitur agent tanpa bergantung pada World View.

## Phase 8 — Deployment & Release

- Docker Compose.
- Persistent volumes.
- Backup and restore.
- Migration.
- Update mechanism.
- Security testing.
- Performance testing.
- Documentation.
- Release packaging.

**Exit criteria:** Local dan self-hosted cloud dapat dipasang, diperbarui, serta dipulihkan.

---

# 12. DEPLOYMENT & DISTRIBUTION

## 12.1 Deployment Modes

### Local

- Backend berjalan di perangkat pengguna.
- Frontend dibuka melalui browser.
- Database tersimpan lokal.
- Workspace berada di lokasi yang dikonfigurasi pengguna.
- Tidak membutuhkan VPS.

### Self-hosted Cloud

- Backend berjalan di VPS.
- Docker Compose menjadi metode deployment.
- SQLite dan workspace menggunakan persistent volume.
- Reverse proxy menyediakan HTTPS.
- Authentication wajib diaktifkan.
- Backup harus tersedia.

## 12.2 Docker Services

Untuk MVP, hindari terlalu banyak container.

Komponen minimum:

- Craftoria application.
- Reverse proxy jika dibutuhkan.

Database dan workspace dapat menggunakan persistent volumes tanpa harus dibuat menjadi service terpisah.

## 12.3 Backup Policy

Backup mencakup:

- Database.
- Workspace.
- Artifacts.
- Configuration.
- User-managed skills.
- Important application metadata.

Secrets harus diperlakukan terpisah dan tidak boleh masuk backup dalam bentuk plaintext tanpa perlindungan.

## 12.4 Deployment Requirements

- Health checks.
- Persistent storage.
- Environment configuration.
- Migration process.
- Versioning.
- Rollback strategy.
- Backup verification.
- Restore testing.
- Secure remote access.

Kubernetes bukan kebutuhan MVP.

---

# 13. DOCUMENTATION & CONTRIBUTION

## 13.1 Documentation Structure

```text
docs/
├── product/
│   ├── vision.md
│   ├── scope.md
│   └── principles.md
│
├── architecture/
│   ├── system-architecture.md
│   ├── event-flow.md
│   ├── data-architecture.md
│   └── architecture-decisions/
│
├── features/
│   ├── agent/
│   ├── world/
│   └── progression/
│
├── design/
│   ├── ui-ux.md
│   ├── game-design.md
│   └── asset-production.md
│
├── security/
│   ├── security-architecture.md
│   └── threat-model.md
│
├── testing/
│   ├── testing-strategy.md
│   └── acceptance-tests.md
│
├── deployment/
│   ├── local-installation.md
│   ├── docker-deployment.md
│   └── backup-restore.md
│
├── api/
├── development/
└── contribution/
```

## 13.2 Required Developer Documentation

- Getting started.
- Development setup.
- Architecture overview.
- Module boundaries.
- API reference.
- Configuration reference.
- Database migrations.
- Testing guide.
- Asset contribution guide.
- Plugin development.
- Provider integration.
- Security reporting.
- Release process.

## 13.3 Contribution Rules

Setiap kontribusi harus:

- Memiliki tujuan yang jelas.
- Memiliki test.
- Mematuhi architecture boundaries.
- Mematuhi security policy.
- Memiliki dokumentasi jika mengubah behavior.
- Memiliki asset license evidence jika menambahkan asset.
- Tidak merusak fitur yang sudah tersedia.

---

# 14. FINAL IMPLEMENTATION RULES

1. Jangan menghapus atau mengurangi master inventory 111 Agent Features.
2. Jangan menghapus atau mengurangi master inventory 42 World Features.
3. Jangan mengubah Craftoria menjadi game yang menjadikan agent sebagai fitur tambahan.
4. Jangan mengunci kemampuan agent melalui player progression.
5. Jangan membuat World Simulation menjadi sumber kebenaran task.
6. Jangan membuat survival menghambat agent execution.
7. Jangan mengimplementasikan fitur hanya sebagai UI mockup.
8. Jangan memasukkan asset tanpa memeriksa lisensi.
9. Jangan membuat microservices sebelum kebutuhan terbukti.
10. Jangan menambahkan dependency berat tanpa alasan teknis.
11. Jangan mengorbankan performa untuk animasi dekoratif.
12. Jangan menandai fitur selesai sebelum acceptance criteria terpenuhi.
13. Semua perubahan arsitektur penting harus dicatat sebagai Architecture Decision Record.
14. Semua task development harus memiliki scope, dependency, test, dan definition of done.

---

# 15. OPEN DECISIONS

Hal berikut masih perlu dikonfirmasi melalui prototype atau keputusan produk:

- Ukuran tile final: 16×16 atau 32×32.
- Final pixel palette dan visual identity.
- Final sprite resolution dan animation frame standard.
- Final biome level balancing.
- Final world map scale dan generation parameters.
- NPC behavior complexity.
- World persistence strategy.
- Final license untuk Craftoria.
- Plugin trust and distribution policy.
- Model/provider configuration UX.
- Final performance budgets.
- Update and migration compatibility policy.

Keputusan yang belum final tidak boleh dianggap sebagai spesifikasi terkunci.

---

**END OF IMPLEMENTATION REFERENCE**

Dokumen ini menjadi acuan lanjutan dari Product Vision, 111 Agent Features, 42 World Features, dan keputusan Craftoria sebelumnya. Dokumen ini bukan pengganti detail spesifikasi per fitur, schema SQL final, wireframe, atau asset manifest lengkap. Semua itu diturunkan dari acuan ini sebelum implementasi masing-masing dimulai.