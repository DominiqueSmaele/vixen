// The code map as a 3D graph: each file a dot coloured by its folder, imports the lines between
// them, and with Definitions on, what each file defines around it. Drag to turn it, scroll to
// zoom, click a file to see what it imports and what imports it.

import { copyText, escapeHtml, invoke, need } from './app.ts';
import { type Camera, type Graph, GraphLogic, type Shown } from './graph-logic.ts';
import type { CodeGraph } from './rust/CodeGraph.ts';

const graphState = {
    projectId: '',
    projectName: '',
    code: null as CodeGraph | null,
    graph: null as Graph | null,
    error: '',
    definitions: false,
    camera: { yaw: 0.6, pitch: -0.35, distance: 400, target: { x: 0, y: 0, z: 0 } } as Required<Camera>,
    /** How much the layout still moves: 1 when it starts, settled near 0. */
    heat: 0,
    shown: [] as Shown[],
    hovered: null as number | null,
    selected: null as number | null,
    /** The node lit up and its links, while one is selected. */
    near: null as Set<number> | null,
    drag: null as { x: number; y: number; moved: boolean } | null,
    /** When the user last turned or zoomed it: it turns on its own again a while after. */
    touched: 0,
    /** Zoomed by the user: the camera no longer keeps the whole graph in view by itself. */
    zoomed: false,
    frame: 0,
    /** Counts each opening and closing: an answer for an earlier one is left alone. */
    request: 0,
};

/** How much the layout cools each frame. */
const COOLING = 0.985;
/** Names shown at most around a selected node. */
const MOST_NAMES = 14;
/** How long after being touched the graph starts turning on its own again. */
const IDLE_MS = 4000;
/** Sprites of shaded spheres, one per colour, drawn scaled for every node. */
const sprites = new Map<string, HTMLCanvasElement>();

function root(): HTMLElement {
    return need('#code-graph');
}

function canvas(): HTMLCanvasElement | null {
    return root().querySelector<HTMLCanvasElement>('#graph-canvas');
}

/** A sphere in `colour`, lit from the top left. */
function sprite(colour: string): HTMLCanvasElement {
    const cached = sprites.get(colour);
    if (cached) return cached;
    const size = 64;
    const sphere = document.createElement('canvas');
    sphere.width = size;
    sphere.height = size;
    const context = sphere.getContext('2d');
    if (context) {
        const light = context.createRadialGradient(size * 0.36, size * 0.34, size * 0.04, size / 2, size / 2, size / 2);
        light.addColorStop(0, '#ffffff');
        light.addColorStop(0.18, colour);
        light.addColorStop(1, '#05050a');
        context.fillStyle = light;
        context.beginPath();
        context.arc(size / 2, size / 2, size / 2 - 1, 0, Math.PI * 2);
        context.fill();
    }
    sprites.set(colour, sphere);
    return sphere;
}

function shell(): string {
    return `
        <div class="code-graph-top" data-tauri-drag-region>
            <div class="code-graph-title" data-tauri-drag-region>Code map <span>${escapeHtml(graphState.projectName)}</span></div>
            <input class="input code-graph-search" id="graph-search" type="text" placeholder="Find a file or definition" autocomplete="off" spellcheck="false">
            <label class="code-graph-toggle"><input type="checkbox" id="graph-definitions" ${graphState.definitions ? 'checked' : ''}> Definitions</label>
            <span class="code-graph-stats" id="graph-stats"></span>
            <button class="button button-ghost" type="button" data-graph-close>Close</button>
        </div>
        <div class="code-graph-stage">
            <canvas id="graph-canvas"></canvas>
            <div class="code-graph-message" id="graph-message"></div>
            <div class="code-graph-legend" id="graph-legend"></div>
            <div class="code-graph-tip" id="graph-tip" hidden></div>
            <aside class="code-graph-panel" id="graph-panel" hidden></aside>
        </div>`;
}

function renderChrome(): void {
    const code = graphState.code;
    const message = need('#graph-message');
    message.textContent = graphState.error || (code ? (code.files.length ? '' : 'The code map found no code in this project.') : 'Mapping the code…');
    message.hidden = !message.textContent;
    need('#graph-stats').textContent = code ? GraphLogic.stats(code) : '';
    const groups = graphState.graph?.groups ?? [];
    need('#graph-legend').innerHTML = groups
        .map((group, at) => `<span class="code-graph-group"><span class="code-graph-dot" style="background:${GraphLogic.colourOf(at)}"></span>${escapeHtml(group)}</span>`)
        .join('');
    renderPanel();
}

function fileButton(index: number): string {
    const path = graphState.code?.files[index]?.path ?? '';
    return `<button type="button" class="code-graph-link" data-graph-file="${index}" title="${escapeHtml(path)}">${escapeHtml(path)}</button>`;
}

/** What the selected file is, imports, is imported by and defines. */
function renderPanel(): void {
    const panel = need('#graph-panel');
    const node = graphState.selected === null ? null : graphState.graph?.nodes[graphState.selected];
    const code = graphState.code;
    const file = node && code ? code.files[node.file] : null;
    panel.hidden = !file;
    if (!file || !node || !code) return;
    const { imports, importers } = GraphLogic.importsOf(code, node.file);
    const list = (title: string, items: string[]) => (items.length ? `<div class="code-graph-heading">${escapeHtml(title)}</div>${items.join('')}` : '');
    panel.innerHTML = `
        <div class="code-graph-path mono">${escapeHtml(file.path)}</div>
        <div class="code-graph-meta">${escapeHtml(`${file.lang} · ${file.lines.toLocaleString('en-US')} lines`)}</div>
        ${file.about ? `<div class="code-graph-about">${escapeHtml(file.about)}</div>` : ''}
        <button type="button" class="link-button" data-graph-copy="${escapeHtml(file.path)}">Copy Path</button>
        ${list(`Imports ${imports.length}`, imports.map(fileButton))}
        ${list(`Imported by ${importers.length}`, importers.map(fileButton))}
        ${list(
            `Defines ${file.definitions.length}`,
            file.definitions.map(
                (definition) =>
                    `<div class="code-graph-definition ${node.kind === 'definition' && node.label.startsWith(`${definition.name} ·`) ? 'active' : ''}"><span>${escapeHtml(definition.name)}</span><span>${escapeHtml(definition.kind)} · ${definition.line}</span></div>`,
            ),
        )}`;
}

function build(): void {
    if (!graphState.code) return;
    graphState.graph = GraphLogic.buildGraph(graphState.code, graphState.definitions);
    graphState.camera = { ...GraphLogic.frame(graphState.graph.nodes), target: GraphLogic.centre(graphState.graph.nodes) };
    graphState.zoomed = false;
    graphState.heat = 1;
    graphState.selected = null;
    graphState.near = null;
    renderChrome();
}

function select(index: number | null): void {
    graphState.selected = index;
    graphState.near = index === null || !graphState.graph ? null : GraphLogic.neighbours(graphState.graph, index);
    renderPanel();
}

/** Draw a frame: lines first, then the spheres furthest first, then the names of what's lit up. */
function draw(): void {
    const view = canvas();
    const graph = graphState.graph;
    const context = view?.getContext('2d');
    if (!view || !context) return;
    const ratio = window.devicePixelRatio || 1;
    const [width, height] = [view.clientWidth, view.clientHeight];
    if (view.width !== Math.round(width * ratio) || view.height !== Math.round(height * ratio)) {
        view.width = Math.round(width * ratio);
        view.height = Math.round(height * ratio);
    }
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);
    if (!graph) return;

    const camera = graphState.camera;
    const shown = GraphLogic.shownNodes(graph.nodes, camera, width, height);
    graphState.shown = shown;
    const at: (Shown | undefined)[] = [];
    for (const node of shown) at[node.index] = node;
    const near = graphState.near;
    const lit = (index: number) => !near || near.has(index);

    context.lineWidth = 1;
    for (const link of graph.links) {
        const [a, b] = [at[link.source], at[link.target]];
        if (!a || !b) continue;
        const bright = near ? near.has(link.source) && near.has(link.target) && (link.source === graphState.selected || link.target === graphState.selected) : false;
        context.globalAlpha = bright ? 0.85 : near ? 0.04 : link.kind === 'defines' ? 0.18 : 0.28;
        context.strokeStyle = GraphLogic.colourOf(graph.nodes[link.source]?.group ?? 0);
        context.beginPath();
        context.moveTo(a.x, a.y);
        context.lineTo(b.x, b.y);
        context.stroke();
    }
    for (const node of shown) {
        const data = graph.nodes[node.index];
        if (!data) continue;
        context.globalAlpha = lit(node.index) ? 1 : 0.15;
        const size = node.radius * 2;
        context.drawImage(sprite(GraphLogic.colourOf(data.group)), node.x - node.radius, node.y - node.radius, size, size);
        if (node.index === graphState.selected) {
            context.globalAlpha = 1;
            context.strokeStyle = '#ffffff';
            context.lineWidth = 1.5;
            context.beginPath();
            context.arc(node.x, node.y, node.radius + 3, 0, Math.PI * 2);
            context.stroke();
            context.lineWidth = 1;
        }
    }
    // Names: the selected file and what it's linked to, and the one under the pointer.
    context.globalAlpha = 1;
    context.font = '11px -apple-system, BlinkMacSystemFont, sans-serif';
    context.fillStyle = 'rgba(235, 235, 245, 0.92)';
    // A file with many links names only its biggest neighbours, so the names stay readable.
    const linked = [...(near ?? [])].sort((a, b) => (graph.nodes[b]?.radius ?? 0) - (graph.nodes[a]?.radius ?? 0)).slice(0, MOST_NAMES);
    const named = new Set([...linked, ...(graphState.selected === null ? [] : [graphState.selected]), ...(graphState.hovered === null ? [] : [graphState.hovered])]);
    for (const index of named) {
        const node = at[index];
        const data = graph.nodes[index];
        if (!node || !data) continue;
        const name = data.kind === 'file' ? (data.label.split('/').at(-1) ?? data.label) : (data.label.split(' · ')[0] ?? data.label);
        // Past the selected node's ring.
        context.fillText(name, node.x + node.radius + (index === graphState.selected ? 8 : 4), node.y + 4);
    }
}

function tick(): void {
    if (root().hidden) return;
    const graph = graphState.graph;
    if (graph && graphState.heat > 0.02) {
        GraphLogic.step(graph, graphState.heat);
        graphState.heat *= COOLING;
    }
    const camera = graphState.camera;
    if (!graphState.drag && graphState.hovered === null && Date.now() - graphState.touched > IDLE_MS) camera.yaw += 0.0012;
    // Keep the whole graph in view as it spreads out, until the user zooms.
    const fit = graph ? GraphLogic.frame(graph.nodes) : null;
    if (fit && !graphState.zoomed) camera.distance += (fit.distance - camera.distance) * 0.05;
    // Glide to the selected node, or back to the middle.
    const middle = fit?.target ?? { x: 0, y: 0, z: 0 };
    const goal = graphState.selected === null ? middle : (graph?.nodes[graphState.selected] ?? middle);
    camera.target.x += (goal.x - camera.target.x) * 0.08;
    camera.target.y += (goal.y - camera.target.y) * 0.08;
    camera.target.z += (goal.z - camera.target.z) * 0.08;
    draw();
    graphState.frame = requestAnimationFrame(tick);
}

function showTip(event: MouseEvent): void {
    const tip = need('#graph-tip');
    const node = graphState.hovered === null ? null : graphState.graph?.nodes[graphState.hovered];
    tip.hidden = !node;
    if (!node) return;
    const about = node.kind === 'file' ? graphState.code?.files[node.file]?.about : graphState.code?.files[node.file]?.path;
    tip.innerHTML = `<div class="mono">${escapeHtml(node.label)}</div>${about ? `<div class="code-graph-tip-about">${escapeHtml(about)}</div>` : ''}`;
    const stage = tip.parentElement?.getBoundingClientRect();
    tip.style.left = `${event.clientX - (stage?.left ?? 0) + 14}px`;
    tip.style.top = `${event.clientY - (stage?.top ?? 0) + 14}px`;
}

function pointerAt(event: MouseEvent): { x: number; y: number } {
    const box = canvas()?.getBoundingClientRect();
    return { x: event.clientX - (box?.left ?? 0), y: event.clientY - (box?.top ?? 0) };
}

/** The canvas's own listeners: it's made anew each time the graph opens. */
function bindCanvas(): void {
    const view = canvas();
    if (!view) return;
    view.addEventListener('mousedown', (event) => {
        graphState.drag = { x: event.clientX, y: event.clientY, moved: false };
        // Keys go to the graph, so Escape still closes it after a drag.
        root().focus({ preventScroll: true });
    });
    view.addEventListener(
        'wheel',
        (event) => {
            event.preventDefault();
            graphState.camera.distance = Math.max(20, Math.min(20000, graphState.camera.distance * 1.0015 ** event.deltaY));
            graphState.touched = Date.now();
            graphState.zoomed = true;
        },
        { passive: false },
    );
}

let bound = false;

/** The listeners on the window and the graph's box, bound once. */
function bindOnce(): void {
    if (bound) return;
    bound = true;
    const box = root();
    window.addEventListener('mousemove', (event) => {
        if (box.hidden) return;
        const drag = graphState.drag;
        // Released outside the window, the drag ended there.
        if (drag && event.buttons === 0) graphState.drag = null;
        else if (drag) {
            const [dx, dy] = [event.clientX - drag.x, event.clientY - drag.y];
            if (Math.abs(dx) + Math.abs(dy) > 2) drag.moved = true;
            graphState.camera.yaw += dx * 0.006;
            graphState.camera.pitch = Math.max(-1.45, Math.min(1.45, graphState.camera.pitch + dy * 0.006));
            drag.x = event.clientX;
            drag.y = event.clientY;
            graphState.touched = Date.now();
            return;
        }
        const view = canvas();
        if (!view || event.target !== view) {
            graphState.hovered = null;
            need('#graph-tip').hidden = true;
            return;
        }
        const { x, y } = pointerAt(event);
        graphState.hovered = GraphLogic.hit(graphState.shown, x, y);
        view.style.cursor = graphState.hovered === null ? 'grab' : 'pointer';
        showTip(event);
    });
    const letGo = () => {
        // Closed, the graph's insides are gone, and there's nothing to let go of.
        if (box.hidden) return;
        graphState.drag = null;
        graphState.hovered = null;
        need('#graph-tip').hidden = true;
    };
    // Gone from the window, straight from a node say: nothing is held or pointed at, so the
    // tip goes and the graph turns again.
    window.addEventListener('blur', letGo);
    document.documentElement.addEventListener('mouseleave', letGo);
    window.addEventListener('mouseup', (event) => {
        const drag = graphState.drag;
        graphState.drag = null;
        if (box.hidden || !drag || drag.moved || event.target !== canvas()) return;
        const { x, y } = pointerAt(event);
        select(GraphLogic.hit(graphState.shown, x, y));
    });
    box.addEventListener('click', (event) => {
        const target = event.target instanceof Element ? event.target : null;
        if (target?.closest('[data-graph-close]')) return closeCodeGraph();
        const copy = target?.closest<HTMLElement>('[data-graph-copy]')?.dataset.graphCopy;
        if (copy) return void copyText(copy);
        const file = target?.closest<HTMLElement>('[data-graph-file]')?.dataset.graphFile;
        if (file !== undefined) select(Number(file));
    });
    box.addEventListener('change', (event) => {
        if (event.target instanceof HTMLInputElement && event.target.id === 'graph-definitions') {
            graphState.definitions = event.target.checked;
            build();
        }
    });
    box.addEventListener('input', (event) => {
        if (!(event.target instanceof HTMLInputElement) || event.target.id !== 'graph-search' || !graphState.graph) return;
        const found = GraphLogic.find(graphState.graph, event.target.value);
        if (found !== null || !event.target.value.trim()) select(found);
    });
    box.addEventListener('keydown', (event) => {
        // Keys pressed here are the graph's: the view underneath doesn't act on them. Shortcuts
        // with ⌘ or Control still work everywhere.
        if (event.key !== 'Escape') {
            if (!event.metaKey && !event.ctrlKey) event.stopPropagation();
            return;
        }
        event.preventDefault();
        event.stopPropagation();
        if (graphState.selected !== null) select(null);
        else closeCodeGraph();
    });
}

/** Open the code map of a project as a graph. */
async function openCodeGraph(projectId: string, projectName: string): Promise<void> {
    cancelAnimationFrame(graphState.frame);
    const request = ++graphState.request;
    Object.assign(graphState, { projectId, projectName, code: null, graph: null, error: '', selected: null, near: null, hovered: null, heat: 0 });
    const box = root();
    box.innerHTML = shell();
    box.hidden = false;
    bindOnce();
    bindCanvas();
    renderChrome();
    need<HTMLInputElement>('#graph-search').focus();
    graphState.frame = requestAnimationFrame(tick);
    try {
        const code = await invoke<CodeGraph>('code_graph', { projectId });
        if (request !== graphState.request || box.hidden) return;
        graphState.code = code;
        build();
    } catch (error) {
        if (request !== graphState.request || box.hidden) return;
        graphState.error = String(error);
        renderChrome();
    }
}

function closeCodeGraph(): void {
    if (root().hidden) return;
    graphState.request++;
    cancelAnimationFrame(graphState.frame);
    const box = root();
    box.hidden = true;
    box.innerHTML = '';
    graphState.graph = null;
    graphState.code = null;
}

export { closeCodeGraph, openCodeGraph };
