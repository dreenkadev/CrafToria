# CRAFTORIA — NPC AND CHARACTER CATALOG

## 1. Document Overview & Source Verification

| Field | Value |
|---|---|
| **Product** | Craftoria (`U World. U Agents. U Quests.`) |
| **Document Title** | Craftoria NPC and Character Catalog |
| **Version / Status** | v1.0 — Implementation-Ready NPC & Character Specification |
| **Date** | 26 November 2026 |
| **World Scope** | Single-Player Hybrid Open World (8 Biomes, Day-Night Cycle, No Seasons) |
| **Source Documents Reviewed** | `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` (Section 9 Asset Production), `CRAFTORIA-FEATURE-CATALOG.md` (`W1`–`W42`), `CRAFTORIA-FEATURE-SPECIFICATIONS.md`, `CRAFTORIA-DATABASE-SCHEMA.md` (`world_entities`, `world_locations`, `quests`), `CRAFTORIA-UI-UX-SPECIFICATION.md`, `CRAFTORIA-WORLD-GAME-DESIGN.md`, `CRAFTORIA-WORLD-SIMULATION-DESIGN.md` |
| **Unavailable Document** | `CRAFTORIA-ASSET-PRODUCTION-SPECIFICATION.md` does not exist in the repository. All shared art and technical standards below are derived directly from `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9 and the established project baseline. |

### Core Design Rules
- **Agent-First Separation:** NPCs enrich world exploration, crafting, trading, and world quests (`W11`, `W21`). They **never** gate AI agent capabilities, permissions (`I1`–`I3`), or `W42` compute budgets.
- **Distinct Purposes:** Not every NPC is a quest giver; each character has a clear primary role (service, merchant, lore/informant, guard, or quest hub).
- **Cross-Catalog Consistency:** Livestock, fish, wildlife, and monster references use exact IDs from [CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md](./CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md).

---

## 2. Shared Art & Technical Standards

- **Art Direction:** Cozy 2D top-down / 3/4 pixel art inspired by Stardew Valley's visual clarity while maintaining Craftoria's own medium-detail fantasy identity. Black outlines, medium contrast, upper-left lighting, **no cast shadows**, clean pixel texture, controlled gradients, crisp pixel edges, nearest-neighbor integer scaling.
- **Base Dimensions:**
  - Base tile: `32×32 px` (`OD-UX-1` / `OD-WLD-1` provisional).
  - Standard humanoid NPC target: **`16×24 px` visible sprite** on a **`32×32 px` canvas** (pivot/anchor at bottom-center `(16, 31)` for Y-sorting and `W16` foot-hitbox `18×12 px`).
  - Item / prop icons: `16×16 px`.
  - Character portraits: **`48×48 px` or `64×64 px`** (`PROPOSED`, `1:1` square) with transparent or framed dialogue backdrop.
- **Format & Spritesheets:** `.png` spritesheets + `.json` frame/animation metadata (extending `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9.4 manifest).

---

## 3. NPC Classification (12 Categories)

1. **Main / Named NPCs** (All 36 roster characters)
2. **Settlement Residents** (Hub, Village, Town inhabitants)
3. **Professional NPCs** (Craftmaster, Carpenter, Blacksmith, Baker, Tailor, Engineer)
4. **Quest Givers** (Guild Master, Village Elder, Mayor, Bounty Hunter, Expedition Leader)
5. **Informants** (Archivist, Cartographer, Librarian, Innkeeper, Wandering Scholar)
6. **Merchants** (Merchant, General Trader, Traveling Merchant, Cook/Baker, Herbalist, Alchemist, Tailor)
7. **Service Providers** (Hub Keeper, Healer, Quartermaster, Banker, Courier)
8. **Guards and Rangers** (Village Guard, Ranger)
9. **Researchers and Scholars** (Archivist, Field Researcher, Wandering Scholar)
10. **Traveling NPCs** (Traveling Merchant, Wandering Scholar, Treasure Hunter)
11. **Special / Secret NPCs** (Mysterious Stranger)
12. **Generic Background NPCs** (10 reusable archetypes in Section 6)

---

## 4. Named NPC Roster Overview (36 Characters)

| Zone | Count | NPCs (`npc_<id>`) |
|---|---:|---|
| **Hub (`W8`)** | 7 | `npc_hub_keeper`, `npc_guild_master`, `npc_hub_merchant`, `npc_craftmaster`, `npc_archivist`, `npc_healer`, `npc_quartermaster` |
| **Village (`W2`)** | 9 | `npc_farmer`, `npc_rancher`, `npc_carpenter`, `npc_blacksmith`, `npc_cook_baker`, `npc_fisher`, `npc_herbalist`, `npc_village_guard`, `npc_village_elder` |
| **Town (`W3`)** | 12 | `npc_mayor`, `npc_innkeeper`, `npc_general_trader`, `npc_tailor`, `npc_alchemist`, `npc_engineer`, `npc_cartographer`, `npc_librarian`, `npc_courier`, `npc_banker`, `npc_bounty_hunter`, `npc_adventurer` |
| **Outpost** | 4 | `npc_ranger`, `npc_miner`, `npc_expedition_leader`, `npc_field_researcher` |
| **Wandering** | 4 | `npc_traveling_merchant`, `npc_wandering_scholar`, `npc_treasure_hunter`, `npc_mysterious_stranger` |

---

## 5. Individual Named NPC Specifications (1–36)

Every NPC below defines: **ID, Name, Role, Category, Primary Purpose, Personality, Background, Visual Identity (clothing, accessories, main colors, distinguishing features), Home/Workplace/Biome, Schedule (Day/Night), Player Interactions & Services, Quest/Lore/Merchant capabilities, Relationships, Unlocks, Dialogue Categories, Required Animations/Sprites/Portraits, and Metadata**.

### 5.1 Hub NPCs (1–7 — `Meadow`, Hub `W8`)

1. **`npc_hub_keeper` — Rowen Vance (Hub Keeper)**
   - **Category:** Service Provider / Main NPC | **Purpose:** Central Hub caretaker, resting/recovery host, storage steward.
   - **Personality & Background:** Warm, methodical former surveyor who helped build the Hub plaza (`W8`).
   - **Visual Identity:** Slate-blue tunic, brass keyring belt, leather apron, warm cream shirt (`#3B5978`, `#D9A441`, `#E8DFD1`), silver-streaked beard.
   - **Location & Schedule:** Home: Hub Cottage | Work: Hub Town Hall (`Meadow`). Day: Greets at Hub plaza (`06:00–19:00`); Evening: Tavern/Plaza (`19:00–22:00`); Night: Indoors resting.
   - **Services/Quests/Lore:** Hub storage access, casual `W31` rest/recovery; Tutorial quests; Hub history lore; no merchant shop. Relations: Coordinates with `npc_quartermaster` & `npc_guild_master`. Unlocked: Default.
   - **Dialogue:** `greeting`, `tutorial`, `hub_status`, `rest_offer`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `interact`; `npc_hub_keeper_portrait.png` (`neutral`, `happy`).

2. **`npc_guild_master` — Commander Kaelen Thorne (Guild Master)**
   - **Category:** Main NPC / Quest Giver | **Purpose:** Oversees the Guild Hall (`W14`) visual agent roster and main progression quest board.
   - **Personality & Background:** Crisp, encouraging tactician who bridges Craftoria's explorers and `W38` Workers.
   - **Visual Identity:** Forest-green cloak over brigandine vest, gold guild crest clasp (`#2D5A3C`, `#C89B3C`, `#2B2D35`), scarred eyebrow.
   - **Location & Schedule:** Home: Guild Quarters | Work: Guild Hall (`W14`, Hub). Day: Guild Board (`06:00–20:00`); Night: Guild Study.
   - **Services/Quests/Lore:** Visualizes `W14` roster (read-only mirror); Main Progression & Agent-Linked quests; Guild lore; no shop. Relations: Mentors `npc_adventurer`, `npc_bounty_hunter`. Unlocked: Default.
   - **Dialogue:** `greeting`, `quest_offer`, `guild_lore`, `agent_encouragement`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `interact`; `npc_guild_master_portrait.png` (`neutral`, `focused`, `proud`).

3. **`npc_hub_merchant` — Mira Solis (Merchant)**
   - **Category:** Merchant | **Purpose:** Sells starter tools, seeds, and basic `W28` supplies at the Hub.
   - **Personality & Background:** Cheerful, shrewd trader who keeps essential starter stock affordable.
   - **Visual Identity:** Terracotta vest, cream blouse, coin pouch, woven satchel (`#B85435`, `#F4EDE2`, `#7A5230`), braided auburn hair.
   - **Location & Schedule:** Home: Hub Loft | Work: Hub Market Stall. Day: Stall (`07:00–19:00`); Evening: Plaza (`19:00–21:30`); Night: Loft.
   - **Services/Quests/Lore:** Buys gathered surplus, sells starter seeds/food/basic tools; no quests; trade gossip. Relations: Buys crops from `npc_farmer`, supplies `npc_traveling_merchant`. Unlocked: Default.
   - **Dialogue:** `shop_open`, `buy_sell`, `market_rumor`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `work_stall`, `interact`; `npc_hub_merchant_portrait.png` (`neutral`, `happy`).

4. **`npc_craftmaster` — Bram Ironoak (Craftmaster)**
   - **Category:** Professional NPC | **Purpose:** Teaches `W18` crafting recipes and maintains Hub crafting stations.
   - **Personality & Background:** Patient, perfectionist artisan who delights in clean joints and sharp edges.
   - **Visual Identity:** Heavy ochre leather apron, rolled sleeves, brass calipers (`#9E6B32`, `#4A3728`, `#D4AF37`), thick spectacles.
   - **Location & Schedule:** Home: Hub Workshop | Work: Hub Crafting Plaza. Day: Workbench (`06:30–18:30`); Night: Workshop.
   - **Services/Quests/Lore:** Recipe unlocks & crafting tips; 1 introductory Crafting quest; material lore. Relations: Respects `npc_blacksmith` & `npc_carpenter`. Unlocked: Default.
   - **Dialogue:** `greeting`, `recipe_hint`, `craft_praise`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `work_craft`, `interact`; `npc_craftmaster_portrait.png` (`neutral`, `happy`).

5. **`npc_archivist` — Lyra Vellum (Archivist)**
   - **Category:** Researcher & Scholar / Informant | **Purpose:** Records world discoveries (`W24`), `W40` artifact lore, and biome ecology.
   - **Personality & Background:** Curious, soft-spoken historian obsessed with ancient ruins.
   - **Visual Identity:** Indigo scholar robe, parchment scroll tube, quill (`#374375`, `#EAE0CC`, `#8C6239`), round glasses, messy bun.
   - **Location & Schedule:** Home: Hub Archive | Work: Hub Archive Desk. Day: Desk (`08:00–20:00`); Night: Reading indoors.
   - **Services/Quests/Lore:** Discovery logbook & biome lore; Discovery quests (Ruins/`W7`); no shop. Relations: Shares notes with `npc_librarian` & `npc_wandering_scholar`. Unlocked: Default.
   - **Dialogue:** `lore_biome`, `discovery_reward`, `archive_note`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `work_read`, `interact`; `npc_archivist_portrait.png` (`neutral`, `curious`).

6. **`npc_healer` — Sister Elara Bloom (Healer)**
   - **Category:** Service Provider | **Purpose:** Restores `W31` HP/status effects and sells basic recovery tonics.
   - **Personality & Background:** Gentle, calm botanist-medicus trained in herbal salves.
   - **Visual Identity:** Sage-green cloak, white linen tunic, herb satchel (`#5E8B6A`, `#F5F7F2`, `#6E4B3A`), silver leaf hairpin.
   - **Location & Schedule:** Home: Hub Sanctuary | Work: Hub Infirmary. Day: Infirmary (`06:00–21:00`); Night: On-call indoors.
   - **Services/Quests/Lore:** Free/low-cost `W31` heal & status cure; sells basic healing potions; no quests; health/weather tips. Relations: Sources herbs from `npc_herbalist`. Unlocked: Default.
   - **Dialogue:** `heal_offer`, `survival_tip`, `shop_tonics`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `interact`; `npc_healer_portrait.png` (`neutral`, `gentle`).

7. **`npc_quartermaster` — Garrick Stone (Quartermaster)**
   - **Category:** Service Provider | **Purpose:** Manages Hub expedition packs (`W26` bag upgrades) and `W41` workspace supply visuals.
   - **Personality & Background:** Gruff, reliable logistics veteran who never misplaces a crate.
   - **Visual Identity:** Olive canvas coat, leather harness, clipboard (`#556B45`, `#6B4423`, `#C9B99B`), buzz-cut grey hair.
   - **Location & Schedule:** Home: Hub Depot | Work: Hub Supply Yard. Day: Supply Yard (`06:00–18:00`); Night: Depot.
   - **Services/Quests/Lore:** Inventory bag expansion (`W26`), storage chest upgrades; Supply quests; no shop. Relations: Works with `npc_hub_keeper`. Unlocked: Default.
   - **Dialogue:** `storage_info`, `supply_quest`, `logistics_quip`.
   - **Assets:** `idle` (4-dir), `walk` (4-dir), `work_inspect`, `interact`; `npc_quartermaster_portrait.png` (`neutral`, `stern`).

---

### 5.2 Village NPCs (8–16 — `Meadow`, `Forest`, `Coast` Villages `W2`)

8. **`npc_farmer` — Tomas Greenfurrow (Farmer)**
   - **Category:** Professional NPC / Quest Giver | **Purpose:** Teaches `W17` farming and sells common crop seeds.
   - **Personality & Background:** Cheerful, soil-stained optimist who wakes at dawn.
   - **Visual Identity:** Straw hat, denim overalls, plaid shirt (`#D8B86A`, `#48688C`, `#A84A3A`), sun-tanned smile.
   - **Location & Schedule:** `Meadow` Village Farm. Day: Tending plots (`05:30–18:00`); Evening: Village Square; Night: Farmhouse.
   - **Services/Quests/Lore:** Sells starter/vegetable seeds, buys crops; Farming tutorial & harvest quests; crop watering tips (`W36`). Relations: Married/partnered with `npc_rancher` (neighboring farm). Unlocked: Default.
   - **Assets:** `idle`, `walk`, `work_farm`, `interact`; `npc_farmer_portrait.png`.

9. **`npc_rancher` — Clara Pasture (Rancher)**
   - **Category:** Professional NPC / Merchant | **Purpose:** Cares for domestic livestock (`animal_domestic_*`) and sells animal products/feed.
   - **Personality & Background:** Energetic, affectionate toward `Chicken`, `Cow`, `Sheep`, `Goat`, `Pig`, `Horse`, `Duck`, `Dog`, `Cat`.
   - **Visual Identity:** Burgundy flannel, leather boots, wide-brim hat (`#8E3B46`, `#5C3D2E`, `#C4A46B`), freckled cheeks.
   - **Location & Schedule:** `Meadow` Village Ranch. Day: Pasture (`06:00–18:30`); Night: Barn/House.
   - **Services/Quests/Lore:** Sells livestock feed, milk, wool, eggs; Ranching quests; animal care lore. Relations: Supplies `npc_cook_baker` & `npc_tailor`. Unlocked: Default.
   - **Assets:** `idle`, `walk`, `work_tend`, `interact`; `npc_rancher_portrait.png`.

10. **`npc_carpenter` — Owen Timberwright (Carpenter)**
    - **Category:** Professional NPC | **Purpose:** Builds/repairs wooden structures and sells timber/furniture recipes.
    - **Personality & Background:** Quiet, thoughtful woodworker who knows every oak in Meadow and Forest.
    - **Visual Identity:** Tan work shirt, tool belt with saw, sawdust-dusted cap (`#C8A27A`, `#4F4A45`, `#7D5A3C`).
    - **Location & Schedule:** `Forest` Village Mill. Day: Sawmill (`07:00–18:00`); Night: Cabin.
    - **Services/Quests/Lore:** Sells wood/planks & station kits; Woodcutting/bridge repair quests. Relations: Collaborates with `npc_craftmaster`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_saw`, `interact`; `npc_carpenter_portrait.png`.

11. **`npc_blacksmith` — Torin Forgeheart (Blacksmith)**
    - **Category:** Professional NPC / Service Provider | **Purpose:** Upgrades `W27` Pickaxes, Axes, Weapons, and Armor; smelts ores.
    - **Personality & Background:** Booming laugh, steady hammer arm, proud of clean tempering.
    - **Visual Identity:** Charred leather apron, bare muscular forearms, soot-smudged face, braided beard (`#3A322E`, `#D96B27`, `#7A7D85`).
    - **Location & Schedule:** `Meadow` Village Forge (and Town Forge). Day: Anvil (`07:00–19:00`); Evening: Tavern/Outside; Night: Forge Quarters.
    - **Services/Quests/Lore:** Tool/armor upgrades (`W27`), soft gear repair; Ore-smelting quest; sells coal/ingots. Relations: Sources ore from `npc_miner`. Unlocked: Default.
    - **Assets:** `idle`, `walk`, `work_hammer`, `interact`; `npc_blacksmith_portrait.png`.

12. **`npc_cook_baker` — Pippa Hearthstone (Cook / Baker)**
    - **Category:** Merchant / Professional NPC | **Purpose:** Sells cooked meals for `W31` Hunger/HP recovery and teaches cooking recipes (`W18`).
    - **Personality & Background:** Warm, chatty baker whose ovens scent the entire Village square.
    - **Visual Identity:** White chef apron, flour-dusted cheeks, terracotta scarf, wooden spoon (`#F7F4EE`, `#C96444`, `#8B5E3C`).
    - **Location & Schedule:** `Meadow` Village Bakery. Day: Kitchen/Counter (`06:00–19:00`); Night: Upstairs.
    - **Services/Quests/Lore:** Sells bread, stews, pies; Cooking quests; local village gossip. Relations: Buys produce from `npc_farmer` & `npc_rancher`. Unlocked: Default.
    - **Assets:** `idle`, `walk`, `work_cook`, `interact`; `npc_cook_baker_portrait.png`.

13. **`npc_fisher` — Barnaby Tidehook (Fisher)**
    - **Category:** Professional NPC / Merchant | **Purpose:** Teaches fishing mechanics, sells rods/bait, and buys aquatic catches (`fish_*`).
    - **Personality & Background:** Weather-beaten angler with tall tales about `Sea` and `River` catches.
    - **Visual Identity:** Yellow/navy oilskin vest, bucket hat, fishing rod (`#D4A037`, `#2D4561`, `#8A9BA8`), white stubble.
    - **Location & Schedule:** `Coast` Village Pier (also visits Meadow river). Day: Pier (`05:30–17:30`); Evening: Tavern; Night: Boathouse.
    - **Services/Quests/Lore:** Sells Fishing Rod (`W27`) & bait; Fishing quests (`Trout`, `Salmon`, `Tuna`); water habitat lore. Relations: Sells fish to `npc_cook_baker`. Unlocked: Coast (`Lv 3`) / Meadow pier.
    - **Assets:** `idle`, `walk`, `work_fish`, `interact`; `npc_fisher_portrait.png`.

14. **`npc_herbalist` — Willow Moss (Herbalist)**
    - **Category:** Merchant / Informant | **Purpose:** Sells plant/swamp remedies, resistance teas, and identifies wild flora.
    - **Personality & Background:** Serene gatherer who speaks softly to mushrooms and ferns.
    - **Visual Identity:** Moss-green shawl, woven basket, flower crown (`#4F7350`, `#B59461`, `#D88CA8`).
    - **Location & Schedule:** `Forest` Village Glade. Day: Herb Garden (`07:00–18:00`); Night: Cottage.
    - **Services/Quests/Lore:** Sells antidotes & basic resistance herbs; Gathering quests; flora lore. Relations: Supplies `npc_healer` & `npc_alchemist`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_gather`, `interact`; `npc_herbalist_portrait.png`.

15. **`npc_village_guard` — Corin Shieldwatch (Village Guard)**
    - **Category:** Guard & Ranger | **Purpose:** Patrols Village perimeter, warns players about night/biome hazards, and gives basic combat tips.
    - **Personality & Background:** Dutiful, observant sentinel who prefers peace over bloodshed.
    - **Visual Identity:** Steel-blue tabard, leather pauldrons, spear (`#3D5A73`, `#6D4C3D`, `#A6B1BA`).
    - **Location & Schedule:** `Meadow` Village Gate. Day: Gate watch (`06:00–18:00`); Night: Torch patrol (`18:00–06:00`).
    - **Services/Quests/Lore:** Safety tips & optional combat tutorial; no shop; minor patrol quests. Relations: Reports threats to `npc_bounty_hunter`. Unlocked: Default.
    - **Assets:** `idle`, `walk`, `work_patrol`, `interact`; `npc_village_guard_portrait.png`.

16. **`npc_village_elder` — Elder Maeve Oakhaven (Village Elder)**
    - **Category:** Quest Giver / Informant | **Purpose:** Provides regional lore, Village milestone quests, and biome guidance.
    - **Personality & Background:** Wise, patient storyteller who remembers the founding of all 8 biome roads.
    - **Visual Identity:** Plum wool shawl, carved oak staff, silver braided hair (`#6B4468`, `#6E4B32`, `#D8DCE0`).
    - **Location & Schedule:** `Meadow` Village Square. Day: Bench/Square (`08:00–18:00`); Night: Elder House.
    - **Services/Quests/Lore:** Main Village & Biome-introduction quests; deep regional lore; no shop. Relations: Respected by all Village NPCs. Unlocked: Default.
    - **Assets:** `idle`, `walk`, `interact`; `npc_village_elder_portrait.png`.

---

### 5.3 Town NPCs (17–28 — `Forest`, `Coast`, `Desert` Towns `W3`)

17. **`npc_mayor` — Alistair Sterling (Mayor)**
    - **Category:** Quest Giver / Settlement Resident | **Purpose:** Oversees Town (`W3`) civic projects and regional milestone quests.
    - **Personality & Background:** Dignified, civic-minded administrator proud of Town infrastructure.
    - **Visual Identity:** Navy tailcoat, gold pocket-watch chain, top hat (`#243652`, `#D4AF37`, `#32343A`).
    - **Location & Schedule:** `Forest` Town Hall. Day: Town Hall (`08:00–17:00`); Evening: Plaza; Night: Manor.
    - **Services/Quests/Lore:** Town improvement quests & civic achievements; Town lore; no shop. Relations: Works with `npc_banker` & `npc_engineer`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `interact`; `npc_mayor_portrait.png`.

18. **`npc_innkeeper` — Greta Embermug (Innkeeper)**
    - **Category:** Service Provider / Informant | **Purpose:** Provides Town rest/recovery (`W31`), warm meals, and regional rumors.
    - **Personality & Background:** Boisterous, hospitable host who knows every traveler's story.
    - **Visual Identity:** Amber apron, burgundy dress, mug prop (`#C98A3C`, `#7A2E3A`, `#E6D5B8`).
    - **Location & Schedule:** `Forest` Town Tavern. Day: Counter (`07:00–23:00`); Night: Tavern Upstairs (`23:00–07:00`).
    - **Services/Quests/Lore:** Full `W31` rest/recovery, sells drinks/stews; Rumor & Secret Area (`W7`) hints. Relations: Hosts `npc_adventurer`, `npc_bounty_hunter`, `npc_traveling_merchant`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_serve`, `interact`; `npc_innkeeper_portrait.png`.

19. **`npc_general_trader` — Cedric Fairscale (General Trader)**
    - **Category:** Merchant | **Purpose:** Mid-tier Town general store selling broader crafting supplies, lamps, and flasks.
    - **Personality & Background:** Fair, detail-oriented merchant with neatly stacked shelves.
    - **Visual Identity:** Teal waistcoat, crisp white shirt, spectacles (`#2E6F73`, `#F0F2F5`, `#6B5344`).
    - **Location & Schedule:** `Forest` Town Market. Day: Shop (`07:30–19:30`); Night: Backroom.
    - **Services/Quests/Lore:** Buys/sells general `W28` goods & water flasks; no quests; trade pricing tips. Relations: Competes amicably with `npc_traveling_merchant`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_stall`, `interact`; `npc_general_trader_portrait.png`.

20. **`npc_tailor` — Seraphina Loom (Tailor)**
    - **Category:** Professional NPC / Merchant | **Purpose:** Crafts/sells weather-resistant clothing (`W27` Cold/Heat coats) and player cosmetics (`player_progression.cosmetics_json`).
    - **Personality & Background:** Expressive, fashion-forward weaver obsessed with biome-appropriate fabrics.
    - **Visual Identity:** Violet vest, measuring tape around neck, pincushion wrist (`#6D4B8C`, `#E6C245`, `#D9D2C5`).
    - **Location & Schedule:** `Coast` / `Forest` Town Boutique. Day: Loom (`08:00–18:30`); Night: Loft.
    - **Services/Quests/Lore:** Sells cosmetics & weather clothing (`W27`); Wool/fiber quests. Relations: Buys wool from `npc_rancher`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_sew`, `interact`; `npc_tailor_portrait.png`.

21. **`npc_alchemist` — Vespera Crucible (Alchemist)**
    - **Category:** Professional NPC / Merchant | **Purpose:** Brews/sells advanced potions (Heat/Cold/Poison resistance, `W32` Mana tonics).
    - **Personality & Background:** Eccentric, sparkling-eyed chemist fascinated by Swamp and Enchanted reagents.
    - **Visual Identity:** Deep-purple coat, brass goggles, glowing vial belt (`#482E63`, `#C89B3C`, `#4DD2B8`).
    - **Location & Schedule:** `Forest` Town Lab. Day: Alembic (`09:00–21:00`); Night: Lab Study.
    - **Services/Quests/Lore:** Sells resistance & mana potions; Alchemy reagent quests (`Swamp`/`Enchanted Forest`); reagent lore. Relations: Buys herbs from `npc_herbalist`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_brew`, `interact`; `npc_alchemist_portrait.png`.

22. **`npc_engineer` — Nikola Gearhart (Engineer)**
    - **Category:** Professional NPC | **Purpose:** Builds advanced Town mechanisms, Minecart/lantern upgrades, and `W37` automation visual props.
    - **Personality & Background:** Fast-talking tinkerer who sketches contraptions on every spare napkin.
    - **Visual Identity:** Khaki mechanic coat, welding goggles on forehead, wrench (`#8F7D5B`, `#3A3D45`, `#D97736`).
    - **Location & Schedule:** `Desert` / `Forest` Town Workshop. Day: Forge/Bench (`08:00–19:00`); Night: Workshop.
    - **Services/Quests/Lore:** Lantern/tool gadget recipes; Ore & crystal collection quests; mechanical lore. Relations: Works with `npc_blacksmith` & `npc_mayor`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_tinker`, `interact`; `npc_engineer_portrait.png`.

23. **`npc_cartographer` — Orin Compass (Cartographer)**
    - **Category:** Informant / Service Provider | **Purpose:** Explains `W24` World Map, sells regional map reveals/pin packs, and tracks exploration milestones.
    - **Personality & Background:** Methodical, adventurous mapmaker who measures every coastline.
    - **Visual Identity:** Tan explorer jacket, rolled map tube, brass compass (`#A88454`, `#3D5A45`, `#D4AF37`).
    - **Location & Schedule:** `Coast` / `Forest` Town Map House. Day: Drafting table (`08:00–18:00`); Night: Inn/Home.
    - **Services/Quests/Lore:** Exploration rewards & map hints; Discovery quests; biome boundary lore. Relations: Trades notes with `npc_archivist` & `npc_ranger`. Unlocked: Coast (`Lv 3`) / Town.
    - **Assets:** `idle`, `walk`, `work_read`, `interact`; `npc_cartographer_portrait.png`.

24. **`npc_librarian` — Helena Folio (Librarian)**
    - **Category:** Informant / Researcher & Scholar | **Purpose:** Curates Town Library lore books covering history, monsters, and ancient Ruins.
    - **Personality & Background:** Crisp, fiercely protective of rare volumes, secretly kind to curious explorers.
    - **Visual Identity:** Burgundy cardigan, pleated skirt, reading glasses (`#7D323E`, `#2E2E38`, `#EADFD0`).
    - **Location & Schedule:** `Forest` Town Library. Day: Stacks (`08:30–19:30`); Night: Study.
    - **Services/Quests/Lore:** Monster & Boss lore entries (`W12`); Book-recovery quests from Ruins; no shop. Relations: Corresponds with `npc_archivist`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_read`, `interact`; `npc_librarian_portrait.png`.

25. **`npc_courier` — Finn Swiftfoot (Courier)**
    - **Category:** Service Provider | **Purpose:** Delivers regional world mail/packages between Hub, Villages, and Towns.
    - **Personality & Background:** Cheerful, restless sprinter who knows every shortcut.
    - **Visual Identity:** Bright crimson messenger cap, satchel, light boots (`#C94038`, `#5A4230`, `#E8E2D5`).
    - **Location & Schedule:** `Forest` Town Post (walks roads between Town & Village by day). Day: Route (`06:30–18:00`); Night: Town Post.
    - **Services/Quests/Lore:** Delivery quests between settlements; travel-route tips; no shop. Relations: Knows every settlement NPC. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `work_run`, `interact`; `npc_courier_portrait.png`.

26. **`npc_banker` — Aurelia Vault (Banker)**
    - **Category:** Service Provider | **Purpose:** Manages Town Vault storage expansion and world-currency exchange.
    - **Personality & Background:** Poised, razor-sharp ledger keeper who values clarity and trust.
    - **Visual Identity:** Charcoal vest, emerald cravat, ledger book (`#2D3138`, `#2B6E4E`, `#E5D7B8`).
    - **Location & Schedule:** `Desert` / `Forest` Town Bank. Day: Counter (`08:00–17:00`); Night: Vault Residence.
    - **Services/Quests/Lore:** Shared Town/Hub vault access (`W26`); no quests; trade valuation tips. Relations: Advises `npc_mayor`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `interact`; `npc_banker_portrait.png`.

27. **`npc_bounty_hunter` — Dax Ironjaw (Bounty Hunter)**
    - **Category:** Quest Giver / Guards & Rangers | **Purpose:** Issues optional combat bounties (`W23`) targeting hostile **Monsters & Elites** (never passive wildlife).
    - **Personality & Background:** Stoic, pragmatic tracker who respects preparation over recklessness.
    - **Visual Identity:** Dark slate duster, scarred cheek, crossbow/blade sheath (`#363B42`, `#6E352C`, `#9FA6B0`).
    - **Location & Schedule:** `Forest` Town Tavern / Gate. Day: Bounty Board (`09:00–19:00`); Night: Tavern.
    - **Services/Quests/Lore:** Optional Monster/Boss bounty quests; enemy weakness tips; no shop. Relations: Works with `npc_village_guard` & `npc_adventurer`. Unlocked: Swamp (`Lv 5`) / Town.
    - **Assets:** `idle`, `walk`, `interact`; `npc_bounty_hunter_portrait.png`.

28. **`npc_adventurer` — Kira Dawnblade (Adventurer)**
    - **Category:** Quest Giver / Settlement Resident | **Purpose:** Shares Dungeon (`W5`) & Boss Arena (`W12`) tips and optional challenge quests.
    - **Personality & Background:** Spirited, competitive, yet generous with survival advice.
    - **Visual Identity:** Teal cloak, leather armor, compass belt (`#2E7D7B`, `#6B442A`, `#D9A441`).
    - **Location & Schedule:** `Forest` Town Tavern / Outskirts. Day: Courtyard (`08:00–18:00`); Night: Tavern.
    - **Services/Quests/Lore:** Optional Dungeon/Ruins quests; Boss preparation lore; no shop. Relations: Friendly rival to `npc_bounty_hunter`. Unlocked: Forest (`Lv 2`).
    - **Assets:** `idle`, `walk`, `interact`; `npc_adventurer_portrait.png`.

---

### 5.4 Outpost NPCs (29–32 — `Swamp`, `Desert`, `Snowfield`, `Enchanted Forest`, `Volcanic` Outposts)

29. **`npc_ranger` — Sylvan Pinewatch (Ranger)**
    - **Category:** Guards & Rangers / Informant | **Purpose:** Guides wildlife/biome safety (`W1`), tracks regional hazards, and issues wildlife-observation quests (non-lethal).
    - **Personality & Background:** Calm, observant tracker fluent in animal tracks and weather shifts.
    - **Visual Identity:** Camo-olive hooded cloak, quiver, wooden bow (`#4A613D`, `#5E432C`, `#C4B38A`).
    - **Location & Schedule:** `Swamp` / `Snowfield` Outpost. Day: Perimeter patrol (`06:00–19:00`); Night: Campfire.
    - **Services/Quests/Lore:** Wildlife & weather hazard tips; Non-lethal wildlife discovery quests; no shop. Relations: Coordinates with `npc_field_researcher`. Unlocked: Swamp (`Lv 5`).
    - **Assets:** `idle`, `walk`, `work_patrol`, `interact`; `npc_ranger_portrait.png`.

30. **`npc_miner` — Dorek Deepvein (Miner)**
    - **Category:** Professional NPC / Merchant | **Purpose:** Stationed near Caves (`W4`) & Mines (`W20`), sells pickaxe consumables/torches and gives mining quests.
    - **Personality & Background:** Cheerful, dust-covered veteran who knows every ore vein by sound.
    - **Visual Identity:** Brass headlamp helmet, heavy canvas vest, pickaxe (`#D4AF37`, `#6D5B47`, `#383C42`).
    - **Location & Schedule:** `Snowfield` / `Volcanic` Outpost & Mine Mouth. Day: Mine entrance (`06:00–18:00`); Night: Outpost Tent.
    - **Services/Quests/Lore:** Sells torches & mining snacks; Ore/crystal mining quests; cave safety tips. Relations: Supplies `npc_blacksmith`. Unlocked: Forest (`Lv 2`) / Outpost.
    - **Assets:** `idle`, `walk`, `work_mine`, `interact`; `npc_miner_portrait.png`.

31. **`npc_expedition_leader` — Captain Astrid Vale (Expedition Leader)**
    - **Category:** Quest Giver | **Purpose:** Coordinates high-level biome Outpost expeditions (`Desert`, `Snowfield`, `Volcanic`).
    - **Personality & Background:** Decisive, level-headed commander focused on gear readiness.
    - **Visual Identity:** Fur-trimmed expedition parka/coat, brass spyglass (`#8C4A32`, `#E6DFD3`, `#C89B3C`).
    - **Location & Schedule:** `Desert` / `Snowfield` / `Volcanic` Outpost Tent. Day: Map Table (`07:00–19:00`); Night: Tent.
    - **Services/Quests/Lore:** High-biome survival & Ruins quests; Resistance gear reminders; no shop. Relations: Leads `npc_ranger` & `npc_field_researcher`. Unlocked: Desert (`Lv 7`).
    - **Assets:** `idle`, `walk`, `work_inspect`, `interact`; `npc_expedition_leader_portrait.png`.

32. **`npc_field_researcher` — Dr. Milo Reed (Field Researcher)**
    - **Category:** Researcher & Scholar | **Purpose:** Catalogs biome flora, fauna (`animal_*`), and `Enchanted Forest` / `Volcanic` anomalies.
    - **Personality & Background:** Enthusiastic, slightly absentminded naturalist carrying field notebooks.
    - **Visual Identity:** Khaki field vest, magnifying glass, specimen jar (`#B59D72`, `#4D664A`, `#79B8D1`).
    - **Location & Schedule:** `Enchanted Forest` / `Swamp` Outpost. Day: Field camp (`07:00–19:00`); Night: Tent desk.
    - **Services/Quests/Lore:** Creature discovery & flora sample quests; ecological lore; no shop. Relations: Sends findings to `npc_archivist`. Unlocked: Swamp (`Lv 5`).
    - **Assets:** `idle`, `walk`, `work_read`, `interact`; `npc_field_researcher_portrait.png`.

---

### 5.5 Wandering NPCs (33–36)

33. **`npc_traveling_merchant` — Barnaby Caravan (Traveling Merchant)**
    - **Category:** Traveling NPC / Merchant | **Purpose:** Appears on rotating days at Hub/Villages/Outposts selling rare biome seeds, cosmetics, and rotating curios.
    - **Personality & Background:** Flamboyant, friendly nomad with a bell-adorned pack.
    - **Visual Identity:** Crimson/gold patchwork cloak, oversized backpack, lantern (`#A8383B`, `#D9A441`, `#5C4028`).
    - **Location & Schedule:** Rotates across `Meadow` Hub, `Coast` Village, `Desert` Town (`08:00–20:00` on active days; camps off-road at night).
    - **Services/Quests/Lore:** Rotating rare goods & cosmetics; no quests; far-biome rumors. Relations: Trades with `npc_hub_merchant`. Unlocked: Default.
    - **Assets:** `idle`, `walk`, `work_stall`, `interact`; `npc_traveling_merchant_portrait.png`.

34. **`npc_wandering_scholar` — Sage Solon (Wandering Scholar)**
    - **Category:** Traveling NPC / Researcher & Scholar | **Purpose:** Appears near Ruins across biomes to share deep world lore and Secret Area (`W7`) clues.
    - **Personality & Background:** Contemplative, gentle philosopher fascinated by ancient stonework.
    - **Visual Identity:** Slate-indigo travel cloak, carved walking staff, hood (`#3E4E6E`, `#7C5C3E`, `#DCE0E6`).
    - **Location & Schedule:** Near `Ruins` (`Meadow`, `Swamp`, `Desert`, `Enchanted Forest`). Active Day/Dusk.
    - **Services/Quests/Lore:** Ruins & `W7` Secret Area riddles/hints; 1 optional lore quest; no shop. Relations: Mentor to `npc_archivist`. Unlocked: Default.
    - **Assets:** `idle`, `walk`, `work_read`, `interact`; `npc_wandering_scholar_portrait.png`.

35. **`npc_treasure_hunter` — Pip Goldspark (Treasure Hunter)**
    - **Category:** Traveling NPC / Informant | **Purpose:** Sells treasure maps / rare Pin coordinates and trades ancient relics found in Caves & Ruins.
    - **Personality & Background:** Cheeky, sharp-eyed prospector always one step ahead of traps.
    - **Visual Identity:** Tan leather vest, red bandana, shovel/coil of rope (`#8C5D38`, `#B83B3B`, `#C9B58C`).
    - **Location & Schedule:** Rotates near `Coast` Cove, `Desert` Ruins, `Mine` entrances (`09:00–20:00`).
    - **Services/Quests/Lore:** Sells treasure map pins (`W24`) & buys relics; Treasure quests. Relations: Rival/friend to `npc_adventurer`. Unlocked: Coast (`Lv 3`).
    - **Assets:** `idle`, `walk`, `interact`; `npc_treasure_hunter_portrait.png`.

36. **`npc_mysterious_stranger` — "Vesper" (Mysterious Stranger)**
    - **Category:** Special / Secret NPC | **Purpose:** Appears rarely at night or inside `Enchanted Forest` / `Secret Area` (`W7`), offering cryptic lore and rare cosmetic/world-skill rewards.
    - **Personality & Background:** Enigmatic, polite observer who speaks in calm, memorable metaphors.
    - **Visual Identity:** Midnight-violet hooded cloak, glowing silver mask/trim (`#231F36`, `#C8D0E0`, `#7E57C2`).
    - **Location & Schedule:** Night (`20:00–04:00`) at Secret Areas (`W7`) or `Enchanted Forest` shrines.
    - **Services/Quests/Lore:** Rare secret quest & unique cosmetic unlock; cryptic world lore; no shop. Relations: Unaffiliated. Unlocked: Discovery (`W7` / `Lv 12`).
    - **Assets:** `idle`, `walk`, `interact`; `npc_mysterious_stranger_portrait.png`.

---

## 6. Generic NPC Archetypes (10 Reusable Background Archetypes)

Generic NPCs populate Hubs, Villages, Towns, and Outposts without duplicating Named NPC silhouettes or outfits:

| # | Archetype ID | Visual Base & Outfit/Color Variants | Props & Spawn Locations | Daily Activities & Animations | Reuse Rules |
|---:|---|---|---|---|---|
| 1 | `arch_villager` | Simple tunic/dress; 4 hair styles × 4 muted earth/pastel palettes | Basket/broom; `Meadow`/`Forest`/`Coast` Villages | Stroll plazas, sit on benches, chat; `idle`, `walk` | Max `4` per Village |
| 2 | `arch_town_resident` | Tailored coat/vest; 4 hats/scarves × 4 urban palettes | Parcel/book; `Forest`/`Coast`/`Desert` Towns | Shop browsing, plaza walking; `idle`, `walk` | Max `6` per Town |
| 3 | `arch_farmer` | Overalls/sunhat (no straw-hat clone of `npc_farmer`); 3 palettes | Watering can/hoe; Village farm edges | Tend background plots; `idle`, `walk`, `work_farm` | Max `2` per Village |
| 4 | `arch_merchant_assistant` | Apron + rolled sleeves; 3 shopkeeper palettes | Crate/clipboard; Town Market stalls | Stock crates beside stalls; `idle`, `walk`, `work_stall` | Max `2` per Town |
| 5 | `arch_guard` | Standard helmet/spear (simpler than `npc_village_guard`) | Spear/lantern; Town/Village gates | Gate watch & evening patrol; `idle`, `walk`, `work_patrol` | Max `2–4` per settlement |
| 6 | `arch_miner` | Canvas overalls + cap (distinct from `npc_miner` brass helm) | Pickaxe/lantern; Mine mouths & Outposts | Cart pushing, resting; `idle`, `walk`, `work_mine` | Max `2` per Mine/Outpost |
| 7 | `arch_fisher` | Rolled trousers + vest; 3 coastal palettes | Bucket/net; Coast docks | Dock idle, net mending; `idle`, `walk`, `work_fish` | Max `2` per Coast Village |
| 8 | `arch_adventurer` | Leather cloak + pack; 3 travel palettes | Bedroll/staff; Town Tavern & Guild (`W14`) | Rest at tavern, inspect boards; `idle`, `walk` | Max `3` in Tavern/Guild |
| 9 | `arch_researcher` | Linen coat + satchel; 3 muted scholar palettes | Notebook; Outposts & Town Library | Observe surroundings, jot notes; `idle`, `walk`, `work_read` | Max `2` per Outpost/Library |
| 10 | `arch_ranch_worker` | Boots + flannel vest; 3 barn palettes | Hayfork/bucket; Meadow Ranch | Feed livestock, haul hay; `idle`, `walk`, `work_tend` | Max `2` per Ranch |

---

## 7. NPC Behavior and Simulation

- **Schedules (`world_state.world_time_minutes`):** NPCs follow differentiated 3-phase schedules (not identical):
  - *Early Risers (`05:30–18:00`)*: Farmer, Fisher, Miner, Rancher.
  - *Standard Business (`07:00/08:00–19:00`)*: Merchants, Craftmaster, Blacksmith, Mayor, Banker.
  - *Night / Late Shift*: Innkeeper (`07:00–23:00`), Village Guard (`18:00–06:00` torch patrol), Mysterious Stranger (`20:00–04:00`).
- **Pathfinding & Movement (`W15`, `W16`):** Bounded A* (`256` steps/tick) between schedule waypoints; pauses (`Dormant`) when player is `> 2` chunks away (`WORLD-SIMULATION-DESIGN` Section 13).
- **Interaction Range & Triggers:** `1.5` tile radius (`[E]` or click) pauses NPC movement, faces player, and opens Dialogue / Shop / Quest UI (`POST /api/v1/world/actions`).
- **Weather & Night Reactions:** During `Rain` or `Thunderstorm`, outdoor Villagers/Traders seek awnings or move indoors early (except Guards, Rangers, Fisher). On `world_state` hazard/emergency, Guards stay at gates while civilians retreat indoors.
- **Persistence (`world_entities`):** `id`, `location_id`, `area_id`, `entity_type = 'npc'`, `name`, `pos_x`, `pos_y`, `state_json` (current schedule phase, dialogue flags, merchant stock seed).

---

## 8. NPC Asset Production Requirements

| Asset Type | Mandatory For | Optional / Role-Specific | Frame & Dimension Standard |
|---|---|---|---|
| **Base Idle & Walk (4-Dir)** | All 36 Named + 10 Archetypes | — | `32×32 px` canvas (`16×24 px` visible); Idle: `2–4` frames; Walk: `4` frames/dir |
| **Interact / Talk** | All 36 Named NPCs | Archetypes | `2–4` frames (subtle nod/gesture) |
| **Role Work Animations** | Craftmaster, Farmer, Rancher, Carpenter, Blacksmith, Baker, Fisher, Herbalist, Miner, Alchemist, Engineer, Guard, Ranger | Traders/Scholars (`work_read`, `work_stall`) | `4–6` frames per role action (no irrelevant animations—Librarian has no mining anim) |
| **Character Portraits** | All 36 Named NPCs | Not required for generic archetypes | `48×48 px` (`PROPOSED`), `neutral` mandatory; `happy`/`focused` optional |
| **Markers & Props** | Quest `!` / `?`, Shop icon, Held tools | Weather umbrella/hood | `16×16 px` UI/overhead icons |

---

## 9. Asset Naming and Metadata Schema

- **Naming Convention:**
  - Spritesheets: `npc_<npc_id>_<anim>_<dir>.png` (e.g., `npc_hub_keeper_idle_down.png`, `npc_blacksmith_work_hammer.png`)
  - Portraits: `npc_<npc_id>_portrait_<expr>.png` (e.g., `npc_farmer_portrait.png`)
  - Generic Archetypes: `npc_arch_<archetype_id>_<variant>_<anim>.png`
- **Metadata Schema (extends `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 9.4):**

```json
{
  "asset_id": "npc.meadow.hub_keeper",
  "npc_id": "npc_hub_keeper",
  "category": "npc",
  "role": "service_provider",
  "biome": "meadow",
  "location_id": "loc_hub_main",
  "file_path": "assets/npcs/hub/npc_hub_keeper_sheet.png",
  "portrait_path": "assets/npcs/portraits/npc_hub_keeper_portrait.png",
  "format": "png",
  "dimensions": { "canvas": "32x32", "visible": "16x24", "portrait": "48x48" },
  "bounding_box": { "x": 7, "y": 19, "w": 18, "h": 12 },
  "anchor": { "x": 16, "y": 31 },
  "animations": { "idle": 4, "walk": 16, "interact": 2 },
  "directions": ["down", "up", "left", "right"],
  "spawn_rules": { "schedule": "06:00-22:00", "weather_indoor": ["Thunderstorm"] },
  "dependencies": ["loc_hub_main"],
  "version": "0.1.0",
  "source_url": null,
  "author": "craftoria-art",
  "license": "CC-BY-4.0",
  "status": "required"
}
```

---

## 10. Asset Generation Plan (Phased Estimates)

Counts below separate **Unique Entities** from **Sprite Files**, **Animation Sets**, **Portraits**, **Variants**, and **Metadata Records**:

| Phase | Scope | Unique Entities | Animation Sets | Sprite Files (`.png`) | Portraits | Variants | Metadata Records |
|---|---|---:|---:|---:|---:|---:|---:|
| **Phase 1: MVP** | Player + 7 Hub NPCs + 6 Core Meadow Village NPCs (`farmer`, `rancher`, `blacksmith`, `cook_baker`, `village_guard`, `village_elder`) + 3 Archetypes (`villager`, `guard`, `ranch_worker`) | 17 (+Player) | ~58 | ~110 | 14 | 12 | 18 |
| **Phase 2: Early Expansion** | Remaining 3 Village NPCs (`carpenter`, `fisher`, `herbalist`) + 6 Core Town NPCs + 4 Archetypes | 13 | ~44 | ~82 | 9 | 16 | 13 |
| **Phase 3: Full World** | Remaining 6 Town NPCs + 4 Outpost NPCs + 4 Wandering NPCs + 3 Archetypes | 17 | ~52 | ~96 | 14 | 12 | 17 |
| **Phase 4: Future** | Seasonal-free Festival outfits, extra portrait expressions, bonus wandering travelers | +4 | +12 | +24 | +16 | +12 | +4 |
| **Total (Phases 1–3)** | **36 Named + 10 Archetypes (+Player)** | **47** | **~154** | **~288** | **37** | **40** | **48** |

---

## 11. Cross-Document Consistency

- **`npc_rancher` ↔ Domestic Animals:** Manages `animal_domestic_chicken`, `cow`, `sheep`, `goat`, `pig`, `horse`, `duck`, `dog`, `cat` (`CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md`).
- **`npc_fisher` ↔ Aquatic Species:** Aligns with `fish_river_*`, `fish_lake_*`, `fish_sea_*`, `fish_swamp_*`, `fish_oasis_*`, `fish_cold_*`.
- **`npc_ranger` & `npc_field_researcher` ↔ Wildlife:** Non-lethal observation, habitat lore, and hazard warnings across all 8 biomes.
- **`npc_bounty_hunter` ↔ Monsters/Bosses:** Targets `monster_*`, `elite_*`, and `boss_*` exclusively—never passive wildlife or domestic animals.
- **`npc_guild_master` ↔ `W14` Guild / `W38` Workers:** Visualizes backend `agents`/`agent_roles` without replacing `/dashboard/agents`.

---

## 12. Unresolved Decisions & Assumptions

- `OD-NPC-1`: Portrait resolution (`48×48 px` vs `64×64 px`) pending UI dialogue box prototype.
- `OD-NPC-2`: Whether `npc_courier` physically walks Overworld roads between biomes or teleports between settlement gates at scheduled intervals.
- **Assumption:** All 36 named NPCs are persisted as `world_entities` (`entity_type = 'npc'`) and never gate AI agent features (`AC-W30-001`).
