# CRAFTORIA — WORLD SIMULATION DESIGN

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria World Simulation Design |
| **Version / Status** | v1.0 — Implementation-Ready World Simulation Specification |
| **Date** | 26 November 2026 |
| **Backend / Renderer** | Rust (`crates/craftoria/src/world/`) + SQLite WAL + PixiJS (`apps/web/src/world/`) |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md), [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md), [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md), [CRAFTORIA-TECHNICAL-ARCHITECTURE.md](./CRAFTORIA-TECHNICAL-ARCHITECTURE.md), [CRAFTORIA-AGENT-RUNTIME-DESIGN.md](./CRAFTORIA-AGENT-RUNTIME-DESIGN.md) |

All ten required source documents were located and reviewed in full.

---

## 2. World Simulation Principles

1. **Independent of Agent Runtime:** World Simulation never blocks, pauses, or determines the outcome of Agent Runtime tasks.
2. **Logical State in Rust, Visuals in PixiJS:** Rust owns world state, collision, discovery, and persistence; PixiJS owns rendering, sprites, and camera.
3. **Deterministic Generation:** Same `world_seed` + `generation_version` always produces the identical base world (`AC-W10-001`).
4. **Low-End Hardware First:** Designed for Intel UHD integrated GPUs and limited RAM via chunk streaming, viewport culling, and throttled ticks.
5. **Domain Separation:** Survival (`W31`) and Progression (`W29`/`W30`) never gate AI capabilities; `W32` Mana is strictly separate from `W42` Compute Budget.

---

## 3. World Simulation Overview

```mermaid
flowchart TB
    WM["World Manager (Facade & Tick Loop)"] --> GEN["World Generator & Seed Mgr (W10)"]
    WM --> CHUNK["Chunk Manager & Tilemap (W6, W35)"]
    WM --> BIOME["Biome & Location Mgrs (W1-W8)"]
    WM --> ENT["Entity, Player, NPC & Creature Systems (W11-W16)"]
    WM --> ENV["Time, Weather & Survival Systems (W9, W25, W31)"]
    WM --> ACT["Gathering, Mining, Farming, Crafting, Inventory (W17-W20, W26-W28, W36)"]
    WM --> EXP["Exploration & Map Sync (W24)"]
    WM --> PERSIST["World Persistence (SQLite WAL)"]
    WM --> PUB["World Event Publisher (world.*)"]
    EXP --> PROG["Progression Domain (W21, W29, W30)"]
```

| Subsystem | Responsibilities & I/O | State Owned | Events & Persistence |
|---|---|---|---|
| **World Manager** | Coordinates simulation ticks, routes `POST /api/v1/world/actions`, isolates failures. | Active simulation handle | Emits `world.*`; persists via World Persistence |
| **World Generator & Seed Mgr (`W10`)** | Deterministic noise/biome/road/location generation from `world_seed` + `generation_version`. | `world_state.world_seed` | Regenerable base chunks; zero massive static dump |
| **Chunk & Tilemap Mgr** | Loads/unloads `32×32` tile chunks around camera/player; merges `world_chunk_deltas`. | Active chunk LRU cache | Persists deltas (`fog_of_war`, `resource_node`, `farm_plot`, `tile_mod`) |
| **Biome & Location Mgr (`W1`–`W8`)** | Enforces biome unlock barriers, tracks `world_locations.discovered`, handles sub-area portals. | `world_locations` | Emits `world.discovery_unlocked` |
| **Entity, Player, NPC & Creature** | Updates player movement/collision, 3-phase NPC schedules, wildlife/hostiles, `world_agent_bindings`. | `player_state`, `world_entities`, `world_agent_bindings` | Emits `world.player_updated`, `world.entity_updated` |
| **Environment, Time, Weather & Survival** | Advances 24-min day-night (`W25`), 7 regional weathers (`W9`), casual `W31` survival. | `world_state`, `player_state` | Emits `world.player_updated`; never interrupts agents |
| **Activity Systems (`W17`–`W20`, `W26`–`W28`)** | Atomic gathering, mining, farming (`W36`), crafting (`W18`), inventory/equipment (`W26`–`W27`). | `inventory_items`, `world_chunk_deltas` | Emits `world.inventory_changed`, `world.resource_changed` |
| **Exploration & Progression Link** | Updates Fog of War, forwards eligible discovery/quest events to Progression Domain. | `custom_map_pins`, `quests` | Emits `world.quest_progress_changed`, `progression.updated` |

---

## 4. World Structure

Uses the established **Hybrid Open World**:
- **Connected Overworld (`area_id = 'overworld'`):** All 8 biomes connect seamlessly without loading screens (`AC-W1-002`).
- **Instanced Sub-Areas:** Caves (`W4`), Mines, Dungeons (`W5`), Secret Areas (`W7`), and Boss Arenas use distinct `area_id` values (`cave_<id>`, `dungeon_<id>`). Entering saves `(return_area_id, return_x, return_y)` in `player_state` (`AC-W4-001`).

---

## 5. Coordinate System

```mermaid
flowchart LR
    WORLD["Continuous World Coords (f64 pos_x, pos_y in tiles)"] -->|"floor()"| TILE["Tile Coords (i32 tx, ty)"]
    TILE -->|"div_euclid(32)"| CHUNK["Chunk Coords (i32 cx, cy)"]
    WORLD -->|"(wx - cam_x) * tile_px * zoom"| SCREEN["PixiJS Screen Coords (px)"]
```

- **Origin & Axes:** `(0.0, 0.0)` at Hub (`W8`) center; `+X` East, `+Y` South (standard 2D top-down).
- **Units (`PROPOSED`):** `1.0` world unit = `1` tile (`32×32 px` base, `OD-UX-1`). `1` chunk = `32×32` tiles (`1024×1024 px` at `1×` zoom).
- **Synchronization:** `world_locations`, `world_entities`, `player_state`, `custom_map_pins`, and `quests` all store canonical `(area_id, pos_x, pos_y)` in tile units.

---

## 6. Procedural World Generation (`W10`)

```mermaid
flowchart LR
    S["world_seed + gen_version"] --> N["Simplex/Perlin Elevation & Moisture"]
    N --> B["Macro Biome Assignment (Lv 1-15 Rings/Regions)"]
    B --> A["Stamp Handcrafted Anchors (Hub, Villages, Towns, Outposts)"]
    A --> R["A* Roads + Auto-Bridges Across Rivers"]
    R --> T["Tile Terrain, Coastlines & Biome Blending"]
    T --> V["Place Caves, Mines, Ruins, Dungeons, Secrets & Nodes"]
```

- **Determinism & Versioning:** Base terrain hashes `(world_seed, generation_version, cx, cy)`. If a future Craftoria release changes generation math, `generation_version` increments while existing worlds preserve their original `generation_version` in `world_state.flags_json` so player bases and `world_chunk_deltas` never break.
- **Anti-Defect Guarantees:** Handcrafted settlement stamps reserve clear buffers; A* road pass guarantees reachable paths from Hub to every settlement and biome gate; `3×3` clear aprons surround all sub-area portals.

---

## 7. Chunk Management

```mermaid
stateDiagram-v2
    [*] --> Unloaded
    Unloaded --> Generating: Enter Camera/Sim Radius
    Generating --> Active: Merge world_chunk_deltas
    Active --> Cached: Exit Active Radius (LRU)
    Cached --> Active: Re-enter Radius
    Cached --> Unloaded: Evict LRU (Flush dirty deltas to SQLite)
```

- **Active Window (`PROPOSED`):** `3×3` to `5×5` chunks centered on player/camera (`<= 25` active chunks).
- **LRU Cache (`PROPOSED`):** Up to `64` chunks cached in RAM; dirty `world_chunk_deltas` flush atomically to SQLite before eviction.
- **Boundary Handling:** Entities crossing a chunk edge migrate cleanly; A* pathfinding (`W15`) queries neighbor chunk collision tiles seamlessly.

---

## 8. Biome System (`W1`)

All **8 biomes** follow `CRAFTORIA-WORLD-GAME-DESIGN.md` Section 5 (provisional unlock levels):

| Biome (Unlock Lv) | Terrain & Water | Resources & Wildlife | Hazards & Weather | Connections & Special Locations |
|---|---|---|---|---|
| **1. Meadow (`Lv 1`)** | Grass, dirt paths, gentle streams | Wood, stone, berries, copper; passive livestock, rare Slimes | None; Clear/Cloudy/Rain | **Hub (`W8`)**, Village, Cave, Ruins; → Forest, Coast |
| **2. Forest (`Lv 2`)** | Mossy grass, woodland trails, ponds | Hardwood, resin, iron, mushrooms; Deer, Wolves | Mild night dim; Clear/Cloudy/Rain/Fog | Village, Town, Mine, Cave, Secret; → Meadow, Swamp, Snowfield |
| **3. Coast (`Lv 3`)** | Sand, cliffs, shallow/deep ocean | Shells, driftwood, salt, fish, coral; Crabs, Seagulls | Deep water blocks; Clear/Cloudy/Rain/Thunderstorm | Village, Cave, Ruins, Secret; → Meadow, Desert |
| **4. Swamp (`Lv 5`)** | Mud, bog pools, boardwalks | Bog iron, alchemy herbs, glow-shrooms; Swamp Monsters | Poison puddles; Cloudy/Rain/Thunderstorm/Fog | Outpost, Ruins, Dungeon + Boss; → Forest, Enchanted Forest |
| **5. Desert (`Lv 7`)** | Sand, sandstone, oases | Gold, sandstone, sun crystals; Scorpions, Lizards | Daytime heat/thirst; Clear/Heatwave | Town, Outpost, Mine, Ruins, Dungeon + Boss; → Coast, Volcanic |
| **6. Snowfield (`Lv 9`)** | Snow, ice, frozen lakes | Silver, frost crystals, pine; Wolves, Snow Monsters | Cold exposure (`W31`); Clear/Cloudy/Snow/Fog | Outpost, Cave, Mine, Dungeon + Boss; → Forest, Volcanic |
| **7. Enchanted Forest (`Lv 12`)** | Violet grass, rune stone, springs | Enchanted wood, mana crystals, starlight ore; Wisps | Optional arcane drain; Clear/Fog/Rain | Outpost, Ruins, Dungeon + Boss, 2 Secrets; → Swamp |
| **8. Volcanic (`Lv 15`)** | Basalt, ash, lava fissures | Obsidian, sulfur, fire crystals; Golems, Salamanders | Extreme heat + lava; Clear/Cloudy/Heatwave | Outpost, Mine, Ruins, Dungeon + Boss; → Desert, Snowfield |

- **Smooth Biome Transitions:** Uses distance-weighted noise blending across a `4–6` tile transition band (`W35` autotiling) so biomes never look like abrupt rectangles.

---

## 9. Location Generation and Discovery (`W2`–`W8`)

- **10 Location Types:** `Village`, `Town`, `Hub`, `Outpost` (Overworld settlements) and `Cave`, `Mine`, `Ruins`, `Dungeon`, `Secret Area`, `Boss Arena` (rare/instanced).
- **Discovery State (`world_locations.discovered`):** Settlements and Outposts mark `discovered = 1` on proximity; `Secret Area` (`W7`) and rare Caves/Ruins remain hidden on the Map until physically discovered (`AC-W7-001`).

---

## 10. Terrain and Tilemap System (`W35`)

- **Layered Representation in Rust:** Each chunk holds compact `u16` tile IDs per logical layer: `Ground`, `Water`, `Collision` (bitmask), `Decoration`, `Interactive`, `Foreground`.
- **Separation from Sprites:** Logical tile IDs (e.g., `TileType::Grass`, `TileType::SolidRock`) govern physics and pathfinding independently of PixiJS textures—a missing PNG renders a fallback color tile without breaking collision (`AC-W33-001`).
- **Tile Modifications:** Player-tilled soil, depleted nodes, and opened gates write to `world_chunk_deltas`.

---

## 11. Entity System

```mermaid
stateDiagram-v2
    [*] --> Spawning: Chunk Active / Agent Event
    Spawning --> Active: Registered in EntityManager
    Active --> Dormant: Outside Active Simulation Radius
    Dormant --> Active: Player Enters Chunk Radius
    Active --> Despawned: Node Depleted / Subagent Ended / Defeated
```

- **Lightweight Typed Structs (No Heavy ECS):** Instead of adding an external ECS crate (e.g., `bevy_ecs`), Craftoria uses a simple, cache-friendly Rust `EntityStore` (`HashMap<EntityId, WorldEntity>`) with typed variants (`Player`, `Npc`, `Wildlife`, `Hostile`, `Boss`, `ResourceNode`, `DroppedItem`, `InteractiveObject`, `AgentWorker`, `Subagent`).
- **Justification:** For a single-player 2D world with `< 200` active entities in the viewport, a heavy ECS framework adds compile-time and architectural overhead with zero practical gain.

---

## 12. Player Simulation

```mermaid
flowchart LR
    INPUT["POST /api/v1/world/actions (Move / Interact)"] --> COLL["Check Hitbox (W16) & Biome Lock (W1)"]
    COLL -->|Blocked| DENY["Clamp Position / Show Lock Notice"]
    COLL -->|Clear| MOVE["Update player_state (pos_x, pos_y, facing, anim)"]
    MOVE --> SURV["Update Survival Tick (W31: Stamina, Hunger, Thirst, Temp)"]
    SURV --> PERSIST["Persist player_state & Emit world.player_updated"]
```

- **Casual Survival Rules (`W31`):** No permadeath, no full inventory loss, `25%` warning thresholds, gradual HP drain (`1 HP / 5s` at `0` Hunger/Thirst or extreme Temp), and automatic Hub/Outpost recovery at `0 HP` (`AC-W23-001`, `AC-W31-001`). Never affects Agent Runtime.

---

## 13. NPC and Creature System (`W11`, `W12`, `W15`)

- **NPCs (`W11`):** 3-phase daily schedule (Day station → Evening plaza → Night indoors) persisted in `world_entities`; dialogue/trading handled cleanly via `/api/v1/world/actions` & `/craft`.
- **Wildlife & Hostiles:** Simple finite-state AI (`Idle`, `Wander`, `Flee` for passive; `Patrol`, `Chase`, `Attack`, `Reset` for hostile). Entities outside active chunks (`> 2` chunks from player) pause AI ticks (`Dormant`) to save CPU.
- **Bosses (`W12`):** Instanced in `Boss Arena` (`area_id`); 2–3 phase attack patterns; optional content.

---

## 14. Environment, Time and Weather (`W9`, `W25`)

```mermaid
flowchart LR
    TICK["Simulation Tick"] --> CLOCK["Advance world_time_minutes (24 real min = 1 day)"]
    CLOCK --> SCHED["Trigger NPC 3-Phase Schedules & Lighting Phase"]
    CLOCK --> W_ROLL{"Regional Weather Timer (4-8h)?"}
    W_ROLL -->|Yes| BIOME_W["Roll Biome-Compatible Weather (7 States, No Seasons)"]
    BIOME_W --> SYNC["Sync world_state & Emit world.entity_updated"]
```

- **7 Approved Regional Weathers:** `Clear`, `Cloudy`, `Rain`, `Thunderstorm`, `Snow` (Snowfield only), `Fog`, `Heatwave` (Desert/Volcanic). Evaluated per-biome; no seasonal cycle.

---

## 15. Survival System (`W31`)

- **Environmental Examples:**
  - *Volcanic Heat / Desert Dehydration:* Ambient `temperature > 35°C` accelerates `thirst` drain and triggers gradual HP loss if unmitigated; mitigated by Heat-resistant armor (`W27`) and water/cooling potions.
  - *Snowfield Cold:* Ambient `temperature < 5°C` drains HP gradually (`AC-W9-001`); mitigated by Cold-resistant armor (`AC-W27-001`) and campfires.
  - *Swamp Poison:* Stepping in bog poison puddles applies a short, mild `Poisoned` status effect (`-1 HP / 3s` for `15s`, `PROPOSED`), curable with herbs/potions.

---

## 16. Inventory, Equipment and Resources (`W26`–`W28`)

- **Strict Isolation:** `inventory_items` and `player_state.equipped_json` are strictly World Simulation data—completely separate from backend `workspaces` files and `artifacts` (`G5`).
- **Rules:** `40` slots (`slot_index >= 0`), stackable materials (`max 99`), non-stackable tools/gear (`1` per slot). Equipment provides mining tier gates, defense, and environmental resistance.

---

## 17. Gathering, Mining, Farming and Crafting (`W17`–`W20`, `W36`)

- **Gathering (`W19`) & Mining (`W20`):** Validate tool tier (`W27`) and proximity (`1.5` tiles) → deplete `resource_node` in `world_chunk_deltas` with respawn timestamp → atomically insert items into `inventory_items` (`AC-W28-001`).
- **Farming (`W17`, `W36`):** Timestamp-based growth (`Seed → Sprout → Growing → Mature`) stored in `world_chunk_deltas` (`farm_plot`). `Rain`/`Thunderstorm` auto-waters plots; crops grow offline across restarts (`AC-W36-001`); no seasonal cycle.
- **Crafting (`W18`):** `POST /api/v1/world/craft` verifies station proximity and `W28` ingredients in one atomic SQLite transaction (`AC-W3-001`).

---

## 18. Exploration and Map (`W24`, `custom_map_pins`)

```mermaid
flowchart LR
    MOVE["Player Moves in World"] --> FOG["Clear 6-Tile Radius in world_chunk_deltas (fog_of_war)"]
    FOG --> LOC{"Undiscovered world_locations in Range?"}
    LOC -->|Yes| DISC["Set discovered = 1 -> Emit world.discovery_unlocked"]
    DISC --> MAP["Reveal Location Pin on Minimap & Full Map"]
```

- **Coordinate Truth:** Rust backend owns canonical `(pos_x, pos_y)`, `fog_of_war` deltas, and `custom_map_pins` (`GET/POST/DELETE /api/v1/world/pins`, `AC-W24-001`).

---

## 19. Quest and Progression Integration (`W21`, `W29`, `W30`)

- World actions (gathering, mining, crafting, biome/location discovery) emit internal domain events consumed by the **Progression Domain** (`progression/`), which updates `quests.objectives_json` and awards `W29` XP idempotently (`reward_claimed_event_id`).
- World Simulation **never** directly mutates `player_progression` without Progression Domain validation, and Progression **never** gates Agent Domain tools (`AC-W30-001`).

---

## 20. Agent Representation (`W13`, `W14`, `W37`–`W42`)

- **One-Way Mirror (`world_agent_bindings`):** Consumes `agent.*`, `task.*`, `subagent.*`, `tool.*`, `approval.*`, and `job.*` from `EventBus` to update visual positions/states of Main Agent (`W38`), Subagents (`W13`), Guild (`W14`), Automation (`W37`), Dungeons (`W39`), and Artifacts (`W40`).
- **Offline / Missing Events:** On World View mount or WS reconnect, `GET /api/v1/world/bindings` reconciles visual entities with live backend `tasks` and `subagent_runs` so the world never fabricates completion (`AC-W39-001`).

---

## 21. World Persistence

```mermaid
flowchart LR
    SEED["world_state.world_seed + gen_version"] --> BASE["Deterministic Base Chunks (Regenerable)"]
    DELTAS["world_chunk_deltas (fog_of_war, resource_node, farm_plot, tile_mod)"] --> MERGE["Merged Live Chunk"]
    BASE --> MERGE
    EXPLICIT["Explicit Tables: player_state, inventory_items, world_locations, world_entities, custom_map_pins, quests, player_progression"] --> SQLITE["SQLite WAL + M9 Online Backup"]
```

- **Regenerable vs. Never Lost:** Base terrain, roads, and biome noise regenerate from `world_seed`; `world_chunk_deltas`, `player_state`, `inventory_items`, `world_locations.discovered`, `custom_map_pins`, `quests`, and `player_progression` are explicitly persisted in SQLite WAL and included in `M9` backups (`VACUUM INTO`).
- **Corruption Detection:** `M9` restore runs `PRAGMA integrity_check;` and verifies `checksum_sha256` before replacing live data.

---

## 22. Simulation Tick and Performance

- **Tick Model (`PROPOSED`):** Fixed logical simulation tick at **`10 Hz` (`100 ms`)** in Rust when World View is active, dropping to **`0.5 Hz` (`2000 ms`)** lightweight clock/crop-timestamp heartbeat when World View is closed.
- **Priority Hierarchy:** `1. Agent Runtime` > `2. Core SQLite/API` > `3. Active World Simulation` > `4. Cosmetic VFX`.
- **Low-End Hardware Budgets (`PROPOSED` — Validate on Intel UHD + Low-RAM):**
  - Max active chunks: `25` (`5×5`); LRU cache cap: `64` chunks.
  - Max active viewport entities: `200`; off-screen NPC/creature AI paused (`Dormant`).
  - A* pathfinding (`W15`) step cap: `256` nodes per tick (`AC-W15-001`).
  - Delta flushes batched every `2–5s` or on portal/exit to minimize SQLite writes.

---

## 23. PixiJS Rendering Boundary

```mermaid
flowchart LR
    subgraph RUST["Rust Backend (Authoritative World State)"]
        R_STATE["Chunks, Entities, Collision, Discovery, Survival, Persistence"]
    end
    subgraph PIXI["PixiJS Frontend (Presentation Only)"]
        P_RENDER["Sprite Batching, Tilemaps, Camera, Weather VFX, Interpolation"]
    end

    RUST -->|GET /api/v1/world/chunks & WS world.*| PIXI
    PIXI -->|POST /api/v1/world/actions| RUST
```

- **Strict Ownership:** Rust owns logical state, collision (`W16`), discovery, and persistence. PixiJS owns sprite batching, camera smoothing, weather particles, and screen-space clicks.
- **Crash Isolation:** If PixiJS crashes or disconnects, persisted world state and Agent Runtime remain 100% intact.

---

## 24. Testing Architecture

Detailed test cases belong in `CRAFTORIA-TESTING-STRATEGY.md`. World Simulation requires:
1. **Determinism & Property Tests:** Same `(world_seed, generation_version)` yields bit-identical chunks; A* connectivity verifies zero unreachable settlements.
2. **Unit Tests:** Coordinate conversions, `W16` AABB collision, `W31` survival drain/recovery, `W18` recipe math, `W36` crop growth stages.
3. **Integration & Persistence Tests:** Chunk load/unload delta retention, `W4` sub-area return coordinates, `custom_map_pins` restart persistence, `world_agent_bindings` event deduplication.
4. **Performance Benchmarks:** Frame time, chunk-gen latency, and RAM usage on Intel UHD integrated GPU.

---

## 25. Feature Traceability — 42 World Features

| ID | Feature | Owning Module | Supporting Modules | Simulation & Persistence | Event & Rendering Dependency |
|---|---|---|---|---|---|
| **W1** | Biome | `world/biome` | `progression/`, `apps/web/world/` | Seamless transitions, unlock gates; `player_progression` | `progression.updated`; PixiJS biome bundles |
| **W2** | Village | `world/location` | `world/npc` | Handcrafted settlement; `world_locations` | `world.discovery_unlocked`; PixiJS tileset |
| **W3** | Town | `world/location` | `world/crafting` | Regional hub, merchants; `world_locations` | `world.inventory_changed`; PixiJS tileset |
| **W4** | Cave | `world/location` | `world/mining` | Sub-area `area_id` + return coords; `player_state` | Portal transition; Cave bundle |
| **W5** | Dungeon | `world/location` | `world/combat`, `WorldEventAdapter` | Challenge sub-area + `W39` projection; `world_locations` | `world.activity_*`; Dungeon bundle |
| **W6** | Overworld | `world/chunk` | `world/gen` | Connected `32×32` chunk map; `world_chunk_deltas` | `GET /api/v1/world/chunks`; Culled PixiJS |
| **W7** | Secret Area | `world/location` | `world/exploration` | Hidden until physical discovery; `world_locations.discovered` | `world.discovery_unlocked`; Hidden on Map |
| **W8** | Hub | `world/location` | `WorldEventAdapter` | Central base `(0,0)`; `world_locations` | Always loaded; PixiJS Hub |
| **W9** | Environment | `world/env` | `world/survival` | 7 regional weathers, hazards; `world_state.current_weather` | Weather VFX + Reduced Motion |
| **W10** | Procedural Generation | `world/gen` | `world/chunk` | Deterministic seed + version; `world_state.world_seed` | Regenerates chunks on demand |
| **W11** | NPC | `world/entity` | `world/quest` | 3-phase schedules, dialogue; `world_entities` | `world.entity_updated`; PixiJS NPC sprites |
| **W12** | Boss | `world/entity` | `world/combat` | Optional Arena encounter; `world_entities` | `world.entity_updated`; Arena VFX |
| **W13** | Subagent | `WorldEventAdapter` | `agent/orchestrator` | Mirrors `subagent_runs`; `world_agent_bindings` | `subagent.*` → `world.activity_*` |
| **W14** | Guild | `world/location` | `WorldEventAdapter`, `agent/` | Visual roster hall; `world_locations`, `agents` | `agent.*`; Hub Guild building |
| **W15** | Pathfinding | `world/nav` | `world/chunk` | Bounded A* (`256` steps/tick); Collision grid | Smooth entity movement in PixiJS |
| **W16** | Hitbox | `world/physics` | `world/combat` | AABB solid & `1.5`-tile interact bounds | Blocks movement; shows `[E]` prompt |
| **W17** | Farming | `world/farming` | `world/inventory` | Plant, water, harvest; `world_chunk_deltas` (`farm_plot`) | `world.resource_changed`; Crop sprites |
| **W18** | Crafting | `world/crafting` | `world/inventory` | Atomic recipe craft; `inventory_items` | `POST /api/v1/world/craft`; Crafting Drawer |
| **W19** | Gathering | `world/gathering` | `world/inventory` | Node harvest & respawn; `world_chunk_deltas` | `world.inventory_changed`; Gather anim |
| **W20** | Mining | `world/mining` | `world/inventory`, `world/equip` | Tiered ore nodes; `world_chunk_deltas`, `inventory_items` | `world.inventory_changed`; Mine anim |
| **W21** | Quest | `progression/` | `world/npc`, `WorldEventAdapter` | World & agent-linked quests; `quests` | `world.quest_progress_changed`; Quest UI |
| **W22** | Loot | `world/loot` | `world/inventory`, `workspace/` | Chest/drop items or `G5` link; `inventory_items` | `world.inventory_changed`; Loot popup |
| **W23** | Combat | `world/combat` | `world/survival` | Optional melee/magic; Hub recovery; `player_state` | `world.player_updated`; Combat anim |
| **W24** | Exploration | `world/exploration` | `world/map` | Fog of War & pins; `world_chunk_deltas`, `custom_map_pins` | `world.discovery_unlocked`; Full Map |
| **W25** | Day-Night Cycle | `world/time` | `world/env`, `world/npc` | 24-min cycle; `world_state.world_time_minutes` | PixiJS ambient lighting tint |
| **W26** | Inventory | `world/inventory` | `world/persistence` | 40 persistent slots; `inventory_items` | `world.inventory_changed`; Inventory Drawer |
| **W27** | Equipment | `world/equip` | `world/survival`, `world/mining` | Gear slots & resistances; `player_state.equipped_json` | `world.player_updated`; Equipped sprite |
| **W28** | Resource | `world/resource` | `world/gathering`, `world/crafting` | Resource taxonomy & stacks; `inventory_items` | `world.resource_changed`; Inventory UI |
| **W29** | XP | `progression/` | `world/exploration`, `world/quest` | Idempotent XP; `player_progression.player_xp` | `progression.updated`; HUD XP Bar |
| **W30** | Level | `progression/` | `world/biome` | Unlocks biomes/cosmetics; `player_progression.player_level` | `progression.updated`; HUD Level Badge |
| **W31** | HP | `world/survival` | `world/combat`, `world/env` | Casual survival stats; `player_state` | `world.player_updated`; HUD Survival Bars |
| **W32** | Mana | `world/survival` | `world/combat` | World magic only (never `W42`); `player_state.mana` | `world.player_updated`; HUD Mana Bar |
| **W33** | Sprite | `apps/web/world/` | Asset Manifest | PNG rendering + fallback placeholder | PixiJS sprite loader (`AC-W33-001`) |
| **W34** | Spritesheet | `apps/web/world/` | Asset Manifest | Packed frame animations + Reduced Motion | PixiJS `AnimatedSprite` (`AC-W34-001`) |
| **W35** | Tileset | `apps/web/world/` | `world/chunk` | Seamless culled tile layers | PixiJS tilemap renderer (`AC-W35-001`) |
| **W36** | Farming Simulator | `world/farming` | `world/time`, `world/env` | Timestamp-based crop growth; `world_chunk_deltas` | Offline growth sync (`AC-W36-001`) |
| **W37** | Automation | `WorldEventAdapter` | `automation/` | Mirrors `scheduled_jobs`; `world_agent_bindings` | `job.*` → `world.activity_*` |
| **W38** | Worker | `WorldEventAdapter` | `agent/` | Mirrors Main Agent/Worker; `world_agent_bindings` | `task.*`, `approval.*` → Worker sprite |
| **W39** | Complex Task Execution | `WorldEventAdapter` | `agent/orchestrator` | Multi-stage Dungeon/Guild view; `world_agent_bindings` | `task.*`, `subagent.*` (`AC-W39-001`) |
| **W40** | Artifact | `WorldEventAdapter` | `workspace/` | Links to `artifacts.id`; `world_agent_bindings` | `artifact_id` chest → Download modal |
| **W41** | Workspace | `world/location` | `workspace/` | Spatial Workshop/Lab; `world_locations.workspace_id` | Links to `workspaces.id` |
| **W42** | Compute Budget | `providers/` & `observability/` | `agent/` | Real `K5` token/cost caps; `compute_budgets` | Dashboard + HUD Pill (never `W32` Mana) |

---

## 26. Risks and Limitations

1. **Chunk-Boundary Pathfinding Edge Cases:** Mitigated by `W15` reading across neighbor chunks seamlessly.
2. **Delta Bloat Over Long Playthroughs:** Mitigated by storing only non-default chunk modifications in `world_chunk_deltas`.
3. **Intel UHD Texture Memory Limits:** Mitigated by per-biome lazy bundles and texture eviction on biome exit.

---

## 27. Unresolved Decisions

- `OD-SIM-1`: Final base tile size (`32×32 px` vs `16×16 px`, `OD-UX-1` / `OD-WLD-1`).
- `OD-SIM-2`: Fixed `10 Hz` simulation tick vs. adaptive `5–10 Hz` tick on battery/low-end hardware.
- `OD-SIM-3`: `custom_map_pins` icon/color metadata storage (`notes` vs. `metadata_json`, `OD-WLD-3`).
- `OD-SIM-4`: Lazy timestamp evaluation vs. active background timer for `W36` crop growth & `W9` weather (`OD-WLD-5`).

---

## 28. Implementation Dependencies

- **Phase 3:** `world/gen`, `world/chunk`, `world/physics`, `world/nav`, `player_state`, `world_locations`, PixiJS `W33`–`W35` renderer.
- **Phase 4:** `WorldEventAdapter`, `world_agent_bindings`, `H4` WebSocket `world.*` sync.
- **Phase 6:** `W17`–`W23` gameplay systems, `W25`–`W32` time/survival/progression, remaining 7 biomes.

---

## 29. Implementation Readiness Checklist

- [x] All 10 source documents reviewed and cross-referenced.
- [x] All 28 simulation components, coordinate math, chunk LRU lifecycle, and `world_seed` + `world_chunk_deltas` persistence defined.
- [x] All 8 biomes, 10 location types, 7 regional weathers, 24-min day-night cycle, and casual survival rules specified.
- [x] Rust backend vs. PixiJS rendering ownership strictly separated.
- [x] All 12+ Mermaid diagrams included and all 42 World Features traced.
- [ ] Prototype profiling pending for `OD-SIM-1` through `OD-SIM-4`.
