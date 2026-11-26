# CRAFTORIA — WILDLIFE AND CREATURE CATALOG

## 1. Document Overview & Source Verification

| Field | Value |
|---|---|
| **Product** | Craftoria (`U World. U Agents. U Quests.`) |
| **Document Title** | Craftoria Wildlife and Creature Catalog |
| **Version / Status** | v1.0 — Implementation-Ready Ecological & Creature Specification |
| **Date** | 26 November 2026 |
| **World Scope** | Single-Player Hybrid Open World (8 Biomes, Day-Night Cycle, 7 Regional Weathers, No Seasons) |
| **Source Documents Reviewed** | `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` (Section 9), `CRAFTORIA-FEATURE-CATALOG.md` (`W1`–`W42`), `CRAFTORIA-FEATURE-SPECIFICATIONS.md`, `CRAFTORIA-DATABASE-SCHEMA.md` (`world_entities`, `inventory_items`), `CRAFTORIA-UI-UX-SPECIFICATION.md`, `CRAFTORIA-WORLD-GAME-DESIGN.md`, `CRAFTORIA-WORLD-SIMULATION-DESIGN.md` |
| **Unavailable Document** | `CRAFTORIA-ASSET-PRODUCTION-SPECIFICATION.md` does not exist in the repository. Shared art and technical standards are derived from `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9 and the established project baseline. |

### Core Design Rules
- **Ecological Separation:** Domestic animals are strictly separated from wild fauna; fantasy creatures are strictly separated from real-world wildlife; hostile monsters/elites/bosses are documented separately from ordinary wildlife.
- **Casual & Optional:** Combat (`W23`) and taming/capture proposals remain optional and never interrupt or gate AI agent execution (`AC-W23-001`, `AC-W30-001`).

---

## 2. Shared Art & Technical Standards

- **Art Direction:** Cozy 2D top-down / 3/4 pixel art (Stardew Valley clarity, original Craftoria identity). Medium detail, black outlines, medium contrast, upper-left lighting, **no cast shadows**, crisp pixel edges, nearest-neighbor scaling.
- **Canvas & Pivot Standards (`PROPOSED`):**
  - Small critters/insects/fish (`Butterfly`, `Mouse`, `Frog`, `Trout`): `16×16 px` canvas (`10×10`–`14×14` visible), anchor `(8, 15)`.
  - Medium mammals/birds (`Rabbit`, `Fox`, `Chicken`, `Duck`, `Dog`, `Cat`, `Owl`): `24×24 px` or `32×32 px` canvas, anchor bottom-center.
  - Large wildlife/livestock (`Deer`, `Cow`, `Horse`, `Bear`, `Reindeer`, `Crocodile`): `48×32 px` or `48×48 px` canvas, anchor bottom-center.
  - Bosses (`boss_*`): `64×64 px` to `96×96 px` canvas, anchor bottom-center.
- **Format:** `.png` spritesheets + `.json` animation metadata (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9.4).

---

## 3. Creature Classification (10 Categories)

1. **Wild Mammals** | 2. **Wild Birds** | 3. **Reptiles and Amphibians** | 4. **Insects and Small Creatures** | 5. **Aquatic Animals (Fish)** | 6. **Domestic Animals** | 7. **Fantasy Creatures** | 8. **Hostile Monsters** | 9. **Elite Creatures** | 10. **Boss Creatures**

---

## 4. Ecological Consistency & Behavior Profiles

### 4.1 Ecological Rules
- **Settlement vs. Wild:** `Dog`, `Cat`, `Chicken`, `Cow`, `Sheep`, `Goat`, `Pig`, `Horse`, `Duck` spawn **only** around Hub/Villages/Ranches (`npc_rancher`). Wolves (`Forest`, `Snowfield`) are wild predators—never domestic.
- **Habitat Fidelity:** `Sea Turtle`/`Seal` stay on `Coast`; `Arctic*` stay in `Snowfield`; `Fennec Fox`/`Scorpion` stay in `Desert`; `Cave Bat`/`Forest Bat` stay in Caves/night forests; `Mountain Goat`/`Rock Goat` stay on rocky slopes; `Firefly`/`Glow Moth` are nocturnal.
- **Population Caps:** Max `6–10` ambient critters per active chunk; off-screen AI pauses (`Dormant`).

### 4.2 Reusable Behavior Profiles (12 Profiles)

| Profile | Simulation Behavior |
|---|---|
| `Passive` | Wanders slowly, grazes/idles; ignores player |
| `Curious` | Approaches player slightly (`2–3` tiles), then pauses |
| `Timid` | Flees rapidly (`1.8×` speed) if player enters `3`-tile radius |
| `Territorial` | Warns if player lingers `< 3` tiles; chases briefly (`6` tiles) |
| `Defensive` | Passive unless attacked; retaliates if struck |
| `Predatory` | Hunts smaller prey (e.g., Fox→Rabbit, Wolf→Deer) or attacks player if hostile |
| `Nocturnal` | Active `19:00–05:30` only; hides/despawns by day |
| `Swarming` | Spawns in tight `3–5` clusters (insects, small fish) |
| `Aquatic` | Restricted to `Water` tiles; caught via Fishing Rod (`W27`) |
| `Flying` | Ignores ground collision; perches on trees/rocks occasionally |
| `Domestic` | Follows simple barn/pasture waypoints; interacts for petting/produce (`npc_rancher`) |
| `Magical` | Emits subtle particle/light aura; teleports/blinks short range when startled |

---

## 5. Domestic Animals (9 Species — Settlements & Ranches Only)

| ID | Name | Habitat | Active / Weather | Behavior | Produce / Drops & Interactions | Assets & Anim |
|---|---|---|---|---|---|---|
| `animal_domestic_chicken` | Chicken | Hub/Village Coop | Day; shelters in Rain | `Domestic` | Eggs (daily coop); pet/feed | `24×24`, `idle`, `walk`, `peck` |
| `animal_domestic_cow` | Cow | Meadow Ranch | Day; barn in Storm | `Domestic` | Milk (bucket); pet/feed | `48×32`, `idle`, `walk`, `graze` |
| `animal_domestic_sheep` | Sheep | Meadow Ranch | Day | `Domestic` | Wool (shears); pet/feed | `32×32`, `idle`, `walk`, `graze` |
| `animal_domestic_goat` | Goat | Village/Outpost Pen | Day | `Domestic` | Goat milk; pet/feed | `32×32`, `idle`, `walk`, `graze` |
| `animal_domestic_pig` | Pig | Meadow Ranch | Day | `Domestic` | Truffles/food mats; pet/feed | `32×32`, `idle`, `walk`, `root` |
| `animal_domestic_horse` | Horse | Hub/Town Stable | Day | `Domestic` | Optional mount (`PROPOSED`); pet/feed | `48×48`, `idle`, `walk`, `trot` |
| `animal_domestic_dog` | Dog | Hub/Village Houses | Day/Evening | `Domestic` / `Curious` | Companion bark/follow (`PROPOSED`); pet | `32×32`, `idle`, `walk`, `sit` |
| `animal_domestic_cat` | Cat | Hub/Village/Town | Day/Night | `Domestic` | Companion purr/nap; pet | `24×24`, `idle`, `walk`, `sleep` |
| `animal_domestic_duck` | Duck | Village Pond | Day; likes Rain | `Domestic` / `Aquatic` | Duck eggs/feathers; feed | `24×24`, `idle`, `walk`, `swim` |

---

## 6. Aquatic Creatures / Fish (16 Species — Fishing `W27` + `npc_fisher`)

All fish use `Aquatic` behavior, are restricted to matching `Water` tiles, and yield their corresponding `W28` fish item for `npc_cook_baker` / `npc_fisher`:

| Water Type | Species (`fish_<zone>_<name>`) | Active Time & Weather | Rarity | Assets (`16×16` icon + `24×24` swim shadow) |
|---|---|---|---|---|
| **River** (`Meadow`/`Forest`) | `fish_river_trout` (Trout), `fish_river_salmon` (Salmon), `fish_river_eel` (Freshwater Eel — Night/Rain) | Trout/Salmon: Day; Eel: Night/Rain | Common / Uncommon | `swim`, `icon` |
| **Lake** (`Meadow`/`Forest`) | `fish_lake_carp` (Carp), `fish_lake_bass` (Bass), `fish_lake_catfish` (Catfish — Rain/Dusk) | Day / Dusk | Common | `swim`, `icon` |
| **Sea** (`Coast`) | `fish_sea_tuna` (Tuna), `fish_sea_sardine` (Sardine — `Swarming`), `fish_sea_cod` (Cod) | Day; Tuna deeper water | Common / Uncommon | `swim`, `icon` |
| **Swamp** (`Swamp`) | `fish_swamp_mudfish` (Mudfish), `fish_swamp_eel` (Swamp Eel), `fish_swamp_catfish` (Swamp Catfish) | All day; Fog/Rain bonus | Common / Uncommon | `swim`, `icon` |
| **Oasis** (`Desert`) | `fish_oasis_carp` (Desert Carp), `fish_oasis_fish` (Oasis Fish) | Day | Uncommon | `swim`, `icon` |
| **Cold Water** (`Snowfield`) | `fish_cold_arctic_char` (Arctic Char), `fish_cold_ice_fish` (Ice Fish) | Day; Snow bonus | Uncommon / Rare | `swim`, `icon` |

---

## 7. Wildlife & Fantasy Creatures by Biome (58 Species)

*(Note: Hostile wolves, cave bats, scorpions, etc. have both ecological entries and combat stats in Section 8 where hostile.)*

### 7.1 Meadow (8 Species — Wildlife)
- `animal_meadow_rabbit` (Rabbit — `Wild Mammal`, `Timid`, Day, grass/clover, flees; drops Fiber/Food if hunted, `24×24` `idle/hop/flee`).
- `animal_meadow_red_fox` (Red Fox — `Wild Mammal`, `Timid`/`Predatory` on rabbits/mice, Dusk/Night, `32×32` `idle/walk/pounce`).
- `animal_meadow_deer` (Deer — `Wild Mammal`, `Timid`, Day, forest edge, `48×48` `idle/walk/flee/graze`).
- `animal_meadow_field_mouse` (Field Mouse — `Wild Mammal`, `Timid`, Day/Dusk, tall grass, `16×16` `idle/scurry`).
- `animal_meadow_hedgehog` (Hedgehog — `Wild Mammal`, `Defensive`, Dusk/Night, bushes, curls up, `16×16` `idle/walk/curl`).
- `animal_meadow_pheasant` (Pheasant — `Wild Bird`, `Timid`, Day, fields, `24×24` `idle/walk/fly`).
- `animal_meadow_crow` (Crow — `Wild Bird`, `Curious`, Day, near farms, `24×24` `idle/fly`).
- `animal_meadow_butterfly` (Butterfly — `Insect`, `Flying`, Sunny Day only, flowers, `16×16` `fly`).

### 7.2 Forest (9 Species — Wildlife)
- `animal_forest_wild_boar` (Wild Boar — `Wild Mammal`, `Territorial`, Day/Dusk, drops Meat/Hide, `32×32` `idle/walk/charge`).
- `animal_forest_squirrel` (Squirrel — `Wild Mammal`, `Timid`, Day, near Oak/Pine trees, `16×16` `idle/scurry`).
- `animal_forest_badger` (Badger — `Wild Mammal`, `Defensive`, Dusk/Night, burrows, `24×24` `idle/walk`).
- `animal_forest_wolf` (Wolf — `Wild Mammal`, `Predatory` [also Hostile Monster at Night/pack], Night/Dusk, `32×32` `idle/walk/run/attack`).
- `animal_forest_brown_bear` (Brown Bear — `Wild Mammal`, `Territorial` [Defensive unless provoked], Day, near rivers, `48×48` `idle/walk/swipe`).
- `animal_forest_owl` (Owl — `Wild Bird`, `Nocturnal` / `Flying`, Night, tree perches, `24×24` `idle/fly`).
- `animal_forest_woodpecker` (Woodpecker — `Wild Bird`, `Flying`, Day, tree trunks, `16×16` `peck/fly`).
- `animal_forest_raccoon` (Raccoon — `Wild Mammal`, `Curious`/`Nocturnal`, Night, forest edge, `24×24` `idle/walk`).
- `animal_forest_bat` (Forest Bat — `Wild Mammal`, `Nocturnal` / `Flying`, Night & Caves `W4`, `16×16` `fly`).

### 7.3 Coast (7 Species — Wildlife)
- `animal_coast_seagull` (Seagull — `Wild Bird`, `Flying`/`Curious`, Day, beaches, `24×24` `idle/fly`).
- `animal_coast_crab` (Crab — `Reptile/Amphibian` [Crustacean], `Timid`/`Defensive`, Day, wet sand, `16×16` `idle/scuttle`).
- `animal_coast_sea_turtle` (Sea Turtle — `Reptile/Amphibian`, `Passive`, Day, shoreline/shallow water, `32×32` `walk/swim`).
- `animal_coast_seal` (Seal — `Wild Mammal`, `Passive`/`Aquatic`, Day, rocks/shore, `32×24` `idle/slide/swim`).
- `animal_coast_sea_otter` (Sea Otter — `Wild Mammal`, `Curious`/`Aquatic`, Day, coves, `24×24` `idle/swim`).
- `animal_coast_pelican` (Pelican — `Wild Bird`, `Flying`, Day, piers/water, `32×32` `idle/fly`).
- `animal_coast_starfish` (Starfish — `Aquatic`/Shore critter, `Passive`, All day, tidepools, `16×16` `idle`).

### 7.4 Swamp (8 Species — Wildlife)
- `animal_swamp_frog` (Frog — `Reptile/Amphibian`, `Timid`, Rain/Dusk, lilypads, `16×16` `idle/jump`).
- `animal_swamp_toad` (Toad — `Reptile/Amphibian`, `Passive`, Night/Rain, mud, `16×16` `idle/hop`).
- `animal_swamp_heron` (Heron — `Wild Bird`, `Timid`, Day, shallows, `32×32` `idle/walk/fly`).
- `animal_swamp_crocodile` (Crocodile — `Reptile/Amphibian`, `Territorial`/`Predatory`, Day/Night, bog water, `48×32` `idle/swim/lunge`).
- `animal_swamp_water_snake` (Water Snake — `Reptile/Amphibian`, `Timid`/`Defensive`, Day, reeds, `24×24` `slither/swim`).
- `animal_swamp_dragonfly` (Dragonfly — `Insect`, `Flying`, Day/Clear, reeds, `16×16` `fly`).
- `animal_swamp_mosquito` (Mosquito — `Insect`, `Swarming`/`Flying`, Dusk/Night, stagnant pools, `16×16` `fly`).
- `animal_swamp_firefly` (Firefly — `Insect`, `Nocturnal`/`Flying`, Night only, glowing aura, `16×16` `fly_glow`).

### 7.5 Desert (7 Species — Wildlife)
- `animal_desert_fennec_fox` (Fennec Fox — `Wild Mammal`, `Timid`/`Nocturnal`, Dusk/Night, dunes, `24×24` `idle/walk/flee`).
- `animal_desert_jerboa` (Jerboa — `Wild Mammal`, `Timid`, Night, sand, `16×16` `idle/hop`).
- `animal_desert_lizard` (Desert Lizard — `Reptile/Amphibian`, `Timid`, Sunny Day, sandstone, `24×16` `idle/scurry`).
- `animal_desert_snake` (Desert Snake — `Reptile/Amphibian`, `Defensive`, Dusk/Heatwave, rocks, `24×24` `idle/slither/strike`).
- `animal_desert_scorpion` (Scorpion — `Insect`/Arachnid, `Defensive`/`Territorial`, Night/Caves, drops Venom Gland, `24×24` `idle/walk/sting`).
- `animal_desert_vulture` (Vulture — `Wild Bird`, `Flying`, Day, canyons, `32×32` `fly/perch`).
- `animal_desert_beetle` (Desert Beetle — `Insect`, `Passive`, Day, dunes, `16×16` `walk`).

### 7.6 Snowfield (6 Species — Wildlife)
- `animal_snow_arctic_fox` (Arctic Fox — `Wild Mammal`, `Timid`, Day/Night, snow, `32×24` `idle/walk/flee`).
- `animal_snow_arctic_hare` (Arctic Hare — `Wild Mammal`, `Timid`, Day, snowdrifts, `24×24` `idle/hop`).
- `animal_snow_reindeer` (Reindeer — `Wild Mammal`, `Passive`/`Timid`, Day, tundra herds, `48×48` `idle/walk/graze`).
- `animal_snow_owl` (Snowy Owl — `Wild Bird`, `Flying`/`Nocturnal`, Dusk/Night, pines, `24×24` `idle/fly`).
- `animal_snow_arctic_wolf` (Arctic Wolf — `Wild Mammal`, `Predatory`, Night/Snowstorm, `32×32` `idle/walk/attack`).
- `animal_snow_mountain_goat` (Mountain Goat — `Wild Mammal`, `Defensive`, Day, **rocky slopes/cliffs only**, `32×32` `idle/walk/climb`).

### 7.7 Enchanted Forest (7 Species — Fantasy Creatures)
*(Explicitly classified as **Fantasy Creatures**, distinct from real-world wildlife)*:
- `fantasy_enchanted_spirit_fox` (Spirit Fox — `Fantasy Creature`, `Curious`/`Magical`, Night/Fog, translucent tail glow, `32×32` `idle/walk/blink`).
- `fantasy_enchanted_moon_deer` (Moon Deer — `Fantasy Creature`, `Timid`/`Magical`, Night, glowing antlers, `48×48` `idle/walk/graze`).
- `fantasy_enchanted_glow_moth` (Glow Moth — `Fantasy Creature` [Magical Insect], `Nocturnal`/`Flying`, Night, `16×16` `fly_glow`).
- `fantasy_enchanted_moon_owl` (Moon Owl — `Fantasy Creature`, `Nocturnal`/`Flying`, Night, silver feathers, `24×24` `idle/fly`).
- `fantasy_enchanted_forest_wisp` (Forest Wisp — `Fantasy Creature`, `Magical`/`Curious`, Night/Fog, floating orb, `24×24` `float/pulse`).
- `fantasy_enchanted_mushroom_sprite` (Mushroom Sprite — `Fantasy Creature`, `Timid`/`Magical`, Rain/Dusk, drops Glow Spores, `24×24` `idle/hop/hide`).
- `fantasy_enchanted_crystal_butterfly` (Crystal Butterfly — `Fantasy Creature`, `Flying`/`Magical`, Clear/Fog, prism wings, `16×16` `fly`).

### 7.8 Volcanic (6 Species — Wildlife & Fantasy Creatures)
- `creature_volcanic_ash_lizard` (Ash Lizard — `Reptile/Amphibian` [Volcanic-adapted], `Defensive`, Day, basalt/ash, `24×24` `idle/scurry/bite`).
- `creature_volcanic_fire_salamander` (Fire Salamander — `Fantasy Creature`, `Defensive`/`Magical`, Heatwave/Lava edge, `32×24` `idle/walk/flare`).
- `creature_volcanic_ember_beetle` (Ember Beetle — `Fantasy Creature`, `Passive`/`Magical`, Ash plains, glowing shell, `16×16` `walk/glow`).
- `animal_volcanic_cave_bat` (Cave Bat — `Wild Mammal`, `Nocturnal`/`Flying`, **Caves & Volcanic fissures**, `16×16` `fly`).
- `animal_volcanic_vulture` (Volcanic Vulture — `Wild Bird`, `Flying`, Day, high ridges, `32×32` `fly/perch`).
- `animal_volcanic_rock_goat` (Rock Goat — `Wild Mammal`, `Defensive`, Day, **basalt cliffs**, `32×32` `idle/walk`).

---

## 8. Hostile Monsters, Elite Creatures, and Bosses (`W23`, `W12`)

Strictly separated from ordinary passive/ambient wildlife. Targeted by `npc_bounty_hunter` quests (`W23` optional combat):

### 8.1 Hostile Monsters (10 Types)

| ID | Name | Biome / Location | Tier & Role | Attack Pattern & Detection (`PROPOSED`) | Weakness / Resistance | Drops (`W28` / `W22`) |
|---|---|---|---|---|---|---|
| `monster_slime` | Slime | Meadow outskirts, Coast, Caves | Tier 1 Skirmisher | Short hop lunge; `4`-tile detect | Weak: Physical; Res: None | Gel, Fiber |
| `monster_goblin` | Goblin | Forest Ruins, Caves | Tier 2 Melee/Flanker | Quick slash; `5`-tile detect | Weak: Iron+; Res: None | Scrap Ore, Wood, Coins |
| `monster_skeleton` | Skeleton | Ruins, Dungeons, Snowfield Night | Tier 2–3 Melee/Archer | Bone strike / arrow; `6`-tile | Weak: Blunt/Light; Res: Cold | Bone, Ancient Relic |
| `monster_spider` | Cave/Swamp Spider | Caves, Swamp, Dungeons | Tier 2 Ambush | Web slow + bite; `5`-tile | Weak: Fire; Res: Poison | Silk, Venom |
| `monster_swamp_creature` | Bog Lurker | Swamp, Swamp Dungeon | Tier 3 Bruiser | Poison splash + slam; `5`-tile | Weak: Fire; Res: Poison | Bog Iron, Alchemy Herb |
| `monster_desert_stalker` | Sand Stalker | Desert Ruins, Desert Dungeon | Tier 3 Striker | Burrow lunge; `6`-tile | Weak: Water/Ice; Res: Heat | Sun Crystal, Chitin |
| `monster_snow_wraith` | Frost Stalker | Snowfield Night, Ice Dungeon | Tier 4 Caster/Melee | Frost bolt + chill; `6`-tile | Weak: Fire; Res: Cold | Frost Crystal, Ice Shard |
| `monster_enchanted_guardian` | Arcane Sentinel | Enchanted Ruins & Dungeon | Tier 4 Construct | Mana pulse + sweep; `6`-tile | Weak: Heavy Melee; Res: Magic | Starlight Ore, Mana Shard |
| `monster_volcanic_golem` | Magma Golem | Volcanic, Obsidian Mine, Dungeon | Tier 5 Tank | Ground slam + ember toss; `5`-tile | Weak: Ice/Water; Res: Fire | Obsidian, Fire Crystal |
| `monster_cave_bat_aggressive` | Bloodwing Bat | Deep Caves & Dungeons | Tier 2–3 Flier | Swoop dive; `6`-tile | Weak: Ranged/Sweep | Bat Wing |

### 8.2 Elite Creatures (4 Rare Dungeon/Biome Variants)
- `elite_alpha_wolf` (`Forest`/`Snowfield` Night — pack leader), `elite_ancient_skeleton` (`Ruins`/`Dungeon`), `elite_obsidian_golem` (`Volcanic` Mine), `elite_arcane_stag` (`Enchanted Forest` Dungeon). Higher HP (`2.5×`), glowing outline/aura, guaranteed rare `W22` loot drop.

### 8.3 Boss Creatures (5 Optional Boss Arena Encounters — Not Every Biome)

Consistent with `CRAFTORIA-WORLD-GAME-DESIGN.md` Section 4.1, **Meadow, Forest, and Coast have NO Boss Arenas** (welcoming starter/mid biomes). Bosses reside strictly in the 5 Dungeon Boss Arenas:

| Boss ID | Name & Title | Biome / Arena | Phases & Mechanics (`PROPOSED`) | Rewards (`W22`, `W29`, Cosmetics) |
|---|---|---|---|---|
| `boss_swamp_mire_hydra` | **Vilemaw, Mire Hydra** | `Swamp` Boss Arena | P1: Poison spit & tail sweep; P2 (`<50%`): Spawns Bog Lurker adds + puddle rings | Bog Crown cosmetic, Alchemy Chest, `W29` XP |
| `boss_desert_sand_titan` | **Khamsin, Sandstone Colossus** | `Desert` Boss Arena | P1: Shockwave slam; P2: Sandstorm dash + falling sandstone telegraphs | Sunforged Relic, Gold/Sun Crystals, `W29` XP |
| `boss_snow_frost_monarch` | **Boreal, Frost Monarch** | `Snowfield` Boss Arena | P1: Ice lance volleys; P2: Blizzard nova (uses Arena braziers for warmth) | Frostcloak cosmetic, Silver/Frost Chest, `W29` XP |
| `boss_enchanted_thorn_weaver` | **Sylphira, Thorn Weaver** | `Enchanted Forest` Boss Arena | P1: Root snare telegraphs + wisp orbs; P2: Teleporting arcane beams | Starlight Mantle, Mana Crystals, `W29` XP |
| `boss_volcanic_magma_wyrm` | **Pyroth, Magma Wyrm** | `Volcanic` Boss Arena | P1: Lava breath cone + tail slam; P2: Magma fissure eruptions + armored scales | Obsidian Trophy, Endgame Gear Mat, `W29` XP |

---

## 9. Animal and Creature Asset Requirements

Not every creature needs every animation—only animations matching its behavior:

| Category | Mandatory Animations | Optional / Behavior-Specific | Canvas & Pivot |
|---|---|---|---|
| **Domestic Animals (9)** | `idle`, `walk` (4-dir or 2-dir flip) | `graze`/`peck`, `sleep` (Cat/Dog), `swim` (Duck) | `24×24`–`48×48 px`, bottom-center |
| **Aquatic Fish (16)** | `swim` (2-frame silhouette) + `16×16` item icon | Splash particle on catch | `24×24` swim / `16×16` icon |
| **Small Wildlife & Insects** | `idle` / `fly` / `hop` | `flee`, `fly_glow` (Firefly, Glow Moth) | `16×16`–`24×24 px` |
| **Large Wildlife & Predators** | `idle`, `walk` (4-dir), `flee` or `attack` | `graze`, `swim` (Crocodile/Seal) | `32×32`–`48×48 px` |
| **Hostile Monsters & Elites** | `idle`, `walk`, `attack`, `hurt`, `defeat` | `burrow`/`cast` | `32×32`–`48×48 px` |
| **Bosses (5)** | `idle`, `move`, `attack_p1`, `attack_p2`, `hurt`, `defeat` | Telegraph VFX (`16×16`–`32×32`) | `64×64`–`96×96 px`, bottom-center |

---

## 10. Asset Naming and Metadata Schema

- **Naming Convention:**
  - Wildlife: `animal_<biome>_<species>_<anim>.png` (e.g., `animal_forest_deer_idle.png`, `animal_swamp_frog_jump.png`)
  - Domestic: `animal_domestic_<species>_<anim>.png`
  - Fish: `fish_<water>_<species>_<icon|swim>.png`
  - Fantasy / Special: `fantasy_<biome>_<species>_<anim>.png` / `creature_volcanic_ash_lizard_attack.png`
  - Monsters / Elites / Bosses: `monster_<id>_<anim>.png`, `elite_<id>_<anim>.png`, `boss_<biome>_<boss_id>_phase_01.png`
- **Metadata Schema (extends `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9.4):**

```json
{
  "asset_id": "animal.forest.deer",
  "creature_id": "animal_forest_deer",
  "category": "wild_mammal",
  "origin": "real_world",
  "biome": "forest",
  "habitat": "woodland_clearing",
  "behavior_profile": "timid",
  "active_time": "day",
  "weather_pref": ["Clear", "Cloudy"],
  "file_path": "assets/creatures/forest/animal_forest_deer_sheet.png",
  "format": "png",
  "dimensions": { "canvas": "48x48", "visible": "32x34" },
  "bounding_box": { "x": 12, "y": 32, "w": 24, "h": 14 },
  "anchor": { "x": 24, "y": 47 },
  "animations": { "idle": 2, "walk": 8, "flee": 4, "graze": 3 },
  "spawn_rules": { "rarity": "common", "max_per_chunk": 3 },
  "drops": ["raw_hide", "venison"],
  "version": "0.1.0",
  "license": "CC-BY-4.0",
  "status": "required"
}
```

---

## 11. Asset Generation Plan (Phased Estimates)

| Phase | Scope | Unique Species | Animation Sets | Sprite Files (`.png`) | Variants / Icons | Metadata Records |
|---|---|---:|---:|---:|---:|---:|
| **Phase 1: MVP** | 9 Domestic Animals + 8 Meadow Wildlife + 6 River/Lake Fish + 2 Starter Monsters (`Slime`, `Goblin`) | 25 | ~68 | ~115 | 20 | 25 |
| **Phase 2: Early Expansion** | 9 Forest Wildlife + 7 Coast Wildlife + 3 Sea Fish + 3 Mid Monsters (`Skeleton`, `Spider`, `Bloodwing Bat`) | 22 | ~64 | ~110 | 18 | 22 |
| **Phase 3: Full World** | Swamp (8), Desert (7), Snowfield (6), Enchanted (7), Volcanic (6) + 7 Remaining Fish + 5 Remaining Monsters + 4 Elites + 5 Bosses | 55 | ~176 | ~310 | 45 | 55 |
| **Phase 4: Future** | Rare color morphs (albino deer, spotted fox), extra pet animations, bonus dungeon elites | +8 | +20 | +36 | +24 | +8 |
| **Total (Phases 1–3)** | **9 Domestic + 16 Fish + 58 Biome Wildlife/Fantasy + 10 Monsters + 4 Elites + 5 Bosses** | **102** | **~308** | **~535** | **83** | **102** |

---

## 12. Cross-Document Consistency

- **NPCs (`CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md`):**
  - `npc_rancher` tends the 9 `animal_domestic_*` species (`Chicken`..`Duck`).
  - `npc_fisher` buys/quests for the 16 `fish_*` species across River, Lake, Sea, Swamp, Oasis, and Cold Water.
  - `npc_ranger` & `npc_field_researcher` reference non-lethal wildlife (`animal_*`, `fantasy_*`) and biome hazards.
  - `npc_bounty_hunter` issues optional `W23` combat bounties **only** for `monster_*`, `elite_*`, and `boss_*`.
- **Database & Gameplay:** Persisted in `world_entities` (`entity_type` in `'animal'`, `'monster'`, `'boss'`), drops enter `inventory_items` (`W28`), and combat defeat triggers Hub/Outpost recovery without touching backend AI tasks (`AC-W23-001`).

---

## 13. Unresolved Decisions & Assumptions

- `OD-CRE-1`: Whether `Horse` mounting (`animal_domestic_horse`) and `Dog`/`Cat` following are included in Phase 6 or deferred to post-MVP (`PROPOSED` optional).
- `OD-CRE-2`: Whether hunting passive wildlife (e.g., `Rabbit`, `Deer`) is enabled by default or kept strictly non-lethal with drops coming from foraging/ranching/monsters (`PROPOSED`: keep casual foraging/ranching primary).
- `OD-CRE-3`: Exact fishing minigame timing vs. instant-catch accessibility toggle for `W27` Fishing Rod.
- **Assumption:** Every creature species obeys day/night (`W25`), regional weather (`W9`), and `Dormant` off-screen throttling (`WORLD-SIMULATION-DESIGN` Section 13) to protect Intel UHD / 8 GB RAM performance.
