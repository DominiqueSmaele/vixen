// The code map as a 3D graph: its nodes and links, their colours, a force layout that spreads
// them out, and the camera that draws them. No DOM here.

import type { CodeGraph } from './rust/CodeGraph.ts';

/** A file, or one of its definitions. */
type Node = {
    id: string;
    kind: 'file' | 'definition';
    /** What hovering shows: a file's path, or a definition's name. */
    label: string;
    /** The file it is, or is in: an index into the graph's files. */
    file: number;
    /** Its colour group: the folder it's in. */
    group: number;
    radius: number;
    x: number;
    y: number;
    z: number;
    vx: number;
    vy: number;
    vz: number;
};

/** An import between two files, or a file holding a definition: indices into the nodes. */
type Link = { source: number; target: number; kind: 'import' | 'defines' };

type Graph = { nodes: Node[]; links: Link[]; groups: string[] };

/** Colour groups at most: past this, folders are grouped further up. */
const MOST_GROUPS = 12;

/** Distinct colours for the folders, bright enough on the dark background. */
const COLOURS = ['#7c6cff', '#ff6b8b', '#3ccf91', '#ffb547', '#4fb4ff', '#c77dff', '#ff8f4f', '#46d9d0', '#e3e35b', '#ff5ccf', '#8bd450', '#9aa4b8'];

/** Most nodes with definitions shown: past this, only files show. */
const MOST_NODES = 4000;

/** A file's folder, `''` at the top. */
function folderOf(path: string): string {
    const slash = path.lastIndexOf('/');
    return slash < 0 ? '' : path.slice(0, slash);
}

/** Whether `folder` is `group` or inside it. */
function within(folder: string, group: string): boolean {
    return group === '' || folder === group || folder.startsWith(`${group}/`);
}

/** The group a file falls in: the deepest that holds its folder. */
function groupFor(path: string, groups: string[]): string {
    const folder = folderOf(path);
    return groups.filter((group) => within(folder, group)).reduce((deepest, group) => (group.length > deepest.length ? group : deepest), '');
}

/**
 * The folders files are coloured by, biggest first: the top folders, then the biggest of them
 * split into the folders inside while there are colours to tell them apart. A folder split only
 * in part keeps the files of the folders that didn't get their own colour.
 */
function groupFolders(paths: string[]): string[] {
    const top = (path: string) => folderOf(path).split('/')[0] ?? '';
    let groups = [...new Set(paths.map(top))];
    // How many files each group holds, counted once per change rather than in every comparison.
    const counts = () => {
        const held = new Map<string, number>();
        for (const path of paths) held.set(groupFor(path, groups), (held.get(groupFor(path, groups)) ?? 0) + 1);
        return held;
    };
    const biggestFirst = (held: Map<string, number>) => (a: string, b: string) => (held.get(b) ?? 0) - (held.get(a) ?? 0) || a.localeCompare(b);
    if (groups.length > MOST_GROUPS) {
        // More top folders than colours: the smallest share the top's, so no two look alike.
        const held = counts();
        groups = [
            ...groups
                .filter((group) => group !== '')
                .sort(biggestFirst(held))
                .slice(0, MOST_GROUPS - 1),
            '',
        ];
    }
    const done = new Set<string>();
    for (;;) {
        const candidates = groups.filter((group) => !done.has(group)).sort(biggestFirst(counts()));
        const group = candidates[0];
        if (group === undefined) break;
        done.add(group);
        // The folders one level inside it, by how many of its files each holds.
        const depth = group === '' ? 0 : group.split('/').length;
        const inside = new Map<string, number>();
        for (const path of paths) {
            const folder = folderOf(path);
            if (groupFor(path, groups) !== group || folder === group || !within(folder, group)) continue;
            const child = folder
                .split('/')
                .slice(0, depth + 1)
                .join('/');
            inside.set(child, (inside.get(child) ?? 0) + 1);
        }
        const children = [...inside.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([child]) => child);
        const ownFiles = paths.some((path) => folderOf(path) === group);
        if (children.length < 2 && !ownFiles) {
            // One folder inside and nothing else: it is that folder, said more precisely.
            if (children[0]) groups = groups.map((other) => (other === group ? (children[0] ?? other) : other));
            continue;
        }
        const room = MOST_GROUPS - groups.length;
        if (room <= 0) break;
        if (children.length <= room + (ownFiles ? 0 : 1)) {
            groups = [...groups.filter((other) => ownFiles || other !== group), ...children];
        } else {
            groups = [...groups, ...children.slice(0, room)];
        }
    }
    return groups.sort(biggestFirst(counts()));
}

/** The colour of a group. */
function colourOf(group: number): string {
    return COLOURS[group % COLOURS.length] ?? '#9aa4b8';
}

/** A starting place: spread on a sphere by index, so the layout is the same each time. */
function seed(index: number, count: number, spread: number): { x: number; y: number; z: number } {
    // A Fibonacci sphere: evenly spread, and no randomness to test around.
    const y = count > 1 ? 1 - (index / (count - 1)) * 2 : 0;
    const ring = Math.sqrt(Math.max(0, 1 - y * y));
    const turn = index * Math.PI * (3 - Math.sqrt(5));
    const reach = spread * Math.cbrt((index + 1) / Math.max(count, 1));
    return { x: Math.cos(turn) * ring * reach, y: y * reach, z: Math.sin(turn) * ring * reach };
}

/** The graph to draw: each file, with its definitions when asked and there aren't too many. */
function buildGraph(code: CodeGraph, withDefinitions: boolean): Graph {
    const folders = groupFolders(code.files.map((file) => file.path));
    const groups = folders.map((folder) => folder || '/');
    const groupOf = (path: string) => Math.max(0, folders.indexOf(groupFor(path, folders)));
    const degree: number[] = Array.from({ length: code.files.length }, () => 0);
    for (const link of code.imports) {
        degree[link.from] = (degree[link.from] ?? 0) + 1;
        degree[link.to] = (degree[link.to] ?? 0) + 1;
    }
    const definitions = code.files.reduce((sum, file) => sum + file.definitions.length, 0);
    const showDefinitions = withDefinitions && code.files.length + definitions <= MOST_NODES;
    const count = code.files.length + (showDefinitions ? definitions : 0);
    const spread = 40 * Math.cbrt(count + 1);

    const nodes: Node[] = code.files.map((file, index) => ({
        id: `file:${file.path}`,
        kind: 'file',
        label: file.path,
        file: index,
        group: groupOf(file.path),
        // Bigger for files more of the project leans on.
        radius: 3 + Math.min(6, Math.sqrt(degree[index] ?? 0) * 1.2),
        ...seed(index, count, spread),
        vx: 0,
        vy: 0,
        vz: 0,
    }));
    const links: Link[] = code.imports.map((link) => ({ source: link.from, target: link.to, kind: 'import' }));
    if (showDefinitions) {
        code.files.forEach((file, index) => {
            const home = nodes[index];
            if (!home) return;
            for (const definition of file.definitions) {
                const at = nodes.length;
                const place = seed(at, count, spread);
                nodes.push({
                    id: `def:${file.path}:${definition.name}:${definition.line}`,
                    kind: 'definition',
                    label: `${definition.name} · ${definition.kind}`,
                    file: index,
                    group: home.group,
                    radius: 1.6,
                    // Near its file, so it doesn't have to cross the graph.
                    x: home.x + place.x * 0.05,
                    y: home.y + place.y * 0.05,
                    z: home.z + place.z * 0.05,
                    vx: 0,
                    vy: 0,
                    vz: 0,
                });
                links.push({ source: index, target: at, kind: 'defines' });
            }
        });
    }
    return { nodes, links, groups };
}

/** How far apart linked nodes settle. */
const LINK_LENGTH = { import: 34, defines: 9 };
const LINK_STRENGTH = { import: 0.06, defines: 0.25 };
/** How hard nodes push each other away, and how far that reaches. */
const REPULSION = 220;
const REACH = 70;
/** How hard everything is pulled to the middle, so loose parts don't drift off. */
const GRAVITY = 0.004;
/** How much speed is kept from one step to the next. */
const KEEP_SPEED = 0.6;
/** The furthest a node moves in one step, so nodes that start on top of each other don't fly apart. */
const MOST_SPEED = 12;
/** Added to the distance between two nodes, squared, so near ones push hard but not endlessly. */
const SOFTEN = 16;

/**
 * One step of the layout: linked nodes pull together, near nodes push apart, everything drifts
 * to the middle. `heat` scales the step and goes from 1 down as the layout settles. Nodes only
 * push those in their own or a neighbouring cell of a grid, so a big graph stays quick.
 */
function step(graph: Graph, heat: number): void {
    const { nodes, links } = graph;
    for (const link of links) {
        const a = nodes[link.source];
        const b = nodes[link.target];
        if (!a || !b) continue;
        const dx = b.x - a.x;
        const dy = b.y - a.y;
        const dz = b.z - a.z;
        const distance = Math.hypot(dx, dy, dz) || 0.01;
        const pull = ((distance - LINK_LENGTH[link.kind]) / distance) * LINK_STRENGTH[link.kind] * heat;
        a.vx += dx * pull;
        a.vy += dy * pull;
        a.vz += dz * pull;
        b.vx -= dx * pull;
        b.vy -= dy * pull;
        b.vz -= dz * pull;
    }
    const cells = new Map<string, number[]>();
    const cell = (value: number) => Math.floor(value / REACH);
    nodes.forEach((node, index) => {
        const key = `${cell(node.x)},${cell(node.y)},${cell(node.z)}`;
        const list = cells.get(key);
        if (list) list.push(index);
        else cells.set(key, [index]);
    });
    nodes.forEach((node, index) => {
        const [cx, cy, cz] = [cell(node.x), cell(node.y), cell(node.z)];
        for (let cellX = cx - 1; cellX <= cx + 1; cellX += 1) {
            for (let cellY = cy - 1; cellY <= cy + 1; cellY += 1) {
                for (let cellZ = cz - 1; cellZ <= cz + 1; cellZ += 1) {
                    for (const other of cells.get(`${cellX},${cellY},${cellZ}`) ?? []) {
                        if (other <= index) continue;
                        const near = nodes[other];
                        if (!near) continue;
                        let dx = node.x - near.x;
                        let dy = node.y - near.y;
                        let dz = node.z - near.z;
                        let squared = dx * dx + dy * dy + dz * dz;
                        if (squared > REACH * REACH) continue;
                        if (squared < 0.01) {
                            // In the same place: nudge apart by index, the same way each time.
                            dx = ((index % 7) - 3) * 0.1 + 0.05;
                            dy = ((other % 5) - 2) * 0.1 + 0.05;
                            dz = 0.05;
                            squared = dx * dx + dy * dy + dz * dz;
                        }
                        const push = ((REPULSION / (squared + SOFTEN)) * heat) / Math.sqrt(squared);
                        node.vx += dx * push;
                        node.vy += dy * push;
                        node.vz += dz * push;
                        near.vx -= dx * push;
                        near.vy -= dy * push;
                        near.vz -= dz * push;
                    }
                }
            }
        }
    });
    for (const node of nodes) {
        node.vx = (node.vx - node.x * GRAVITY * heat) * KEEP_SPEED;
        node.vy = (node.vy - node.y * GRAVITY * heat) * KEEP_SPEED;
        node.vz = (node.vz - node.z * GRAVITY * heat) * KEEP_SPEED;
        const speed = Math.hypot(node.vx, node.vy, node.vz);
        if (speed > MOST_SPEED) {
            node.vx *= MOST_SPEED / speed;
            node.vy *= MOST_SPEED / speed;
            node.vz *= MOST_SPEED / speed;
        }
        node.x += node.vx;
        node.y += node.vy;
        node.z += node.vz;
    }
}

/** Where the camera looks from: at `target`, turned `yaw` around the vertical, tilted by `pitch`, `distance` away. */
type Camera = { yaw: number; pitch: number; distance: number; target?: { x: number; y: number; z: number } };

/** The biggest a node is drawn, however near: a node passing the camera doesn't fill the screen. */
const MOST_RADIUS = 40;

/** A node on the screen: where, how big, and how far (bigger is further). */
type Shown = { index: number; x: number; y: number; radius: number; depth: number };

/** Where a point lands on a screen of `width` by `height`, or null behind the camera. */
function project(point: { x: number; y: number; z: number }, camera: Camera, width: number, height: number): { x: number; y: number; scale: number; depth: number } | null {
    const [cy, sy, cp, sp] = [Math.cos(camera.yaw), Math.sin(camera.yaw), Math.cos(camera.pitch), Math.sin(camera.pitch)];
    const [px, py, pz] = [point.x - (camera.target?.x ?? 0), point.y - (camera.target?.y ?? 0), point.z - (camera.target?.z ?? 0)];
    const x = px * cy - pz * sy;
    const z0 = px * sy + pz * cy;
    const y = py * cp - z0 * sp;
    const z = py * sp + z0 * cp;
    const depth = z + camera.distance;
    // Too near the camera to draw well, or behind it.
    if (depth <= camera.distance * 0.08) return null;
    const focal = Math.min(width, height) * 0.9;
    const scale = focal / depth;
    return { x: width / 2 + x * scale, y: height / 2 + y * scale, scale, depth };
}

/** Every node on the screen, furthest first, so nearer ones are drawn over them. Nodes in a `hidden` group aren't. */
function shownNodes(nodes: Node[], camera: Camera, width: number, height: number, hidden: ReadonlySet<number> = new Set()): Shown[] {
    const shown: Shown[] = [];
    nodes.forEach((node, index) => {
        if (hidden.has(node.group)) return;
        const at = project(node, camera, width, height);
        if (at) shown.push({ index, x: at.x, y: at.y, radius: Math.min(MOST_RADIUS, Math.max(1, node.radius * at.scale)), depth: at.depth });
    });
    return shown.sort((a, b) => b.depth - a.depth);
}

/** The node under the pointer: the nearest of those it's over, within a few pixels of the smallest. */
function hit(shown: Shown[], x: number, y: number): number | null {
    let found: Shown | null = null;
    for (const node of shown) {
        const reach = Math.max(node.radius, 5);
        if (Math.hypot(node.x - x, node.y - y) > reach) continue;
        if (!found || node.depth < found.depth) found = node;
    }
    return found?.index ?? null;
}

/** The middle of the graph: where its nodes are on average. */
function centre(nodes: Node[]): { x: number; y: number; z: number } {
    const sum = { x: 0, y: 0, z: 0 };
    for (const node of nodes) {
        sum.x += node.x;
        sum.y += node.y;
        sum.z += node.z;
    }
    const count = Math.max(nodes.length, 1);
    return { x: sum.x / count, y: sum.y / count, z: sum.z / count };
}

/** A camera on the graph's middle, just far enough to see all of it, wherever it's turned. */
function frame(nodes: Node[]): Camera {
    const middle = centre(nodes);
    let reach = 20;
    for (const node of nodes) reach = Math.max(reach, Math.hypot(node.x - middle.x, node.y - middle.y, node.z - middle.z));
    return { yaw: 0.6, pitch: -0.35, distance: reach * 2.3, target: middle };
}

/** The nodes linked to `index`, and it. */
function neighbours(graph: Graph, index: number): Set<number> {
    const near = new Set([index]);
    for (const link of graph.links) {
        if (link.source === index) near.add(link.target);
        if (link.target === index) near.add(link.source);
    }
    return near;
}

/** What a file imports and what imports it, by file index, each in path order. */
function importsOf(code: CodeGraph, file: number): { imports: number[]; importers: number[] } {
    const byPath = (a: number, b: number) => (code.files[a]?.path ?? '').localeCompare(code.files[b]?.path ?? '');
    return {
        imports: code.imports
            .filter((link) => link.from === file)
            .map((link) => link.to)
            .sort(byPath),
        importers: code.imports
            .filter((link) => link.to === file)
            .map((link) => link.from)
            .sort(byPath),
    };
}

/** The node a search finds: a file whose path, or a definition whose name, has every word typed. Files first, and none in a `hidden` group. */
function find(graph: Graph, query: string, hidden: ReadonlySet<number> = new Set()): number | null {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return null;
    const matches = (node: Node) => !hidden.has(node.group) && words.every((word) => node.label.toLowerCase().includes(word));
    const file = graph.nodes.findIndex((node) => node.kind === 'file' && matches(node));
    if (file >= 0) return file;
    const definition = graph.nodes.findIndex((node) => node.kind === 'definition' && matches(node));
    return definition >= 0 ? definition : null;
}

/** How many files each group holds, by group. */
function groupSizes(graph: Graph): number[] {
    const sizes = graph.groups.map(() => 0);
    for (const node of graph.nodes) if (node.kind === 'file') sizes[node.group] = (sizes[node.group] ?? 0) + 1;
    return sizes;
}

/**
 * The groups hidden after a click on `group` in the legend, out of `count`: a click hides or shows
 * it; with `only`, it's the one group shown, or everything is again when it already was.
 */
function toggleGroup(hidden: ReadonlySet<number>, group: number, count: number, only: boolean): Set<number> {
    if (only) {
        const alone = !hidden.has(group) && hidden.size === count - 1;
        return alone ? new Set() : new Set(Array.from({ length: count }, (_, index) => index).filter((index) => index !== group));
    }
    const next = new Set(hidden);
    if (next.has(group)) next.delete(group);
    else next.add(group);
    return next;
}

/** "412 files · 1,033 imports", with how many were left out. */
function stats(code: CodeGraph): string {
    const number = (count: number) => count.toLocaleString('en-US');
    const files = `${number(code.files.length)} ${code.files.length === 1 ? 'file' : 'files'}`;
    const imports = `${number(code.imports.length)} ${code.imports.length === 1 ? 'import' : 'imports'}`;
    const left = code.left_out ? ` · ${number(code.left_out)} more not shown` : '';
    return `${files} · ${imports}${left}`;
}

export type { Camera, Graph, Link, Node, Shown };
export const GraphLogic = {
    MOST_NODES,
    buildGraph,
    centre,
    colourOf,
    find,
    frame,
    groupFolders,
    groupSizes,
    hit,
    importsOf,
    neighbours,
    project,
    shownNodes,
    stats,
    step,
    toggleGroup,
};
