# CRAFTORIA — AI-DRIVEN ASSET PRODUCTION SPECIFICATION

## 1. Document Overview & Source Verification

| Field | Value |
|---|---|
| **Product** | Craftoria (`U World. U Agents. U Quests.`) |
| **Document Title** | Craftoria AI-Driven Asset Production Specification |
| **Version / Status** | v1.0 — Implementation-Ready Asset Pipeline Specification |
| **Date** | 26 November 2026 |
| **Primary Strategy** | Original pixel-art asset creation from scratch via AI agents & provider-independent image-generation models (not third-party asset pack scraping) |
| **Source Documents Reviewed** | `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` (Section 9), `CRAFTORIA-FEATURE-CATALOG.md` (`J3`, `W33`–`W35`, `M5`, `M6`, `I3`, `I4`), `CRAFTORIA-FEATURE-SPECIFICATIONS.md`, `CRAFTORIA-UI-UX-SPECIFICATION.md`, `CRAFTORIA-WORLD-GAME-DESIGN.md`, `CRAFTORIA-WORLD-SIMULATION-DESIGN.md`, `CRAFTORIA-TECHNICAL-ARCHITECTURE.md`, `CRAFTORIA-FRONTEND-ARCHITECTURE.md`, `CRAFTORIA-AGENT-RUNTIME-DESIGN.md`, `CRAFTORIA-AGENT-WORLD-INTEGRATION.md`, `CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md`, `CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md` |
| **Code Inspection Note** | Repository currently contains Phase 0 specification documents only; no image-generation API integration code, scripts, or prototypes exist yet. |

---

## 2. Pipeline Architecture & System Components

Craftoria's asset pipeline operates as an asynchronous, agent-orchestrated production workflow (`M5` Batch / `M6` Pipeline) decoupled from the live game runtime:

```mermaid
flowchart LR
    CAT["Catalogs & Specs (NPC, Creature, World, UI)"] --> SPEC["1. Asset Spec & Dedupe Check"]
    SPEC --> PROMPT["2. Prompt Builder + Master References"]
    PROMPT --> GEN["3. Image Generation Engine (Provider-Independent)"]
    GEN --> POST["4. Deterministic Post-Processing (Pixel Grid, Alpha, BBox, Pack)"]
    POST --> QA["5. Automated Technical & AI Visual QA"]
    QA -->|Fail| QUAR["Quarantine + Retry / Edit"]
    QUAR --> PROMPT
    QA -->|Pass| REV["6. Developer Review & Approval (I3 Gate)"]
    REV -->|Approved| LIB["7. Production Asset Library + Manifest + PixiJS Import"]
```

| Component | Responsibility |
|---|---|
| **Asset Spec & Registry (`tools/assets` / `storage/`)** | Queries existing manifest to prevent duplicate generation; tracks `asset_id`, `version`, `status`, provenance. |
| **Master Reference Manager** | Stores & versions global/biome palettes, style sheets, and category reference images. |
| **Prompt Engineering System** | Combines global art direction, category templates, biome rules, and negative constraints. |
| **Image Generation Engine (`providers/`)** | Provider-agnostic adapter (`ImageGenAdapter` trait) supporting Gemini (`Nano Banana`), OpenAI-compatible, and custom endpoints (`I4` keys). |
| **Post-Processing Worker** | Decodes PNGs, removes backgrounds, aligns pixel grids, normalizes palettes, detects bounding boxes/anchors, packs sheets. |
| **Automated QA & Visual Evaluator** | Runs deterministic technical checks + advisory AI visual scoring; quarantines failures. |
| **Developer Approval & Importer** | Presents side-by-side & animation previews for mandatory human `I3` approval before registering into `assets/` bundles. |

---

## 3. Complete Asset Production Scope

Covers all **7 Craftoria visual asset categories**:

- **A. Characters & NPCs (`CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md`):** Player character, **36 Named NPCs**, **10 Generic Archetypes**, outfit variants, `48×48` portraits & expressions, held tools, 4-dir `idle`/`walk`/role `work` animations (`~288` sprite files in Phases 1–3).
- **B. Animals & Creatures (`CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md`):** **9 Domestic**, **16 Aquatic Fish**, **58 Biome Wildlife/Fantasy** across 8 biomes, **10 Hostile Monsters**, **4 Elites**, **5 Bosses** (`~535` sprite files in Phases 1–3) with behavior-specific animations (`idle`, `walk`, `fly`, `swim`, `attack`, `graze`).
- **C. Environment & 8 Biomes (`CRAFTORIA-WORLD-GAME-DESIGN.md`):** Terrain tiles (grass, dirt, sand, mud, snow, slate, basalt, ash), water/shoreline/waterfall tiles, biome transitions, trees/flora/crops, cliffs/rocks/natural formations, and biome-specific props across `Meadow`, `Forest`, `Coast`, `Swamp`, `Desert`, `Snowfield`, `Enchanted Forest`, and `Volcanic`.
- **D. Buildings & Structures:** Houses, shops, workshops, farms, ranches, blacksmiths, taverns/inns, Guild hall (`W14`), libraries, town halls, outposts, stables, caves (`W4`), mines (`W20`), ruins, dungeons (`W5`), boss arenas, secret locations (`W7`), interior tiles, and furniture.
- **E. Objects & Resources (`W28`, `W27`):** Wood, stone, ores, crystals, herbs, crops, crafting mats, food, potions, tools, weapons, armor, containers/chests (`W40` artifact chests), quest objects, and loot.
- **F. UI & Icons (`CRAFTORIA-UI-UX-SPECIFICATION.md`):** `16×16 px` inventory/equipment/item/resource/skill/quest/biome icons, map markers/pins, interaction `[E]` indicators, pixel-art HUD frames, dialogue boxes, survival bars (`W31`/`W32`), and achievement badges.
- **G. Animation & VFX:** Water ripples, fire/smoke, rain/snow/fog/lightning overlays, magic/combat impacts, explosions, day-night lighting tints, and creature/boss telegraphs (generated *only* for assets that require them).

---

## 4. Art Direction and Consistency

- **Visual Identity:** 2D top-down / 3/4 pixel art inspired by Stardew Valley's clarity, with Craftoria's own medium-detail fantasy identity.
- **Mandatory Style Rules:** Black (`#141218` or `#000000`) 1px outer outlines, medium contrast, consistent **upper-left lighting**, **no cast shadows**, clean pixel texture, controlled gradients, crisp pixel edges, nearest-neighbor scaling.
- **Dimension Separation (Never Force Everything into `32×32`):**
  - **Game Grid Base Tile:** `32×32 px` (`OD-UX-1`).
  - **Visible Sprite vs. Canvas:** Humanoid NPCs/Player target **`16×24 px` visible** centered on a **`32×32 px` canvas**; large animals/bosses use `48×32`, `48×48`, or `64×64`–`96×96 px` canvases; item/UI icons use **`16×16 px`**.
  - **Pivots & Hitboxes:** Bottom-center anchor `(canvas_w / 2, canvas_h - 1)` for Y-sorting; explicit `bounding_box` for `W16` collision; transparent RGBA backgrounds.

---

## 5. Master Visual Reference System

```mermaid
flowchart TB
    MADR["Master Art Direction Reference (Outline, Upper-Left Light, Pixel Density)"]
    PAL["Global Palette + 8 Biome Palettes"]
    CAT_REF["Category Refs (NPC 16x24, Creature, Terrain 32x32, Building, Icon 16x16)"]
    MADR & PAL & CAT_REF --> SELECT["Reference Selector (Checks Model Multi-Ref Capability)"]
    SELECT --> GEN["Image Generation Request"]
    MADR -.->|Version Bump| IMPACT["Impact Analysis Flags Dependent Assets for Review"]
```

- **Storage & Versioning:** Stored in `assets/references/<category>/` with semantic version (`v1.0.0`) and SHA-256 hash. Every generated asset records `reference_ids` + versions used.
- **Impact Analysis:** Updating a Master Reference or Biome Palette queries the asset registry by `reference_id` and flags dependent assets as `review_recommended` without silently overwriting approved production files.
- **Capability Awareness:** If a selected model does not support multiple reference images, the Reference Selector passes only the single highest-priority category reference + serialized palette hex constraints in the prompt.

---

## 6. Image Generation Engine

- **Provider-Independent Trait (`ImageGenAdapter`):**
  - Supports **Google Gemini (`Nano Banana` / Gemini Image models)** where available, **OpenAI-compatible image endpoints**, and **custom adapters** (e.g., local/remote Flux/SDXL).
  - **Capability Matrix:** Each adapter explicitly declares `{ max_reference_images, supports_inpaint_edit, supports_seed, supports_transparent_bg, max_resolution }`—the runtime never assumes unsupported API features.
  - **Security & Reliability (`I4`, `F8`, `K5`):** API keys resolved in-memory via `SecretManager` (`I4`) at call time only; bounded timeouts, exponential backoff retries, compatible-provider fallback, and `usage_records` (`K5`) cost/token logging per request.
- **Decoupled Stages:** `PromptBuilder` → `ReferenceResolver` → `ImageGenAdapter` → `ImageDecoder` → `PostProcessor` → `QaValidator` → `AssetStore`.

---

## 7. Prompt Engineering System

- **14 Reusable Category Templates:** `char_player`, `npc_humanoid`, `npc_portrait`, `animal_wildlife`, `creature_fantasy`, `monster`, `boss`, `terrain_tile`, `building`, `object_prop`, `item_icon`, `ui_element`, `anim_frame`, `vfx`.
- **Template Composition:** `[Global Art Direction] + [Category Layout & Canvas Rules] + [Biome Palette & Atmosphere] + [Individual Asset Identity] + [Reference Image Bindings] + [Negative Constraints: "no anti-aliasing, no blur, no cast shadows, no 3D render, no watermark"]`.
- **Modes Supported:** Single generation, `M5` batch variations, full regeneration, localized image editing (if `supports_inpaint_edit == true`), and individual animation frame generation. Every prompt + seed + model + ref hash is saved for reproducibility.

---

## 8. Image Post-Processing Pipeline

AI-generated images typically arrive at high resolution (e.g., `512×512` or `1024×1024`) with non-pixel-aligned edges or solid backgrounds. Craftoria runs a deterministic Rust/image-processing pipeline:

1. **Decode & Background Removal:** Decode PNG/WebP → strip solid/magenta/white background into clean RGBA alpha channel (checking border flood-fill so interior whites like eyes/shirts are preserved).
2. **Pixel Grid Alignment & Downsampling:** Detect effective pixel block size and downsample via **nearest-neighbor / mode-sampling** (`Lanczos`/`bilinear` strictly prohibited—never distort proportions or blur edges).
3. **Palette & Outline Normalization:** Snap stray anti-aliased fringe pixels to the nearest Biome/Global palette color (or transparent); verify 1px outer outline continuity.
4. **Dimension, Bounding Box & Anchor Assignment:** Center/align visible sprite onto exact target canvas (`32×32`, `48×48`, `16×16`, etc.), compute tight `bounding_box` from non-transparent pixels, and assign bottom-center `anchor`.
5. **Preview Generation:** Render `1×` + `4×` nearest-neighbor preview PNG + checkerboard transparency backdrop for developer review.
6. **Regenerate vs. Repair Rule:** Post-processing fixes *only* background transparency, minor fringe pixels (`< 5%`), canvas padding, and nearest-neighbor snapping. **Severe defects** (wrong pose/facing, broken proportions, missing limbs, cast shadows, non-pixel-art painterly style) trigger **quarantine + regeneration** rather than destructive resizing.

---

## 9. Automated QA and Visual Review

| Check Type | Checks Performed | Action on Failure |
|---|---|---|
| **Technical QA (12 Checks)** | File integrity/PNG decode, exact canvas dimensions, RGBA format, alpha transparency (no opaque background box), tight `bounding_box` within bounds, bottom-center alignment, uniform pixel density, spritesheet grid alignment, frame count consistency, complete manifest metadata, naming convention match, perceptual hash duplicate check. | **Hard Fail → Quarantine** (`assets/quarantine/<job_id>/`) + structured error report |
| **Visual QA (9 Checks — Automated + AI Vision `J2` Advisory)** | Craftoria style consistency, Biome/Global palette match (% colors in palette), black outline consistency, character/creature proportions, visual clarity at `1×`, category correctness, biome identity, character identity vs. reference, animation frame continuity. | **Advisory Flag** → Auto-retry (up to `max_retries`) or escalate to Developer Review |

- **Mandatory Human Gate (`I3`):** AI visual evaluation **never** auto-promotes assets to production. Approved assets require explicit developer approval (`POST /api/v1/approvals/{id}/decide` or Asset Review CLI/UI) before moving from `assets/staging/` to `assets/production/`.

---

## 10. Asset Library and Metadata Architecture

```text
assets/
├── references/             # Master Art Direction, Palettes, Category Refs
├── staging/                # Generated + Post-processed candidates awaiting QA/I3
├── quarantine/             # Failed QA assets + diagnostic reports
└── production/             # Approved, immutable versioned game assets
    ├── manifest.json       # Master Asset Registry (Section 9.4)
    ├── characters/         # Player & NPCs (hub/, village/, town/, outpost/, wandering/, portraits/)
    ├── creatures/          # domestic/, aquatic/, meadow/..volcanic/, monsters/, bosses/
    ├── biomes/             # meadow/..volcanic/ (tilesets, flora, rocks, props)
    ├── buildings/          # settlements/, dungeons/, interiors/
    ├── items/              # 16x16 icons & objects
    ├── ui/                 # HUD frames, markers, icons
    └── vfx/                # Weather, combat, magic overlays
```

- **Metadata & Provenance (`manifest.json` + SQLite):** Extends `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9.4 with `version`, `prompt_hash`, `prompt_template_id`, `reference_ids`, `provider_id`, `model_name`, `seed`, `bounding_box`, `anchor`, `qa_status`, `approval_id`, `import_status`, and `previous_version` (supporting rollback).
- **Deduplication:** Before generating, agents query `manifest.json` by `asset_id` and category/tags to reuse existing approved assets.

---

## 11. Spritesheet and Animation Pipeline

- **Frame-First Rule:** Image-generation models are **never** assumed to output pixel-perfect multi-frame sprite sheets in one shot. When needed, Craftoria generates individual frames (passing Frame 1 as reference to Frame 2..N for consistency), normalizes each frame deterministically, and packs them into a spritesheet `.png` + `.json` atlas.
- **Metadata:** Stores `frame_width`, `frame_height`, `frames` array, `frame_duration_ms` (`120–180 ms` `PROPOSED`), `loop: true | false`, and directional row mapping (`down`, `up`, `left`, `right`).
- **Preview:** Generates an animated GIF/WebP or HTML5 canvas loop preview in `staging/` for developer review.

---

## 12. Engine Integration (`apps/web/src/world/` & `world/`)

1. **Import & Validation:** Approved assets move to `assets/production/`, trigger atlas/bundle indexing (`Core UI`, `Player`, `Meadow`..`Volcanic`, `NPC`, `VFX`), and validate JSON schemas (`AC-W33-001`, `AC-W34-001`, `AC-W35-001`).
2. **Simulation & Physics Sync:** `bounding_box` and `anchor` feed `W16` Hitbox and PixiJS Y-sorting (`zIndex = pos_y`).
3. **Chunk Compatibility & Fallback:** PixiJS `world/assets.ts` lazy-loads biome bundles and renders a safe placeholder if any asset fails to load—never crashing World View or interrupting Agent Runtime.
4. **Rollback:** Reverting an asset version restores `previous_version` in `manifest.json` and rebuilds the affected bundle.

---

## 13. Agent Workflow

```mermaid
flowchart TB
    W1["1-3. Receive Request -> Read Catalog -> Check Duplicate in manifest.json"] --> W2["4-7. Build Spec -> Select Template & Refs -> Pick Provider"]
    W2 --> W3["8-11. Generate -> Post-Process -> Tech QA -> Visual Eval"]
    W3 -->|Fail| W4["12. Quarantine & Retry/Edit (Max 3)"]
    W4 --> W2
    W3 -->|Pass| W5["13-14. Generate Preview & Metadata -> Submit I3 Approval"]
    W5 -->|Approved| W6["15-16. Import to Production, Update Manifest & History"]
```

- **Job Controls (`M5`, `M6`, `M4`):** Supports batch queues, progress events (`task.progress_updated`), pause/resume (`F9`), and cancellation (`M4`).
- **Immutability Guard (`I1`, `I3`):** Agents can write only to `assets/staging/` and `assets/quarantine/`. Overwriting `assets/production/` requires explicit developer `I3` approval.

---

## 14. Security, Resource & Performance Considerations

- **Security (`CRAFTORIA-SECURITY-ARCHITECTURE.md`):** Provider keys via `I4` (`SecretManager`), `I6` canonical path confinement inside `assets/`, `I3` mandatory approval before production import, `I7` audit logging.
- **Low-End Hardware (`Intel Core i3-1115G4 / Intel UHD / ~8 GB RAM`):**
  - Image generation is offloaded to external cloud APIs (or optional remote GPU node)—**zero local GPU required**.
  - Post-processing runs lightweight CPU pixel operations with bounded concurrency (`max 2–4` parallel jobs, `PROPOSED`), rate-limit backoff (`F8`), and `K5` API cost tracking (`usage_records`).
  - Cloud-side async jobs persist state in SQLite (`F7`) so the user's laptop does not need to stay awake during long cloud generation batches (`PROPOSED` async polling/webhook).

---

## 15. Production Phases (0–7)

*(Note: Exact API costs and wall-clock durations depend on selected provider pricing and rate limits, and are not fabricated here.)*

| Phase | Scope & Deliverables | Dependencies | Estimated Assets | Completion & Acceptance Criteria |
|---|---|---|---|---|
| **Phase 0** | Master Art Direction Ref, Global + 8 Biome Palettes, 5 Category Refs | `IMPLEMENTATION-REF` Section 9 | ~20 ref files | Developer approves Master Refs; palette & outline rules locked |
| **Phase 1** | Player + 7 Hub NPCs + 6 Meadow NPCs + 3 Archetypes + Meadow tileset & Hub buildings | Phase 0 + `NPC-CATALOG` | ~180–220 files | All Phase 1 NPCs & Meadow tiles pass Tech/Visual QA & `I3` approval |
| **Phase 2** | 9 Domestic Animals + 8 Meadow Wildlife + 6 Fish + 3 Village NPCs + Core `W28` items/tools | Phase 1 + `CREATURE-CATALOG` | ~190–230 files | Rancher, Farmer, Fisher, and Meadow ecology complete |
| **Phase 3** | Remaining 7 Biomes (`Forest`..`Volcanic`) tilesets, flora, rocks & 50 biome wildlife/fantasy + 10 fish | Phase 2 | ~420–500 files | All 8 biomes visually distinct and passing palette/transition QA |
| **Phase 4** | Towns, Outposts, Caves, Mines, Ruins, Dungeons, Secret Areas, Interiors & Props | Phase 3 + `WORLD-GAME-DESIGN` | ~180–240 files | All 10 location types render cleanly with `W16` hitboxes |
| **Phase 5** | 10 Hostile Monsters, 4 Elites, 5 Bosses, Combat/Magic/Weather VFX | Phase 4 + `CREATURE-CATALOG` | ~220–280 files | All bosses & VFX pass animation continuity & `W23` integration |
| **Phase 6** | Full `16×16` UI/Item Icons, HUD Frames, Portraits (`48×48`), Markers | Phase 2–5 + `UI-UX-SPEC` | ~250–320 files | 100% UI/icon coverage matching `UI-UX-SPECIFICATION` |
| **Phase 7** | Atlas packing, `manifest.json` audit, PixiJS bundle perf & fallback verification | Phases 1–6 | Full Bundle | Zero missing refs; passes Intel UHD memory & `AC-W33`/`W34`/`W35` |

---

## 16. Acceptance Criteria

1. Provider-independent `ImageGenAdapter` generates original Craftoria pixel art without copying or downloading third-party packs.
2. Covers all 7 asset categories (`A`–`G`), all 8 biomes, 36 named NPCs + 10 archetypes, and 102 creature species.
3. Master References + Biome Palettes enforce black outlines, upper-left lighting, no cast shadows, and consistent pixel density.
4. Post-processing aligns pixel grids via nearest-neighbor without distorting proportions; severe defects regenerate instead of stretching.
5. All 12 technical and 9 visual QA checks run before staging; failed assets quarantine and never enter `assets/production/` silently.
6. Mandatory `I3` developer approval gates every production import; versions, prompts, refs, and rollback history persist in `manifest.json`.
7. Deterministic frame-by-frame assembly produces aligned spritesheets + `.json` metadata integrated with PixiJS lazy bundles (`AC-W33-001`..`AC-W35-001`).

---

## 17. Risks & Unresolved Decisions

### Risks
- **Model Style Drift Across Batches:** Mitigated by pinning Master Reference hashes, palette snapping, and `J2` visual similarity checks.
- **Unaligned Multi-Frame Sheets from Raw Models:** Mitigated by generating frames individually and packing deterministically (Section 11).

### Unresolved Decisions
- `OD-AST-1`: Primary default image-generation provider/model (`Gemini Nano Banana` vs. OpenAI/Flux adapter) once API benchmarks are run.
- `OD-AST-2`: Exact portrait size (`48×48 px` vs `64×64 px`, `OD-NPC-1`) and base tile size (`32×32 px` vs `16×16 px`, `OD-UX-1`).
- `OD-AST-3`: Whether localized inpaint editing uses provider APIs directly or regenerates full frames with Frame 1 reference.
