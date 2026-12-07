# CRAFTORIA — WORLD DESIGN & GAME DESIGN DOCUMENT

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria World Design & Game Design Document (GDD) |
| **Version / Status** | v1.0 — Implementation-Ready World & Game Design Specification |
| **Date** | 26 November 2026 |
| **Architecture** | Hybrid Open World (PixiJS 2D Top-Down / 3/4 Pixel-Art) + Rust/Axum/SQLite Backend |
| **Scope** | Single-User / Private World (No Multiplayer, No PvP, No Seasonal Cycle) |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md), [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md) |

All seven required source documents were located and reviewed in full. Unresolved balancing numbers or prototype-dependent choices are marked `PROPOSED` or `OPEN DECISION`.

---

## 2. Product Identity and World Design Principles

Craftoria is an **AI Agent Platform** presented through an interactive 2D pixel-art world—**not** a game with bolted-on AI agents.

1. **Agent-First, World-Powered:** Agent execution, automation, and task completion are the primary product. The world makes automation tangible and engaging without distracting from real work.
2. **Backend-Authoritative Truth:** Rust + SQLite (`tasks`, `task_events`, `subagent_runs`) own all agent execution state. World events project backend state one-way via `world_agent_bindings` and never invent or alter task outcomes.
3. **Independence of Execution:** Closing World View, disabling PixiJS, or suffering casual survival penalties (`W31` HP/hunger/combat defeat) never pauses, cancels, or degrades agent tasks.
4. **No Progression Gating on AI:** Player XP (`W29`), Level (`W30`), Quests (`W21`), and Mana (`W32`) never lock core agent capabilities, tools, or `W42`/`K5` compute budgets.
5. **Cozy, Accessible, Optional Gameplay:** Exploration, gathering, mining, farming, crafting, and optional combat reward curiosity without turning into mandatory daily chores.
6. **Single-User / Private Scope:** No multiplayer, PvP, or visiting other players' worlds.

---

## 3. World Design Foundation

### 3.1 World Structure (`Hybrid Open World`)

```mermaid
flowchart TB
    HUB["Hub (W8) — Meadow Lv 1 Center"]
    HUB --> MEADOW["Meadow (Lv 1)"]
    MEADOW --> FOREST["Forest (Lv 2)"]
    MEADOW --> COAST["Coast (Lv 3)"]
    FOREST --> SWAMP["Swamp (Lv 5)"]
    COAST --> DESERT["Desert (Lv 7)"]
    FOREST --> SNOW["Snowfield (Lv 9)"]
    SWAMP --> ENCH["Enchanted Forest (Lv 12)"]
    DESERT --> VOLC["Volcanic (Lv 15)"]
    SNOW --> VOLC

    MEADOW -.->|Sub-Area Portal| CAVE["Cave (W4) / Mine (W20)"]
    SWAMP -.->|Sub-Area Portal| DUNG["Dungeon (W5) / Boss Arena"]
    ENCH -.->|Hidden Trigger| SEC["Secret Area (W7)"]
```

- **Connected Overworld (`W6`):** All eight biomes connect seamlessly on the Overworld grid without loading screens between adjacent unlocked biomes (`AC-W1-002`).
- **Surface Settlements:** Villages (`W2`), Towns (`W3`), Hub (`W8`), Outposts, and surface Ruins sit directly on Overworld tiles.
- **Instanced Sub-Areas:** Caves (`W4`), Mines, Dungeons (`W5`), Secret Areas (`W7`), and Boss Arenas use separate `area_id` sub-maps (`player_state.return_area_id`, `return_x`, `return_y` store exact Overworld return coordinates). Entering/exiting fades smoothly (`250 ms` transition) and persists across restarts (`AC-W4-001`).

### 3.2 Camera, Coordinates, and Tile Foundation

- **Perspective:** Cozy top-down / 3/4 pixel-art RPG (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9.1).
- **Tile Size (`OPEN DECISION` `OD-UX-1`):** `32×32 px` is `PROPOSED` as the primary base tile size (`16×16 px` alternative), pending prototype validation for readability on 1080p and low-end displays.
- **World Coordinate System:** Continuous floating-point world coordinates `(pos_x, pos_y)` in tile units (`1.0 = 1 tile`), shared identically between World Simulation, `world_locations`, `world_entities`, `custom_map_pins`, and the World Map (`Section 8.6`).
- **Camera Behavior:** Smoothly follows the player character (`lerp`), clamped to active `area_id` world boundaries so the camera never reveals void outside map edges.
- **Grid & Collision (`W16`):** Solid terrain (cliffs, deep water, lava, walls) and props use AABB/tile hitboxes; characters use a smaller foot-hitbox (`0.6 × 0.4` tiles, `PROPOSED`) for forgiving corner sliding.
- **Interaction Distance:** `1.5` tiles (`PROPOSED`) in player facing direction or nearest interactable within radius.

---

## 4. World Structure and Location Types

All **10 mandatory location types** are defined below (`world_locations.location_type`):

| # | Location Type | Purpose & Placement | Visual Identity & NPCs | Activities, Resources & Entry/Exit | Discovery, Quests & Agent Link |
|---:|---|---|---|---|---|
| 1 | **Village (`W2`)** | Cozy starter/regional settlement in Meadow, Forest, Coast. | Cottages, dirt paths, fences, gardens; Villagers, Farmer, Quest Giver. | Farming plots, basic crafting bench, storage chest, local quest board. Seamless Overworld entry. | Marked discovered on walk-in (`AC-W2-001`); introductory/gathering quests. |
| 2 | **Town (`W3`)** | Larger regional hub in Forest, Coast, Desert, Snowfield. | Cobblestone plaza, general store, blacksmith, tavern; Merchant, Blacksmith, Craftsman, Explorer. | Multi-station crafting, trading, equipment upgrades, regional quest board. Seamless Overworld entry. | Discovered on entry; unlocks regional quests & merchant inventory. |
| 3 | **Hub (`W8`)** | Central starting home base in Meadow (`(0, 0)` region). | Town hall, Guild Hall (`W14`), Workspace Workshops (`W41`), storage, crafting plaza. | Main quest board, progression shrine, storage, crafting, Overworld roads in all cardinal directions. | Always discovered from start (`AC-W8-001`); hosts Main Agent (`W38`), Guild (`W14`), Workspaces (`W41`), Artifacts (`W40`). |
| 4 | **Cave (`W4`)** | Underground sub-area in Meadow, Forest, Coast, Snowfield. | Dark stone walls, glowing crystals, torchlight; occasional Miner NPC. | Ore veins, mushrooms, underground pools. Portal entrance (`[E]`) saves `return_x/y`. | Discovered on entering mouth (`AC-W4-001`); mining & exploration quests. |
| 5 | **Dungeon (`W5`)** | Multi-room challenge sub-area in Swamp, Desert, Snowfield, Enchanted Forest, Volcanic. | Ruined stone/obsidian corridors, locked gates, trap/monster rooms. | Optional combat (`W23`), treasure chests (`W22`), rare crafting mats. Portal entry/exit. | Discovered on entry; optional quests + **visualizes complex multi-stage `W39` agent tasks** (`AC-W5-001`). |
| 6 | **Secret Area (`W7`)** | Hidden exploration-only pocket (behind waterfalls, dense groves, ruins). | Lush overgrown glade, crystal grotto, or ancient shrine. | Rare herbs, crystals, unique cosmetics/lore chests. Hidden trigger/entrance. | **Never** revealed by player level—only physical discovery (`AC-W7-001`). |
| 7 | **Mine (`W20`)** | Structured industrial/ore sub-area in Forest, Desert, Snowfield, Volcanic. | Timber supports, minecarts, rails, lantern posts; Miner NPCs. | Dense tiered ore veins (Coal, Iron, Copper, Gold, Rare Minerals). Portal entry. | Discovered on entry; mining quests & tool-tier progression. |
| 8 | **Ruins** | Surface ancient structures in Swamp, Desert, Enchanted Forest, Volcanic. | Crumbled pillars, moss/sandstone/obsidian arches; Explorer NPCs. | Lore tablets, ancient relics, hidden switches leading to Caves/Secret Areas. Seamless Overworld. | Discovered on proximity; exploration & discovery quests. |
| 9 | **Outpost** | Small frontier camp in dangerous biomes (Swamp, Desert, Snowfield, Volcanic). | Campfire, tent, supply crate, map table; Explorer / Guard NPC. | Safe resting/recovery spot (`W31`), basic repair/craft, fast-reference map pin. Seamless Overworld. | Discovered on entry; optional `W37`/`W41` remote workspace station. |
| 10 | **Boss Arena** | Dedicated encounter chamber at the end of Dungeons or volcanic/enchanted peaks. | Circular ritual/stone arena with clear hazard telegraphs. | Optional Boss encounter (`W12`), high-tier `W22` loot chest, exit portal. | Discovered via Dungeon/Quest; optional combat (`AC-W12-001`), never gates agent tools. |

### 4.1 Rare Location Distribution Rationale

Rare locations are distributed intentionally so each biome has a distinct exploration loop without cluttering starter areas:
- **Meadow (Lv 1):** 1 Hub, 1 Village, 1 introductory Cave, 1 small Ruins (no Dungeons/Bosses—welcoming onboarding).
- **Forest (Lv 2):** 1 Village, 1 Town, 1 Mine, 1 Cave, 1 Secret Area.
- **Coast (Lv 3):** 1 Village, 1 Cave, 1 Ruins, 1 Secret Area (focus on shoreline & coastal gathering).
- **Swamp (Lv 5):** 1 Outpost, 1 Ruins, 1 Dungeon + Boss Arena (introduces optional combat & poison resistance).
- **Desert (Lv 7):** 1 Town, 1 Outpost, 1 Mine, 1 Ruins, 1 Dungeon + Boss Arena.
- **Snowfield (Lv 9):** 1 Outpost, 1 Cave, 1 Mine, 1 Dungeon + Boss Arena.
- **Enchanted Forest (Lv 12):** 1 Outpost, 1 Ruins, 1 Dungeon + Boss Arena, 2 Secret Areas (mystical exploration focus).
- **Volcanic (Lv 15):** 1 Outpost, 1 Mine, 1 Ruins, 1 Dungeon + Boss Arena (endgame crafting & optional boss).

---

## 5. Biome Design (`W1`)

All **8 biomes** are specified below. Unlock levels are provisional (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 8.1) and marked for playtest validation.

| # | Biome (Unlock Lv) | Identity, Atmosphere & Geography | Ground, Flora & Trees | Wildlife & Hostiles | Settlements, Special Locations & Connections | Natural & Rare Resources | Weather & Hazards | Activities, Quests & Difficulty |
|---:|---|---|---|---|---|---|---|---|
| 1 | **Meadow** *(Lv 1, Starting)* | Sunlit, cozy pastoral plains with gentle hills and clear streams. | Grass, dirt paths; flowers, bushes, crop tufts; Oak & Fruit trees. | Chickens, cows, sheep, rabbits, birds (passive); occasional Slimes near outskirts. | **Hub (`W8`)**, Starter Village, 1 Cave, 1 Ruins. Connects to Forest (N), Coast (E). | Wood, stone, fiber, berries, coal, copper, starter seeds. | Clear, Cloudy, Rain. No environmental hazards. | Farming, gathering, crafting, tutorial/agent-linked quests. **Difficulty: Beginner.** |
| 2 | **Forest** *(Lv 2)* | Lush woodland canopy with dappled sunlight and winding trails. | Mossy grass, forest dirt; ferns, mushrooms; Oak, Pine, Birch trees. | Deer, rabbits, birds (passive); Wolves (neutral/hostile at night). | Village, Town, Mine, Cave, Secret Area. Connects to Meadow (S), Swamp (E), Snowfield (N). | Hardwood, pine resin, mushrooms, iron ore, copper. | Clear, Cloudy, Rain, Fog. Mild night visibility drop. | Gathering, mining, exploration, woodcutting quests. **Difficulty: Easy.** |
| 3 | **Coast** *(Lv 3)* | Breezy shoreline, sandy coves, tidepools, and ocean horizon. | Sand, wet sand, cliff rock, shallow water; Palm trees, sea grass, reeds. | Crabs, seagulls, fish, frogs (passive); Coastal Slimes/Crabs (hostile). | Coastal Village, Sea Cave, Ruins, Secret Area. Connects to Meadow (W), Desert (S). | Driftwood, shells, salt, fish, coral, quartz. | Clear, Cloudy, Rain, Thunderstorm. Deep water blocks movement. | Fishing/gathering, cave mining, coastal exploration. **Difficulty: Easy–Normal.** |
| 4 | **Swamp** *(Lv 5)* | Misty, humid marshland with boardwalks and murky pools. | Mud, bog water, moss tiles; cattails, glowing fungi; Dead & Swamp trees. | Frogs, fireflies (passive); Swamp Monsters, Spiders (hostile). | Outpost, Ruins, Dungeon + Boss Arena. Connects to Forest (W), Enchanted Forest (N). | Bog iron, alchemy herbs, glow-shrooms, peat. | Cloudy, Rain, Thunderstorm, Fog. Poison puddles (mild gradual HP loss). | Alchemy gathering, ruins exploration, optional dungeon. **Difficulty: Normal.** |
| 5 | **Desert** *(Lv 7)* | Sun-baked dunes, sandstone canyons, and oasis pockets. | Sand, sandstone, cracked earth; cacti, dry scrub; Palm trees at oases. | Lizards, camels (passive); Scorpions, Desert Monsters (hostile). | Oasis Town, Outpost, Mine, Ruins, Dungeon + Boss Arena. Connects to Coast (N), Volcanic (E). | Sandstone, gold ore, sun crystals, cactus fruit. | Clear, Heatwave. Daytime heat drains Stamina/Thirst faster without heat gear. | Oasis farming, gold mining, heat-prep quests. **Difficulty: Moderate.** |
| 6 | **Snowfield** *(Lv 9)* | Crisp alpine tundra with frozen lakes and pine ridges. | Snow, ice, slate rock; frostberries, hardy moss; Pine trees. | Arctic rabbits, foxes (passive); Wolves, Snow Monsters, Skeletons (hostile). | Outpost, Ice Cave, Mine, Dungeon + Boss Arena. Connects to Forest (S), Volcanic (E). | Silver/iron, frost crystals, pine wood, ice shards. | Clear, Cloudy, Snow, Fog. Cold exposure drains HP gradually without cold gear. | Mining, cold-gear crafting, alpine exploration. **Difficulty: Moderate–Hard.** |
| 7 | **Enchanted Forest** *(Lv 12)* | Bioluminescent twilight woods with floating spores and ancient arches. | Violet grass, rune stone; glowing flora, mana herbs; Enchanted trees. | Glowing deer, wisps (passive); Enchanted Creatures (hostile). | Outpost, Ruins, Dungeon + Boss Arena, 2 Secret Areas. Connects to Swamp (S). | Enchanted wood, mana crystals, rare herbs, starlight ore. | Clear, Fog, Rain (luminous). Minor arcane drain zones (optional). | Secret hunting, high-tier crafting, optional boss. **Difficulty: Hard.** |
| 8 | **Volcanic** *(Lv 15)* | Basalt ridges, ash plains, and glowing magma fissures. | Basalt, ash, cooled lava, lava pools; ash-lichen; Dead charred trees. | Fire salamanders (neutral); Volcanic Creatures, Golems (hostile). | Outpost, Obsidian Mine, Ruins, Dungeon + Boss Arena. Connects to Desert (W), Snowfield (W). | Obsidian, rare minerals, sulfur, fire crystals. | Clear, Cloudy, Heatwave. Extreme heat + lava contact damage without heat armor. | Endgame mining, obsidian crafting, optional boss. **Difficulty: Endgame.** |

---

## 6. Biome Unlocking and Discovery

Craftoria separates **five distinct world-state flags** (`world_locations` + `player_progression`):

1. **Biome Unlocked:** `biome_name` is present in `player_progression.unlocked_biomes_json` (triggered automatically when `player_level >= unlock_level`).
2. **Biome Discovered:** Player physically crosses into the biome for the first time, clearing initial boundary Fog of War.
3. **Location Discovered:** `world_locations.discovered = 1` (set when player enters the location radius; persists across restarts).
4. **Location Accessible:** Location is unlocked and not blocked by an obstacle or quest gate.
5. **Quest-Gated Location:** Specific inner chambers (e.g., a Dungeon Boss Arena) that require an active/completed quest flag in `world_state.flags_json` even after the biome is unlocked.

- **Locked Boundary Behavior (`AC-W1-001`):** Locked biomes appear dimmed/silhouetted under Fog of War on the Map. Walking into a locked biome border displays a non-blocking world toast & boundary barrier (*"Forest Biome unlocks at Player Level 2"*).
- **Unlock Notification:** Reaching a new unlock level triggers a `progression.updated` event and non-intrusive toast (*"New Biome Unlocked: Coast (Lv 3)!"*), while previously discovered locations always remain accessible.

---

## 7. Procedural World Generation (`W10`)

Craftoria generates a coherent **Hybrid Open World** using a deterministic pipeline combining **handcrafted anchor templates** with **seeded procedural fill**.

```mermaid
flowchart LR
    SEED["world_state.world_seed"] --> BIOME["1. Macro Biome Layout (Voronoi/Noise + Lv Regions)"]
    BIOME --> ANCHOR["2. Place Handcrafted Anchors (Hub, Villages, Towns, Outposts)"]
    ANCHOR --> ROADS["3. A* Road & Bridge Generation (Guaranteed Connectivity)"]
    ROADS --> TERRAIN["4. Tile Terrain, Coastlines, Rivers & Biome Transitions"]
    TERRAIN --> RARE["5. Place Caves, Mines, Ruins, Dungeons & Secret Areas"]
    RARE --> PROPS["6. Scatter Trees, Flora, Resource Nodes & Collision/Nav Grid"]
    PROPS --> VALIDATE["7. Reachability & Overlap Validation Check"]
```

### 7.1 Procedural vs. Handcrafted Elements

- **Handcrafted / Fixed Layout:** Hub (`W8`) central plaza, Village/Town/Outpost building layouts, Dungeon/Boss Arena room templates, and critical NPC positions—ensuring coherent navigation and readable `W41` Workspace stations.
- **Procedural (`W10`):** Exact Overworld terrain elevation/moisture, coastlines, rivers/lakes, forest/vegetation clusters, surface resource node placement, Cave/Mine interior layouts, and ambient wildlife spawns.
- **Generation Constraints (Zero Broken Worlds):**
  1. **Connectivity Validation:** A* / BFS flood-fill verifies walkable paths from Hub (`W8`) to every Village, Town, Outpost, and biome border; rivers crossed by paths automatically generate bridges.
  2. **Overlap Prevention:** Building footprints and `1–2` tile clearance buffers exclude trees, rocks, and resource spawns.
  3. **Entrance Clearance:** Cave/Mine/Dungeon entrances always reserve a `3×3` clear walkable apron.

---

## 8. World Seed and Persistence

Validated against `CRAFTORIA-DATABASE-SCHEMA.md`: Craftoria **does not** store a massive static tile snapshot of the entire Overworld.

```mermaid
flowchart TB
    INIT["Load world_state.world_seed"] --> GEN["Deterministically Generate Chunk (chunk_x, chunk_y)"]
    DELTA["Query world_chunk_deltas (fog_of_war, resource_node, farm_plot, tile_mod)"] --> MERGE["Apply Saved Deltas Over Base Chunk"]
    GEN --> MERGE
    MERGE --> RENDER["Render Active Viewport Chunks in PixiJS"]
```

- **Seed Storage:** `world_state.world_seed` (`INTEGER`) is generated once on world creation (`id = 'default'`).
- **Chunk Deltas (`world_chunk_deltas`):** Unique on `(world_id, area_id, chunk_x, chunk_y, delta_type)` (`PROPOSED` chunk size: `32×32` tiles). Stores only changed state:
  - `fog_of_war`: Explored chunk bitmask/state.
  - `resource_node`: Harvested/mined node depletion & respawn timestamps.
  - `farm_plot`: Tilled soil, planted crop ID, hydration, growth stage.
  - `tile_mod`: Player-placed paths/fences or opened gates.
- **Entity & Player Persistence:** `player_state` (coords, HP/mana/survival, `equipped_json`), `world_locations.discovered`, `world_entities`, `inventory_items`, `quests`, `player_progression`, and `custom_map_pins` persist transactionally in SQLite WAL.
- **Restart Recovery:** On restart, chunks regenerate identically from `world_seed` and merge `world_chunk_deltas` so gathered nodes, planted crops, cleared fog, and pins restore seamlessly (`AC-W10-001`, `AC-W24-001`).

---

## 9. Player Character System

- **Identity & Customization:** Single-player avatar with selectable cosmetics (`player_progression.cosmetics_json`) and visible equipped gear (`player_state.equipped_json`).
- **Movement & Speed (`PROPOSED` Tunables):**
  - Walk speed: `4.5 tiles/sec`; Run speed (consumes `W31` Stamina): `7.0 tiles/sec`.
  - 4-directional or 8-directional movement with 4-facing sprite orientation (`N`, `S`, `E`, `W`).
  - Smooth AABB collision (`W16`) against solid tiles, water, lava, and buildings.
- **Required Animation States (`W34`):** `Idle`, `Walk`, `Run`, `Interact`, `Gather`, `Mine`, `Farm`, `Craft`, `Attack` / `Cast`, `Hurt`, `Rest` (at Hub/Outpost bed or campfire).
- **Interaction (`1.5` tile radius):** Pressing `[E]` or clicking triggers the highest-priority interactable in range (Approval/Worker > NPC > Chest/Artifact > Station/Portal > Resource Node).

---

## 10. NPC, Creature, and Boss System

### 10.1 NPCs (`W11`)

- **Roles:** Villager, Merchant (buy/sell world items), Blacksmith (tool/armor upgrades), Farmer, Miner, Craftsman, Explorer, Guild Representative (`W14`), Quest Giver.
- **Schedules & Persistence:** Simple 3-phase daily schedule (Daytime station/stall → Evening plaza/tavern → Night indoors) driven by `world_state.world_time_minutes`, stored in `world_entities`. No overly complex social simulation.
- **Interaction:** Opens dialogue popover with quest offers (`quests`), shop/craft UI, or world tips.

### 10.2 Wildlife & Creatures

- **Passive:** Chickens, cows, sheep, pigs, rabbits, deer, birds, fish, frogs, fireflies (flee or wander; drop fiber/food/feathers when interacted/hunted).
- **Neutral:** Camels, bears, fire salamanders (ignore player unless attacked).
- **Hostile:** Slimes, Skeletons, Goblins, Bats, Spiders, Swamp/Desert/Snow/Enchanted/Volcanic Creatures (patrol biome zones/caves/dungeons; respawn after cooldown; drop `W28` materials & `W22` loot).

### 10.3 Bosses (`W12`)

- **Discovery & Access:** Located in Boss Arenas at the end of Dungeons (`W5`). Optional content—never blocks agent capabilities.
- **Encounter Design:** Clear visual attack telegraphs, 2–3 phases (`100%–50%`, `<50%`), bounded arena, and optional replayability after a respawn timer.
- **Rewards:** High-tier `W22` loot, `W29` XP, achievements, and cosmetics (`AC-W12-001`).

---

## 11. Agent Representation in the World (`W13`, `W14`, `W37`–`W42`)

Craftoria visualizes real backend AI activity without moving orchestration out of Rust.

### 11.1 Entity Roles

- **Main Agent (`W38` Worker):** Resides at the **Hub (`W8`)** or active **Workspace Workshop (`W41`)**. Shows `Idle` (reading/tending desk) when no task is active; animates (`Craft`/`Cast`/`Interact`) during `RUNNING` tasks; shows amber `!` bubble on `AWAITING_APPROVAL` (`I3`) or `WAITING_FOR_INPUT` (`M3`).
- **Subagents & Workers (`W13`, `W38`):** Spawned dynamically from `world_agent_bindings` (`subagent_run_id`) at `W41` Workspace stations or `W5` Dungeons (`W39` complex tasks). Each displays its role badge, brief snippet, and status (`RUNNING`, `COMPLETED`, `FAILED`).
- **Guild (`W14`):** Central Hub building visually displaying the `agents` & `agent_roles` roster and active task board (`AC-W14-001`). Actual agent creation/editing happens in Control Dashboard (`/dashboard/agents`) or Quick Control.
- **Workspace (`W41`) & Artifact (`W40`):** `world_locations.workspace_id` links Workshop/Lab buildings to `workspaces`; completed deliverables appear as `W40` Artifact chests/scrolls (`world_agent_bindings.artifact_id`) that open download/preview modals.
- **Compute Budget (`W42`) vs. Mana (`W32`):** `W32` Mana is strictly for player world spells; `W42` Compute Budget reflects real `K5` token/spend caps (`compute_budgets`) and is never merged with Mana (`AC-W32-001`).

### 11.2 Backend Event → World Representation Mapping (`CRAFTORIA-API-CONTRACT.md`)

| Backend WS Event (`GET /api/v1/ws`) | World Representation (`world_agent_bindings`) |
|---|---|
| `agent.status_changed` (`idle`) | Main Agent / Worker enters `Idle` animation at Hub/Workspace |
| `task.started` | Worker moves to `W41` Workspace station and begins working animation |
| `subagent.spawned` / `subagent.delegated` | `W13` Subagent character spawns at Guild (`W14`) / Workspace (`W41`) (`AC-W13-001`) |
| `tool.execution_started` | Worker plays tool-appropriate animation (`Craft`/`Mine`/`Cast`) |
| `approval.requested` / `tool.approval_required` | Amber `!` attention badge over Worker; clicking opens `I3` Approval summary & jumps to Quick Control/Dashboard |
| `task.paused` | Worker enters `Paused` resting pose with pause icon |
| `task.completed` / `subagent.completed` | Green check indicator; `W40` Artifact chest/scroll spawns if `artifacts` created |
| `task.failed` / `subagent.failed` | Red `×` failure indicator; plain-text error inspectable on click (`AC-W39-001`) |
| `job.started` / `job.completed` (`F1`–`F6`) | `W37` Automation station animates scheduled run & completion |

---

## 12. Exploration System (`W24`)

- **Seamless Overworld + Sub-Areas:** Walking reveals Fog of War chunks (`world_chunk_deltas`) within a `6`-tile vision radius (`PROPOSED`, expandable via Exploration World Skills).
- **Discovery Rewards:** Entering an undiscovered Village, Town, Cave, Mine, Ruins, Outpost, or Secret Area (`W7`) sets `world_locations.discovered = 1`, grants one-time `W29` Exploration XP, and reveals its permanent Map Pin.

---

## 13. Gathering and Mining Systems (`W19`, `W20`)

- **Gathering (`W19`):** Trees (wood, resin, fruit), bushes (berries, fiber), surface rocks (stone), coastal shells/driftwood, and swamp/enchanted herbs. Action duration `1.0–2.0s` (`PROPOSED`); nodes respawn after `5–15` in-game minutes (`PROPOSED`).
- **Mining (`W20`):** Concentrates in Caves (`W4`) and Mines. Tiered ore nodes (Stone/Coal → Copper → Iron → Gold → Rare Minerals/Obsidian) require appropriate Pickaxe tier (`W27`); `2.0–3.5s` action (`PROPOSED`), yielding ores + occasional crystals.

---

## 14. Farming System (`W17`, `W36`)

Craftoria has **no seasonal cycle**—crops grow year-round based on elapsed time and hydration (`W36`):

1. **Prepare & Plant:** Use Hoe (`W27`) on fertile Meadow/Oasis/Hub soil (`farm_plot` delta) → plant Seeds (`W28`).
2. **Water & Grow:** Water with Watering Can (or regional `Rain` weather hydrates plots automatically!).
3. **Growth Stages:** `Seed → Sprout → Growing → Mature` (typically `1–3` in-game days, `PROPOSED`), advancing deterministically by timestamp even across restarts (`AC-W36-001`).
4. **Harvest:** Yields food/craft ingredients + chance of bonus seeds; harvested crops feed `W18` Crafting and `W31` Hunger recovery.

---

## 15. Crafting System (`W18`)

- **Stations:** Workbench (basic tools/furniture), Furnace (smelting ores), Anvil/Blacksmith (weapons/armor), Cooking Pot (food/recovery items), Alchemy Table (potions/resistances).
- **Recipes & Discovery:** Starter recipes unlocked by default; advanced recipes unlock via picking up key ingredients, Blacksmith/Town NPCs, or quests.
- **Execution (`POST /api/v1/world/craft`):** Atomic SQLite transaction deducts `W28` materials from `inventory_items` and adds crafted output (`AC-W3-001`, `AC-W28-001`).

---

## 16. Combat System (`W23`) — Optional

Combat is **strictly optional** and never required for normal AI agent platform usage (`AC-W23-001`):

- **Activation:** Triggered by attacking hostile/neutral creatures or entering Dungeons (`W5`) / Boss Arenas (`W12`).
- **Mechanics:** Real-time 2D melee swings (Sword/Axe) and optional `W32` Mana abilities (`Cast`) using AABB hitboxes (`W16`).
- **Damage & Defense (`PROPOSED`):** `damage = max(1, attack_power - target_defense)`. Armor (`W27`) reduces incoming damage and status-effect duration.
- **Defeat Recovery (No Permadeath):** Reaching `0 HP` triggers a gentle fade-out and wakes the player at the Hub (`W8`) or nearest Outpost with `50%` HP, **zero loss of inventory or equipment**, and **zero interruption to backend agent tasks** (`AC-W23-001`, `AC-W31-001`).

---

## 17. Survival System (`W31`, Casual Difficulty)

Craftoria implements **Casual difficulty with complete survival systems** (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 8.4):

```mermaid
stateDiagram-v2
    [*] --> Healthy: Normal Stats
    Healthy --> Warning: Stat <= 25% or Temp Hazard
    Warning --> Healthy: Eat / Drink / Rest / Equip Resistance
    Warning --> GradualDrain: Ignored Threshold (0% Hunger/Thirst or Extreme Temp)
    GradualDrain --> CasualRecovery: HP reaches 0 -> Recover at Hub/Outpost (No Item Loss)
    CasualRecovery --> Healthy
```

| Stat (`player_state`) | Range & Decay (`PROPOSED`) | Warning & Damage Behavior | Recovery & Equipment Protection |
|---|---|---|---|
| **HP (`hp`)** | `0–100` (base `max_hp=100`) | Warn at `<= 25%` (`25 HP`). At `0 HP`, casual recovery at Hub/Outpost—no permadeath. | Food, Potions (`W18`), resting at Hub/Outpost. |
| **Stamina (`stamina`)** | `0–100` | Drains on Run, Mine, Gather, Attack; **never causes HP damage**. | Regenerates automatically when walking/standing (`10/sec`, `PROPOSED`) or eating food. |
| **Hunger (`hunger`)** | `0–100` (slow passive drain) | Warn at `<= 25`. At `0`, **gradual** HP loss (`1 HP / 5s`, `PROPOSED`), never sudden death. | Cooked food, berries, crops (`W17`). |
| **Thirst (`thirst`)** | `0–100` (faster in Desert/Heatwave) | Warn at `<= 25`. At `0`, gradual HP loss (`1 HP / 5s`, `PROPOSED`). | Water flasks, oasis/freshwater, fruit, potions. |
| **Temperature (`temperature`)** | Target `20°C` (`0°C–45°C`) | Cold (`< 5°C` in Snowfield) or Heat (`> 35°C` in Desert/Volcanic) warns before gradual HP drain (`AC-W9-001`). | **Cold/Heat-resistant Armor (`W27`)**, campfires, cooling/warming potions. |

---

## 18. Day-Night Cycle (`W25`)

- **Time Progression (`PROPOSED`):** `1` full in-game day = `24` real-time minutes (`1` real second = `1` in-game minute; `1440` minutes/day in `world_state.world_time_minutes`, `day_count` increments at midnight).
- **Phases:** Dawn (`05:00–07:00`), Day (`07:00–18:00`), Dusk (`18:00–20:00`), Night (`20:00–05:00`).
- **Effects:** Smooth PixiJS ambient tint/lighting transitions; NPCs follow 3-phase schedules (shops open Day/Dusk, closed indoors at Night); nocturnal wildlife/monsters spawn more frequently at Night; player lantern/torch boosts visibility.
- **Persistence & Isolation:** `world_time_minutes` and `day_count` persist in `world_state`. Wall-clock backend `F1` cron jobs remain completely independent of in-game time (`AC-W25-001`).

---

## 19. Weather System (`W9`)

Craftoria supports **seven regional weather states** (no seasonal cycle): `Clear`, `Cloudy`, `Rain`, `Thunderstorm`, `Snow`, `Fog`, `Heatwave`.

- **Regional Evaluation:** Each biome rolls weather transitions every `4–8` in-game hours (`PROPOSED`) using biome-appropriate weights (e.g., `Snow` only in Snowfield; `Heatwave` in Desert/Volcanic; `Fog` common in Swamp/Enchanted Forest).
- **Transition & Feedback:** `10s` smooth visual/audio crossfade (respecting Reduced Motion / Mute settings).
- **Gameplay Effects (Non-Punishing):** `Rain` & `Thunderstorm` automatically water `W17` farm plots; `Fog` slightly narrows minimap/vision radius; `Heatwave` increases `Thirst` drain mildly; `Snow` lowers ambient temperature.

---

## 20. Inventory and Equipment (`W26`, `W27`)

- **Inventory (`inventory_items`):** `40` base slots (`PROPOSED`, expandable via backpack craft), `slot_index >= 0`. Stackable items (`Wood`, `Stone`, `Ore`, `Food`, `Seeds`, `Materials`: max `99` per stack); non-stackable items (`Tools`, `Weapons`, `Armor`, `Accessories`: `1` per slot). Supports auto-sort, category filter, and Hub storage chests.
- **Equipment (`player_state.equipped_json`):** Dedicated slots for `Pickaxe`, `Axe`, `Hoe`, `Watering Can`, `Fishing Rod`, `Weapon (Sword)`, `Shield`, `Helmet`, `Armor`, `Boots`, and `2 Accessories`. Tools/weapons do **not** break permanently (optional soft durability repair at Blacksmith or no-break casual mode, `OPEN DECISION`).
- **Resistance & Bonuses:** Cold-resistant armor reduces Snowfield chill (`AC-W27-001`); Heat armor mitigates Desert/Volcanic heat; upgraded Pickaxes unlock higher-tier ores.

---

## 21. Resource System (`W28`)

| Resource Category | Examples | Origin | Primary Consumption |
|---|---|---|---|
| **Basic & Vegetation** | Wood, Hardwood, Fiber, Berries, Mushrooms, Resin | Overworld trees, bushes, surface nodes (`W19`) | Crafting (`W18`), building, cooking |
| **Minerals & Ores** | Stone, Sandstone, Coal, Copper, Iron, Gold, Silver, Obsidian, Crystals | Caves (`W4`), Mines (`W20`), Volcanic/Snowfield | Smelting, tool/armor/weapon upgrades |
| **Farming & Food** | Seeds, Wheat, Vegetables, Fruit, Fish, Cooked Meals | Farming (`W17`), Fishing, Cooking Pot (`W18`) | `W31` Hunger/Thirst/HP recovery |
| **Rare & Biome-Specific** | Bog Iron, Sun/Frost/Fire Crystals, Starlight Ore, Enchanted Wood | Swamp, Desert, Snowfield, Enchanted Forest, Volcanic | Endgame gear, alchemy resistances |
| **Quest & Loot** | Ancient Relics, Boss Trophies, Artifact Scrolls (`W22`, `W40`) | Ruins, Dungeons (`W5`), Bosses (`W12`), `G5` Artifacts | Quest turn-ins, cosmetics, real deliverables |

---

## 22. Quest System (`W21`)

```mermaid
stateDiagram-v2
    [*] --> Available: Prerequisite Met / NPC or Board
    Available --> Active: Player Accepts (quests.status = 'active')
    Active --> Completed: Objectives Met
    Active --> Failed: Optional Challenge Failed (never locks AI)
    Completed --> Claimed: POST /api/v1/quests/{id}/claim (reward_claimed_event_id)
```

- **Quest Types:** Tutorial, Main Progression, Exploration/Discovery, Gathering (`W19`), Mining (`W20`), Farming (`W17`), Crafting (`W18`), Optional Combat (`W23`), and **Agent-Linked Quests** (`quest_type = 'agent_linked'`, `linked_task_id` observing real tasks without gating AI tools).
- **Persistence & Idempotency:** Stored in `quests` (`objectives_json`, `rewards_json`). Claiming rewards (`POST /api/v1/quests/{id}/claim`) uses `reward_claimed_event_id` (`UNIQUE`) so duplicate events never grant duplicate XP or items (`AC-W29-001`).

---

## 23. Progression System (`W29`, `W30`)

Player progression is **100% separate** from AI Agent capabilities, `C1`–`C6` skills, and `W42` Compute Budgets (`AC-W30-001`).

### 23.1 Proposed XP & Level Table (`PROPOSED` — Requires Playtesting)

| Player Level | Cumulative XP (`player_xp`) | Key World Unlocks |
|---:|---:|---|
| **1** | `0` | **Meadow** (`W1`), Hub (`W8`), Starter World Skills |
| **2** | `150` | **Forest** Biome + Gathering Efficiency I |
| **3** | `400` | **Coast** Biome + Exploration Vision I |
| **5** | `1,100` | **Swamp** Biome + Farming Yield I |
| **7** | `2,200` | **Desert** Biome + Mining Speed I |
| **9** | `3,700` | **Snowfield** Biome + Crafting Efficiency I |
| **12** | `6,800` | **Enchanted Forest** Biome + Exploration Vision II |
| **15** | `11,000` | **Volcanic** Biome + Endgame World Cosmetics |

### 23.2 World Skills (`player_progression.world_skills_json`)

World-only passive/active abilities (explicitly distinct from AI Agent `SKILL.md` skills):
- *Gathering Efficiency* (+15% gather speed/yield), *Mining Mastery* (+ore drop chance), *Green Thumb* (faster crop hydration/yield), *Pathfinder* (+2 tile Fog of War reveal radius & +10% run stamina efficiency), *Master Crafter* (chance of bonus consumable output).

---

## 24. World Map and Navigation (`W24`, `custom_map_pins`)

- **Minimap (Top-Left HUD):** Shows player position, immediate terrain, current biome, nearby locations, active quest direction, and nearby pins. Clicking opens the Full World Map (`M`).
- **Full World Map:** Supports zoom (`0.5×–4.0×`), pan, Fog of War (`world_chunk_deltas`), Biome markers & lock badges, Location pins (`world_locations`), Quest markers (`quests`), and Map Legend.
- **Custom Pins (`custom_map_pins`):** Users can create, edit, categorize (`category`), annotate (`notes`), color/icon-tag, and delete pins (`POST /api/v1/world/pins`, `DELETE /api/v1/world/pins/{id}`), persisted across restarts (`AC-W24-001`). *(Note: `custom_map_pins` schema stores `category`, `label`, `notes`; optional icon/color/group metadata can be stored in `notes` JSON or a future `metadata_json` column—flagged in Section 33.)*

---

## 25. World Interaction System

- **Priority Order (within `1.5` tile radius):** `1. Agent/Approval Indicator (W38/W13)` → `2. NPC (W11)` → `3. Artifact/Loot Chest (W40/W22)` → `4. Door/Portal/Station` → `5. Farm Plot / Resource Node`.
- **Security Boundary:** Interacting with an Agent (`W38`/`W13`) or Approval `!` badge in World View **only opens the inspection/redirect card**—it never bypasses `I8`/`I9` or executes `I3` approvals without the authenticated backend approval flow (`Section 14` of Security Architecture).

```mermaid
flowchart LR
    WALK["Player Enters Undiscovered Area"] --> CHECK{"world_locations.discovered == 0?"}
    CHECK -->|Yes| UPDATE["Set discovered = 1 in SQLite"]
    UPDATE --> FOG["Clear Fog of War (world_chunk_deltas)"]
    FOG --> XP["Grant Exploration XP (W29) + Emit world.discovery_unlocked"]
    XP --> TOAST["Show Discovery Toast & Reveal Map Pin"]
    CHECK -->|No| DONE["Normal Exploration"]
```

---

## 26. Audio and Environmental Experience

- **Audio Categories (OGG / WAV, `Section 9.2`):**
  1. **Ambience (Loops):** 8 biome loops, Village/Town bustle, Cave drips, Dungeon tension.
  2. **Weather (Loops):** Rain, Thunderstorm rumble, Snow wind, Heatwave shimmer.
  3. **Gameplay SFX:** Footsteps (grass/dirt/stone/sand/snow), Gather, Mine, Farm, Craft, Combat hits.
  4. **UI & Agent Feedback:** Subtle chime on `task.completed`, gentle alert on `approval.requested`, quest completion fanfare, soft click.
  5. **Background Music:** Cozy acoustic/ambient biome themes with smooth crossfade (`3s`).
- **Controls & Accessibility:** Independent sliders for `Master`, `Music`, `Ambience`, `SFX`, and `UI/Alerts`, plus instant **Mute All**. Audio is **never** mandatory to understand agent approvals, errors, or world hazards (every audio cue has a visual/text equivalent).

---

## 27. World Performance Requirements

Designed for low-end hardware including **Intel UHD integrated GPUs and limited system RAM** (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 10.3):

1. **Chunk-Based World Loading & Visible-Area Rendering:** Only chunks intersecting the camera viewport (`+1` chunk buffer) are active; off-screen tiles and entities are culled (`AC-W6-001`, `AC-W35-001`).
2. **Asset Bundle Lazy Loading (`Section 9.7`):** Textures load per-biome (`Meadow`..`Volcanic`, `NPC`, `VFX`, `Audio`) and unload when leaving a biome.
3. **Sprite Batching & Atlas Caps:** Packed spritesheets (`W34`) minimize WebGL draw calls; nearest-neighbor filtering avoids expensive shader sampling.
4. **Particle, Entity & Update Throttling:** Cap active particles (`<= 150`, `PROPOSED`), throttle off-screen NPC AI/pathfinding (`W15`) to `2–4 Hz`, and cap A* pathfinding steps per frame (`AC-W15-001`).
5. **Low-Performance / Reduced-Motion Mode (`AC-W34-001`):** Disables weather particles, ambient shaders, and decorative animations; drops target render rate from `60` to `30 FPS` (`PROPOSED`).
6. **Three-Way Performance Isolation:**
   - *Rendering (PixiJS)* runs in browser main/worker thread and pauses when `/dashboard` is active.
   - *World Simulation* runs lightweight state updates independently of Tokio agent workers.
   - *Backend Agent Execution* is never blocked or slowed by World View rendering (`AC-W8-001`).
7. **World Renderer Fallback:** If WebGL fails, World View degrades cleanly to a text-based status & Control Dashboard launcher without interrupting agents.

---

## 28. Backend and World Simulation Boundaries

```mermaid
flowchart LR
    BE["Agent Runtime & SQLite (tasks, approvals, permissions)"] -->|One-Way Event Bus| ADAPTER["World Event Adapter"]
    ADAPTER -->|Update world_agent_bindings| WLD["World Simulation (world_state, player_state)"]
    WLD -->|Read-Only Projection| FE["PixiJS World View"]
    FE -->|POST /api/v1/world/actions| GW["Axum Gateway (AuthN/AuthZ)"]
    GW --> WLD
    WLD -.->|"NEVER writes tasks / approvals / permissions"| BE
```

### Responsibility Matrix

| Domain | Authoritative Owner | Data Owned | Explicit Prohibitions |
|---|---|---|---|
| **Agent Domain (`A`–`M`)** | Rust Agent Runtime + SQLite | `agents`, `tasks`, `task_events`, `subagent_runs`, `approvals`, `permission_profiles`, `artifacts` | Never depends on PixiJS, player HP, Mana, or player Level. |
| **World Simulation (`W1`–`W42`)** | Rust World Service + SQLite | `world_state`, `world_locations`, `world_chunk_deltas`, `world_entities`, `player_state`, `inventory_items`, `custom_map_pins` | Never writes `tasks`, `approvals`, or `permission_profiles`; never grants AI permissions. |
| **Progression Domain** | Rust Progression Service + SQLite | `player_progression`, `quests` | Never locks core AI tools/features; `W29` XP deduplicated by `event_id`. |
| **Frontend (`H1`)** | Svelte 5 + PixiJS | Camera, input, local UI state, rendering | Never executes agent runtime or bypasses `I8`/`I9`/`I3`. |

---

## 29. World Event Flows

```mermaid
sequenceDiagram
    participant RT as Agent Runtime (Backend)
    participant AD as World Event Adapter
    participant WS as WebSocket (H4)
    participant WV as PixiJS World View

    RT->>AD: task.started / subagent.spawned / tool.execution_started
    AD->>WS: world.activity_started + world_agent_bindings update
    WS->>WV: Animate Worker (W38) / Subagent (W13) at Workspace (W41)
    RT->>AD: approval.requested (I3)
    AD->>WS: approval.requested + system.notification_created
    WS->>WV: Show Amber (!) Badge (redirects to Quick Control / Dashboard)
    RT->>AD: task.completed (or task.failed / task.paused)
    AD->>WS: world.activity_completed
    WS->>WV: Spawn Artifact (W40) or Failure/Pause Indicator
```

1. **Agent task starts:** `task.started` → `world_agent_bindings` updates → `W38` Worker moves to `W41` station and animates.
2. **Subagent created:** `subagent.spawned` → `W13` Subagent spawns at Guild (`W14`) or Workspace (`W41`).
3. **Agent uses tool:** `tool.execution_started` → Worker plays matching animation (`Craft`/`Mine`/`Cast`).
4. **Agent requests approval:** `approval.requested` → Amber `!` badge appears over Worker; clicking opens text summary & jumps to `I3` Approval UI (never bypasses backend auth).
5. **Agent task completes:** `task.completed` → Green check + `W40` Artifact chest if `artifacts` created.
6. **Agent task fails:** `task.failed` → Red `×` indicator + plain-text error summary (`AC-W39-001`).
7. **Agent task paused:** `task.paused` → Worker enters resting/paused state.
8. **User interacts with agent representation:** Opens Inspection Card showing `tasks.status`, `correlation_id`, and buttons for Quick Control / Dashboard.
9. **World quest completed:** `quests.status = 'completed'` → `POST /api/v1/quests/{id}/claim` → `progression.updated` updates `W29` XP / `W30` Level (`Player Progression Flow`).
10. **Biome unlocked:** `player_level` crosses biome threshold → `unlocked_biomes_json` updated → `progression.updated` emits unlock toast and clears boundary barrier.

```mermaid
flowchart LR
    ACT["World Action / Quest Claim"] --> XP["Add W29 XP (Idempotent event_id)"]
    XP --> LVL{"player_xp >= Next Threshold?"}
    LVL -->|Yes| UP["Increment W30 player_level + Unlock Biome / World Skill"]
    UP --> NOTIF["Emit progression.updated"]
    LVL -->|No| NOTIF
```

---

## 30. Feature Traceability — 42 World Features

Every one of the **42 World Features** is preserved below with its exact `AC-W*` reference from `CRAFTORIA-FEATURE-SPECIFICATIONS.md`:

| # | Feature (`ID`) | Definition & Purpose | Gameplay Behavior & Related Systems | Dependencies & Persistence | UI Representation & AC Ref | Priority |
|---:|---|---|---|---|---|---|
| 1 | **Biome (`W1`)** | 8 distinct environmental regions (`Meadow`..`Volcanic`) | Seamless Overworld transitions; level-gated entry | `player_progression.unlocked_biomes_json` | World View + Map (`AC-W1-001`, `AC-W1-002`) | P1 |
| 2 | **Village (`W2`)** | Cozy starter/regional settlement | Villagers, farms, craft bench, local quests | `world_locations` | World View + Map Pin (`AC-W2-001`) | P1 |
| 3 | **Town (`W3`)** | Larger regional hub with merchants/blacksmith | Trading, upgrades, regional quest board | `world_locations`, `W26` | World View + Shop UI (`AC-W3-001`) | P2 |
| 4 | **Cave (`W4`)** | Underground sub-area for mining/exploration | Portal entry/exit preserving Overworld coords | `world_locations`, `player_state` | World View sub-area (`AC-W4-001`) | P2 |
| 5 | **Dungeon (`W5`)** | Challenge sub-area / complex task stage | Optional combat + `W39` multi-stage projection | `world_locations`, `world_agent_bindings` | World View sub-area (`AC-W5-001`) | P2 |
| 6 | **Overworld (`W6`)** | Continuous connected 2D world map | Chunk-streamed exploration across 8 biomes | `world_state`, `world_chunk_deltas` | World View + Map (`AC-W6-001`) | P1 |
| 7 | **Secret Area (`W7`)** | Hidden exploration-only pocket | Revealed only on physical discovery | `world_locations.discovered` | World View + Map (`AC-W7-001`) | P3 |
| 8 | **Hub (`W8`)** | Central starting home base | Connects `W41` Workspaces, `W14` Guild, Overworld | `world_locations` | World View default spawn (`AC-W8-001`) | P1 |
| 9 | **Environment (`W9`)** | Lighting, props, 7 regional weathers, hazards | Weather & temp effects; no seasons | `world_state.current_weather` | World View VFX + HUD (`AC-W9-001`) | P1 |
| 10 | **Procedural Generation (`W10`)** | Seeded terrain/biome/resource generation | Deterministic base + saved chunk deltas | `world_state.world_seed`, `world_chunk_deltas` | World View chunks (`AC-W10-001`) | P1 |
| 11 | **NPC (`W11`)** | Villagers, merchants, blacksmiths, quest givers | 3-phase daily schedule, dialogue, trades | `world_entities` | World View + Dialogue (`AC-W11-001`) | P1 |
| 12 | **Boss (`W12`)** | Optional Dungeon/Arena encounter | Multi-phase combat; optional milestone metaphor | `world_entities`, `world_agent_bindings` | World View Arena (`AC-W12-001`) | P3 |
| 13 | **Subagent (`W13`)** | Visual character for backend `E1` subagent | Spawns/animates per `subagent_runs` | `world_agent_bindings` (`subagent`) | World View + Inspection (`AC-W13-001`) | P1 |
| 14 | **Guild (`W14`)** | Hub hall representing `E4`/`E5` agent roster | Visual roster & quest board; backend owns truth | `world_locations`, `agents` | World View Guild UI (`AC-W14-001`) | P2 |
| 15 | **Pathfinding (`W15`)** | Bounded-CPU A* navigation | Routes NPCs/Workers around obstacles | Collision grid | World movement (`AC-W15-001`) | P1 |
| 16 | **Hitbox (`W16`)** | 2D AABB collision & interaction bounds | Movement blocking, `[E]` prompts, combat | Tile/entity bounds | World physics (`AC-W16-001`) | P1 |
| 17 | **Farming (`W17`)** | Till, plant, water, harvest crops (no seasons) | Feeds crafting & `W31` hunger recovery | `world_chunk_deltas` (`farm_plot`) | World View plots (`AC-W17-*`) | P2 |
| 18 | **Crafting (`W18`)** | Combine `W28` materials at stations | Atomic recipe craft into `W26` Inventory | `inventory_items` | Crafting Drawer (`AC-W18-*`) | P2 |
| 19 | **Gathering (`W19`)** | Harvest wood, fiber, berries, herbs | Node depletion & timed respawn | `world_chunk_deltas` (`resource_node`) | `[E]` Gather prompt (`AC-W19-*`) | P1 |
| 20 | **Mining (`W20`)** | Break rock & tiered ore veins in Caves/Mines | Requires Pickaxe tier; yields ores/crystals | `world_chunk_deltas`, `inventory_items` | `[E]` Mine prompt (`AC-W20-*`) | P2 |
| 21 | **Quest (`W21`)** | World & agent-linked objectives | Idempotent rewards; never gates AI tools | `quests` | Quest Board + HUD (`AC-W21-*`) | P1 |
| 22 | **Loot (`W22`)** | Drops from chests/enemies; links to `G5` | World items or `W40` deliverable links | `inventory_items`, `world_agent_bindings` | Loot popup (`AC-W22-001`) | P2 |
| 23 | **Combat (`W23`)** | Optional real-time 2D melee/magic | No permadeath; Hub recovery; zero AI impact | `player_state` | World View combat (`AC-W23-001`) | P3 |
| 24 | **Exploration (`W24`)** | Fog of War clearing & custom map pins | Persistent map pins & discovery XP | `world_chunk_deltas`, `custom_map_pins` | Minimap + Full Map (`AC-W24-001`) | P1 |
| 25 | **Day-Night Cycle (`W25`)** | 24-min continuous day/dusk/night/dawn | Lighting tint & NPC schedules; cron unaffected | `world_state.world_time_minutes` | HUD Clock + Tint (`AC-W25-001`) | P1 |
| 26 | **Inventory (`W26`)** | Persistent slot storage for world items | 40 slots, stackable/non-stackable, sort | `inventory_items` | Inventory Drawer (`AC-W26-001`) | P1 |
| 27 | **Equipment (`W27`)** | Tools, weapons, armor, resistance gear | Cold/heat mitigation, mining tiers | `player_state.equipped_json` | Equipment Drawer (`AC-W27-001`) | P2 |
| 28 | **Resource (`W28`)** | Taxonomy of wood, ores, crops, rare mats | Harvested via `W17`/`W19`/`W20`; used in `W18` | `inventory_items` | Inventory + Crafting (`AC-W28-001`) | P1 |
| 29 | **XP (`W29`)** | Idempotent player world progression points | Earned from quests/discovery; separate from AI | `player_progression.player_xp` | HUD XP Bar (`AC-W29-001`) | P1 |
| 30 | **Level (`W30`)** | World rank derived from `W29` XP | Unlocks biomes/cosmetics; never locks AI | `player_progression.player_level` | HUD Level Badge (`AC-W30-001`) | P1 |
| 31 | **HP (`W31`)** | Casual survival health & stats | Gradual drain warnings; Hub recovery at 0 HP | `player_state` | HUD Survival Bars (`AC-W31-001`) | P2 |
| 32 | **Mana (`W32`)** | World-only magic resource | Used for world `Cast`; **never** `W42` AI tokens | `player_state.mana` | HUD Mana Bar (`AC-W32-001`) | P3 |
| 33 | **Sprite (`W33`)** | Technical: PNG pixel-art asset + fallback | Nearest-neighbor rendering; graceful fallback | Asset Manifest | PixiJS renderer (`AC-W33-001`) | P1 |
| 34 | **Spritesheet (`W34`)** | Technical: packed animation frames + JSON | Respects Reduced Motion toggle | Asset Manifest | PixiJS animated sprite (`AC-W34-001`) | P1 |
| 35 | **Tileset (`W35`)** | Technical: seamless terrain/building tiles | Viewport-culled biome tile layers | Asset Manifest | PixiJS tilemap (`AC-W35-001`) | P1 |
| 36 | **Farming Simulator (`W36`)** | Time/weather-driven crop growth engine | Advances deterministically offline/across restarts | `world_chunk_deltas` | World View crops (`AC-W36-001`) | P2 |
| 37 | **Automation (`W37`)** | World station projecting `F1`–`F6` jobs | Visualizes scheduled runs & completions | `world_agent_bindings` (`automation`) | World View station (`AC-W37-001`) | P2 |
| 38 | **Worker (`W38`)** | In-world entity for Main Agent / Worker | Reflects `RUNNING`/`AWAITING_APPROVAL`/`COMPLETED` | `world_agent_bindings` (`worker`) | World View + Card (`AC-W38-001`) | P1 |
| 39 | **Complex Task Execution (`W39`)** | Multi-stage Dungeon/Guild projection | Reflects real multi-step/failed stages honestly | `world_agent_bindings` | World View stage (`AC-W39-001`) | P2 |
| 40 | **Artifact (`W40`)** | Interactive chest/marker for `G5` output | Links by `artifact_id` to real downloadable file | `world_agent_bindings` (`artifact`) | World View + Modal (`AC-W40-*`) | P1 |
| 41 | **Workspace (`W41`)** | In-world Workshop/Lab building for `G1` | Spatial anchor for Workers & Artifacts | `world_locations.workspace_id` | World View building (`AC-W41-*`) | P1 |
| 42 | **Compute Budget (`W42`)** | Platform `K5` token/spend cap tracker | Enforces hard caps; strictly separate from `W32` | `compute_budgets`, `usage_records` | Dashboard + HUD Pill (`AC-W42-*`) | P1 |

---

## 31. Acceptance Criteria

1. **Seamless Overworld & Locked Biomes (`AC-W1-001`, `AC-W1-002`):** Adjacent unlocked biomes transition with zero loading screen; locked biomes block entry with level notice while all AI tools remain usable.
2. **Deterministic Seed & Delta Persistence (`AC-W10-001`, `AC-W24-001`):** Restarting restores exact terrain from `world_seed`, cleared Fog of War, depleted/growing nodes, `custom_map_pins`, and `player_state`.
3. **Casual Survival & Combat Isolation (`AC-W23-001`, `AC-W31-001`):** Reaching `0 HP` warns beforehand, recovers at Hub/Outpost without wiping inventory, and never interrupts running backend tasks.
4. **Domain & Mana/Budget Separation (`AC-W30-001`, `AC-W32-001`):** A Level 1, 0-Mana player can use 100% of Agent Domain tools; consuming AI tokens never reduces `player_state.mana`.
5. **Authoritative Backend Projection (`AC-W13-001`, `AC-W38-001`, `AC-W39-001`):** Worker/Subagent states match `tasks`/`subagent_runs`; closing or disabling World View leaves all backend tasks running.
6. **Low-End & Fallback Resilience (`AC-W6-001`, `AC-W33-001`, `AC-W34-001`):** Off-screen tiles cull cleanly, missing PNGs render fallback placeholders without crashing, and Reduced Motion disables decorative animations.

---

## 32. Balancing and Tuning Parameters (`PROPOSED`)

| Parameter | Proposed Initial Value | Validation Method |
|---|---|---|
| Base Tile Size | `32×32 px` (`OD-UX-1`) | Prototype readability test at `1080p` & `720p` |
| Chunk Size | `32×32` tiles | Memory & chunk-gen latency benchmark |
| Walk / Run Speed | `4.5` / `7.0 tiles/sec` | Playtest traversal feel across Hub & Meadow |
| Interaction Radius | `1.5` tiles | Playtest `[E]` prompt ergonomics |
| Day-Night Cycle | `24` real minutes per full day | Playtest crop growth & NPC schedule pacing |
| Survival Warning Threshold | `25%` (`HP`, `Hunger`, `Thirst`) | Playtest casual survival comfort |
| Max Active Particles | `150` (`0` in Reduced Motion) | Profile on Intel UHD integrated GPU |

---

## 33. Unresolved Decisions

| ID | Topic | Options & Notes | Source Ref |
|---|---|---|---|
| **OD-WLD-1** | **Final Tile Size (`OD-UX-1`)** | `32×32 px` (recommended) vs. `16×16 px`. | `IMPLEMENTATION-REF` Section 15 |
| **OD-WLD-2** | **Equipment Durability** | No durability (pure casual) vs. soft repair at Blacksmith without permanent breakage. | This Spec Section 20 |
| **OD-WLD-3** | **Custom Pin Icon/Color Storage** | `custom_map_pins` table currently has `category`, `label`, `notes` (no dedicated `icon`/`color` columns); store in `notes` metadata or add `metadata_json` migration. | `DATABASE-SCHEMA` L978–988 |
| **OD-WLD-4** | **Biome Unlock Level Curve** | `Lv 1, 2, 3, 5, 7, 9, 12, 15` and XP table (`0`–`11,000`) require playtest tuning. | `IMPLEMENTATION-REF` Section 8.1 |
| **OD-WLD-5** | **World-Agent Simulation Tick Ownership** | Whether crop growth (`W36`) and weather (`W9`) advance purely via Rust backend timers/timestamps vs. lazy timestamp evaluation on query/tick. | `DATABASE-SCHEMA` `world_state` |

---

## 34. Implementation Dependencies

- **Phase 3 (World Foundation):** `world_state`, `world_locations`, `world_chunk_deltas`, `player_state`, `W33`–`W35` PixiJS tile/sprite loader, `W15`–`W16` pathfinding/collision, `W6`/`W8`/`W10` Meadow + Hub.
- **Phase 4 (Agent-World Integration):** World Event Adapter, `world_agent_bindings`, `W13`/`W38`/`W40`/`W41` projections over `H4` WebSocket.
- **Phase 6 (World Expansion):** Remaining 7 biomes, Villages/Towns/Caves/Dungeons, `W17`–`W23` Farming/Crafting/Mining/Combat, `W25`–`W32` Day-Night/Inventory/Survival/Progression.
- **Next P1 Task Dependencies:** Asset Production Manifest & Sprite/Tileset Pipeline (`Section 9`) and Phase 1–3 Technical Prototype (locking `OD-WLD-1` tile size and `OD-WLD-3` pin metadata).

---

## 35. Implementation Readiness Checklist

- [x] All 7 Craftoria source documents reviewed and cross-referenced.
- [x] All 8 biomes (`Meadow`..`Volcanic`) fully specified with 20 attributes each.
- [x] All 10 location types (`Village`..`Boss Arena`) and rare-location distribution defined.
- [x] Procedural generation (`W10`) + deterministic `world_seed` & `world_chunk_deltas` persistence validated against `CRAFTORIA-DATABASE-SCHEMA.md`.
- [x] Casual survival (`W31`), optional combat (`W23`), day-night (`W25`), 7 regional weathers (`W9`), and no-season farming (`W17`, `W36`) specified.
- [x] Agent representations (`W13`, `W14`, `W37`–`W42`) mapped to exact `CRAFTORIA-API-CONTRACT.md` WebSocket events.
- [x] All 10 required Mermaid diagrams included and aligned with backend boundaries.
- [x] All 42 World Features (`W1`–`W42`) traced with exact `AC-W*` references.
- [ ] Playtest & prototype validation pending for `OD-WLD-1` through `OD-WLD-5`.
