import type { AgentRecord, ArtifactRecord, TaskRecord, WorkspaceRecord } from '../types/api';

export interface WorldSnapshot {
  agents: AgentRecord[];
  tasks: TaskRecord[];
  workspaces: WorkspaceRecord[];
  artifacts: ArtifactRecord[];
  livePositions: Record<string, { x: number; y: number; activity?: string }>;
  reducedMotion: boolean;
}

export interface WorldMountHandle {
  update(snapshot: WorldSnapshot): void;
  destroy(): void;
}

interface AgentSpriteEntry {
  x: number;
  y: number;
  targetX: number;
  targetY: number;
  phase: number;
}

const STATUS_COLORS: Record<string, number> = {
  running: 0x3fb950,
  waiting: 0xd29922,
  paused: 0x9ba4b0,
  failed: 0xf85149,
  idle: 0x4d8bff,
  disabled: 0x525b66,
};

/**
 * Lazy-loaded PixiJS 2D pixel-art world renderer (`H1`, `FR-H1-004`).
 * Must only be imported dynamically inside `WorldView.svelte` on the `/` route
 * so `/dashboard/*` never loads PixiJS or initializes WebGL.
 */
export async function mountWorldCanvas(
  container: HTMLElement,
  initial: WorldSnapshot,
  onSelectAgent?: (agent: AgentRecord) => void,
): Promise<WorldMountHandle> {
  const PIXI = await import('pixi.js');

  const app = new PIXI.Application();
  await app.init({
    resizeTo: container,
    backgroundColor: 0x16221b,
    antialias: false,
    roundPixels: true,
    resolution: 1,
  });

  app.canvas.style.display = 'block';
  app.canvas.style.width = '100%';
  app.canvas.style.height = '100%';
  app.canvas.style.imageRendering = 'pixelated';
  container.innerHTML = '';
  container.appendChild(app.canvas);

  const terrainLayer = new PIXI.Container();
  const structureLayer = new PIXI.Container();
  const entityLayer = new PIXI.Container();
  app.stage.addChild(terrainLayer, structureLayer, entityLayer);

  let latestSnapshot = initial;
  const spriteState = new Map<string, AgentSpriteEntry>();

  const drawScene = (snap: WorldSnapshot) => {
    const w = Math.max(container.clientWidth || 800, 320);
    const h = Math.max(container.clientHeight || 520, 260);
    const tile = 32;
    const cols = Math.ceil(w / tile);
    const rows = Math.ceil(h / tile);

    terrainLayer.removeChildren();
    const bg = new PIXI.Graphics();
    for (let r = 0; r < rows; r++) {
      for (let c = 0; c < cols; c++) {
        const isPath = r === Math.floor(rows / 2) || c === Math.floor(cols / 2);
        const checker = (r + c) % 2 === 0;
        const col = isPath ? (checker ? 0x4b463d : 0x524c42) : checker ? 0x263f2c : 0x294430;
        bg.rect(c * tile, r * tile, tile, tile).fill(col);
      }
    }
    terrainLayer.addChild(bg);

    structureLayer.removeChildren();
    const cx = Math.round(w / 2);
    const cy = Math.round(h / 2);

    // Central Hub Citadel
    const hub = new PIXI.Graphics();
    hub.rect(cx - 56, cy - 48, 112, 92).fill(0x2d3544);
    hub.rect(cx - 56, cy - 48, 112, 18).fill(0x2f6fed);
    hub.rect(cx - 14, cy + 12, 28, 32).fill(0x16181d);
    hub.rect(cx - 40, cy - 16, 22, 18).fill(0xf2cc60);
    hub.rect(cx + 18, cy - 16, 22, 18).fill(0xf2cc60);
    structureLayer.addChild(hub);

    const hubLabel = new PIXI.Text({
      text: 'CRAFTORIA HUB',
      style: { fill: 0xf0f2f5, fontSize: 11, fontFamily: 'monospace', fontWeight: 'bold' },
    });
    hubLabel.anchor.set(0.5);
    hubLabel.x = cx;
    hubLabel.y = cy - 60;
    structureLayer.addChild(hubLabel);

    // Workspace stations arranged around the Hub
    const stations = snap.workspaces.slice(0, 6);
    stations.forEach((ws, idx) => {
      const angle = (idx / Math.max(stations.length, 1)) * Math.PI * 2 - Math.PI / 2;
      const rx = Math.min(w * 0.34, 290);
      const ry = Math.min(h * 0.32, 190);
      const sx = Math.round(cx + Math.cos(angle) * rx);
      const sy = Math.round(cy + Math.sin(angle) * ry);

      const pad = new PIXI.Graphics();
      pad.rect(sx - 28, sy - 20, 56, 40).fill(ws.accessible ? 0x2a3b4c : 0x442a2d);
      pad.rect(sx - 28, sy - 20, 56, 8).fill(ws.accessible ? 0x3fb950 : 0xf85149);
      structureLayer.addChild(pad);

      const label = new PIXI.Text({
        text: ws.name.slice(0, 14),
        style: { fill: 0xd8dee4, fontSize: 10, fontFamily: 'monospace' },
      });
      label.anchor.set(0.5);
      label.x = sx;
      label.y = sy + 30;
      structureLayer.addChild(label);
    });

    // Artifact crystal markers near Vault quadrant
    snap.artifacts.slice(0, 5).forEach((art, idx) => {
      const ax = cx + 84 + idx * 18;
      const ay = cy + 68;
      const crystal = new PIXI.Graphics();
      crystal.rect(ax, ay, 10, 14).fill(art.file_exists ? 0x58a6ff : 0x9ba4b0);
      crystal.rect(ax + 2, ay + 2, 6, 6).fill(0xffffff);
      structureLayer.addChild(crystal);
    });

    // Recompute agent target positions cleanly
    snap.agents.forEach((ag, idx) => {
      const live = snap.livePositions[ag.id];
      const activeTask = snap.tasks.find(
        (t) =>
          t.agent_id === ag.id &&
          (t.status === 'RUNNING' ||
            t.status === 'PLANNING' ||
            t.status === 'AWAITING_APPROVAL' ||
            t.status === 'WAITING_FOR_INPUT'),
      );
      let tx = cx - 44 + (idx % 4) * 32;
      let ty = cy + 64 + Math.floor(idx / 4) * 28;
      if (live) {
        tx = Math.max(40, Math.min(w - 40, cx + (live.x - 4) * 28));
        ty = Math.max(50, Math.min(h - 40, cy + (live.y - 4) * 24));
      } else if (activeTask?.workspace_id) {
        const wIdx = stations.findIndex((ws) => ws.id === activeTask.workspace_id);
        if (wIdx >= 0) {
          const angle = (wIdx / Math.max(stations.length, 1)) * Math.PI * 2 - Math.PI / 2;
          const rx = Math.min(w * 0.34, 290);
          const ry = Math.min(h * 0.32, 190);
          tx = Math.round(cx + Math.cos(angle) * rx);
          ty = Math.round(cy + Math.sin(angle) * ry - 26);
        }
      }

      const prev = spriteState.get(ag.id);
      if (prev) {
        prev.targetX = tx;
        prev.targetY = ty;
        if (snap.reducedMotion) {
          prev.x = tx;
          prev.y = ty;
        }
      } else {
        spriteState.set(ag.id, { x: tx, y: ty, targetX: tx, targetY: ty, phase: idx * 1.1 });
      }
    });
  };

  const renderEntities = (dt: number) => {
    entityLayer.removeChildren();
    latestSnapshot.agents.forEach((ag) => {
      const entry = spriteState.get(ag.id);
      if (!entry) return;
      if (!latestSnapshot.reducedMotion) {
        entry.x += (entry.targetX - entry.x) * Math.min(1, dt * 0.14);
        entry.y += (entry.targetY - entry.y) * Math.min(1, dt * 0.14);
        entry.phase += dt * 0.08;
      }

      const bob =
        latestSnapshot.reducedMotion || ag.status === 'idle' ? 0 : Math.round(Math.sin(entry.phase) * 2);
      const px = Math.round(entry.x);
      const py = Math.round(entry.y + bob);
      const statusCol = STATUS_COLORS[ag.status] ?? 0x4d8bff;

      const body = new PIXI.Container();
      body.x = px;
      body.y = py;
      body.eventMode = 'static';
      body.cursor = 'pointer';
      body.on('pointertap', () => {
        if (onSelectAgent) onSelectAgent(ag);
      });

      const gfx = new PIXI.Graphics();
      // Shadow + Pixel character + Status beacon
      gfx.rect(-10, 12, 20, 4).fill(0x0b100d);
      gfx.rect(-8, -10, 16, 20).fill(ag.enabled ? statusCol : 0x525b66);
      gfx.rect(-6, -16, 12, 8).fill(0xf3d1b0);
      gfx.rect(-4, -13, 2, 2).fill(0x16181d);
      gfx.rect(2, -13, 2, 2).fill(0x16181d);
      gfx.rect(6, -18, 6, 6).fill(statusCol);
      body.addChild(gfx);

      const tag = new PIXI.Text({
        text: ag.name.slice(0, 12),
        style: { fill: 0xffffff, fontSize: 10, fontFamily: 'monospace' },
      });
      tag.anchor.set(0.5);
      tag.y = 22;
      body.addChild(tag);

      entityLayer.addChild(body);
    });
  };

  drawScene(latestSnapshot);
  renderEntities(0);

  const tickerFn = (ticker: { deltaTime: number }) => {
    renderEntities(ticker.deltaTime);
  };
  app.ticker.add(tickerFn);

  const onResize = () => drawScene(latestSnapshot);
  const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(onResize) : null;
  ro?.observe(container);

  return {
    update(snapshot: WorldSnapshot) {
      latestSnapshot = snapshot;
      drawScene(snapshot);
    },
    destroy() {
      ro?.disconnect();
      app.ticker.remove(tickerFn);
      app.destroy(true, { children: true });
    },
  };
}
