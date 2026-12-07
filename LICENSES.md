# CrafToria Licensing Map (`LICENSES.md`)

CrafToria uses a **strictly separated dual-licensing model**:
- **Source Code & Technical Documentation** → **MIT License** ([LICENSE-MIT](./LICENSE-MIT))
- **Original CrafToria Assets** → **CrafToria Asset License 1.0 (CAL 1.0)** ([LICENSE-CAL-1.0.md](./LICENSE-CAL-1.0.md)) — *proprietary custom asset license (not OSI-approved, not open-content)*
- **Third-Party Components & Bundled Fonts** → **Respective Upstream Open Licenses**

Under **no circumstances** does `LICENSE-MIT` grant any license or rights over files in `assets/` or CrafToria's visual/audio/branding assets. Conversely, `LICENSE-CAL-1.0.md` never restricts rights granted in CrafToria source code under `LICENSE-MIT` (for example, using CrafToria source code under MIT with your own original or separately licensed assets).

---

## 1. Repository Component Mapping

| Path / Scope | License | Notes & Exclusions |
|---|---|---|
| `crates/`, `apps/web/src/`, `apps/web/*.json`, `apps/web/*.ts`, `apps/web/*.js`, `apps/web/index.html`, `migrations/`, `config/`, `.github/` | **MIT License** (`LICENSE-MIT`) | Source code only. Explicitly **excludes** all files in `assets/` and third-party dependencies. |
| `docs/`, `README.md`, `LICENSES.md` | **MIT License** (`LICENSE-MIT`) | Technical specifications, contracts, architecture docs, and repository index. (`LICENSE-CAL-1.0.md` text itself governs asset terms.) |
| `assets/audio/` (`24-audio.json`: 36 WAV masters + 36 OGG runtime) | **CAL 1.0** (`LICENSE-CAL-1.0.md`) | Verified original procedural DSP synthesis authored by CrafToria Audio Pipeline (`"Original CrafToria work"`). |
| `assets/sprites/` (`01`–`22`, `25-living_assets.json`: 969 PNG sprites/frames) & `assets/manifests/`, `assets/manifest.json` | **CAL 1.0** (`LICENSE-CAL-1.0.md`) *(subject to Section 2 Provenance Flag below)* | Original CrafToria pixel art and asset registry metadata, to the extent owned by Licensor. Small selections permitted in games with attribution; bulk/clone/asset-pack redistribution prohibited. **See Section 2 for provenance review status.** |
| `assets/branding_typography/logos_emblems/` (`CT-BT-001`–`008`, 8 PNGs) | **Excluded from CAL automatic grant** (Trademark / Branding Reserved — CAL §12) | Contains CrafToria crests, wordmarks (`CrafToria`), and tagline (`U World. U Agents. U Quests.`). Requires prior written permission; not licensed under MIT or automatic CAL usage. |
| `assets/branding_typography/fonts/` (`Inter-*.otf`, `NotoSansMono-*.ttf`) & `assets/branding_typography/fonts/licenses/` | **SIL Open Font License 1.1** (`OFL-1.1`) | **Third-party font software — explicitly excluded from both MIT and CAL 1.0.** Original copyright & OFL 1.1 license files preserved verbatim. |
| `assets/public/` (`craftoria-logo.png`, `craftoria-preview.png`, `craftoria-previewgif.gif`) | **Excluded / Pending Review** (Branding + C2PA AI Provenance — CAL §12, §13) | Excluded from CAL 1.0 commercial/game grants: `craftoria-logo.png` is CrafToria brand artwork, and all 3 files carry Google C2PA `trainedAlgorithmicMedia` metadata without verified human authorship/ownership clearance. |
| Rust dependencies (`Cargo.toml` / `Cargo.lock`) & npm packages (`apps/web/package.json` / `package-lock.json`) | **Upstream Licenses** | Governed by each third-party package's own open-source license (MIT, Apache-2.0, BSD, MPL-2.0, ISC, etc.). |

---

## 2. Provenance Audit Findings & Open Ownership Items Flagged for Review

During the licensing audit on `2026-12-07`, the following provenance and metadata items were observed directly in the repository and are flagged for maintainer review rather than masked or over-claimed:

1. **Sprite Manifests (`01`–`22`, `23` `CT-BT-001`–`008`, `25`):**
   - Audio manifest `24-audio.json` explicitly attests origin (`"Original procedural DSP synthesis (CrafToria Audio Pipeline)"`).
   - By contrast, manifests `01-tilesets.json` through `22-animations.json`, `23-branding_typography.json` (`CT-BT-001`–`008`), and `25-living_assets.json` omit per-asset `"author"`, `"source_url"`, and `"license"` fields (even though `25` references CrafToria's internal catalogs and `01`–`25` PNGs have zero embedded third-party EXIF/C2PA metadata chunks).
   - **Action Needed:** Maintainer should confirm exclusive authorship/ownership of Categories `01`–`22`, `23` (`CT-BT-001`–`008`), and `25` or populate per-asset provenance fields in `assets/manifests/*.json`. Until confirmed, CAL 1.0 applies strictly to CrafToria-owned material and excludes any third-party component.
2. **Showcase Media (`assets/public/*`) — C2PA AI-Generated Provenance & File Extension Mismatch:**
   - ExifTool inspection confirmed `assets/public/craftoria-logo.png`, `assets/public/craftoria-preview.png`, and `assets/public/craftoria-previewgif.gif` embed **C2PA assertions** (`Claim Generator: Google C2PA Core Generator Library`, `Created by Google Generative AI`, `trainedAlgorithmicMedia`). Because copyrightability of purely AI-generated imagery varies by jurisdiction and human authorship is not documented here, and because `craftoria-logo.png` depicts CrafToria trademarks, all three files in `assets/public/` are **excluded from CAL 1.0 reuse grants** pending owner review.
   - Note also: `assets/public/craftoria-preview.png` contains a JPEG payload (`2560x1280` RGB) saved with a `.png` extension.
3. **Copyright Holder Legal Identity & Jurisdiction:**
   - Repository commits and `Cargo.toml` establish attribution as `Dreenka (github.com/dreenkadev)` and `Craftoria Contributors` (`2026`). No legal entity (LLC/company) or governing jurisdiction is invented here; both remain for the repository owner to specify if desired.
4. **`Cargo.toml` & `apps/web/package.json` Package Metadata:**
   - Root `Cargo.toml` (`[workspace.package]`) currently contains pre-existing `license = "MIT OR Apache-2.0"` (predating this dual-license commit), and `apps/web/package.json` omits a `"license"` field. Those files were preserved untouched in this licensing commit; maintainer should align `Cargo.toml` and `package.json` (`"MIT"`) if Apache-2.0 dual-licensing is not intended for Rust crates.
5. **Font License Archive Files (`INTER-OFL-1.1-LICENSE.txt`, `NOTO-MONO-OFL-1.1-LICENSE.txt`):**
   - Both preserved license files are Debian copyright notices confirming the `.otf`/`.ttf` **Font Software** is licensed under **SIL OFL 1.1** (while mentioning `debian/*` packaging scripts under GPL-2+/GPL-3+ and Inter build tooling under Apache-2.0, neither of which covers our `.otf`/`.ttf` font binaries). All original notices under `assets/branding_typography/fonts/licenses/` are preserved unmodified.
