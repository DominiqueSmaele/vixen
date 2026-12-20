import { expect, test } from 'vitest';
import { GraphLogic } from '../graph-logic.ts';
import type { CodeGraph } from '../rust/CodeGraph.ts';

function file(path: string, definitions: string[] = []): CodeGraph['files'][number] {
    return { path, lang: 'TypeScript', lines: 10, about: null, definitions: definitions.map((name, line) => ({ name, kind: 'function', line: line + 1 })) };
}

const code: CodeGraph = {
    files: [file('src/cart.ts', ['addItem', 'total']), file('src/main.ts', ['main']), file('src/money.ts', ['vat']), file('docs/build.ts')],
    imports: [
        { from: 1, to: 0, names: ['cart'] },
        { from: 1, to: 2, names: ['money'] },
        { from: 0, to: 2, names: ['money'] },
    ],
    left_out: 0,
};

test('files are coloured by folder, the biggest split into the folders inside while there are colours left', () => {
    expect(GraphLogic.groupFolders(['src/a/x.ts', 'src/a/w.ts', 'src/b/y.ts', 'docs/z.ts'])).toEqual(['src/a', 'docs', 'src/b']);
    expect(GraphLogic.groupFolders(['main.ts', 'lib/a.ts'])).toEqual(['', 'lib']);
    expect(GraphLogic.groupFolders(['src-tauri/src/a.rs', 'src-tauri/src/agents/b.rs', 'src-tauri/src/agents/c.rs']), 'a folder with one folder inside is that folder').toEqual([
        'src-tauri/src/agents',
        'src-tauri/src',
    ]);
    const many = Array.from({ length: 20 }, (_, index) => `app/part${String(index).padStart(2, '0')}/file.ts`);
    const groups = GraphLogic.groupFolders(many);
    expect(groups, 'no more than a dozen colours').toHaveLength(12);
    expect(groups, 'the folders without a colour of their own keep their parent’s').toContain('app');
    const wide = Array.from({ length: 20 }, (_, index) => Array.from({ length: index + 1 }, (_, file) => `top${String(index).padStart(2, '0')}/f${file}.ts`)).flat();
    const tops = GraphLogic.groupFolders(wide);
    expect(tops, 'twenty top folders still get no more than a dozen colours').toHaveLength(12);
    expect(tops, 'the biggest keep their own').toEqual(expect.arrayContaining(['top19', 'top18', 'top09']));
    expect(tops, 'the smallest share the top’s').toContain('');
    expect(tops).not.toContain('top00');
});

test('the graph has a node per file, linked by imports, and its definitions only when asked', () => {
    const files = GraphLogic.buildGraph(code, false);
    expect(files.nodes.map((node) => node.label)).toEqual(['src/cart.ts', 'src/main.ts', 'src/money.ts', 'docs/build.ts']);
    expect(files.groups).toEqual(['src', 'docs']);
    expect(files.nodes.map((node) => node.group)).toEqual([0, 0, 0, 1]);
    expect(files.links.every((link) => link.kind === 'import')).toBe(true);
    expect(files.nodes[2]!.radius, 'imported twice: bigger than a file nothing imports').toBeGreaterThan(files.nodes[3]!.radius);

    const all = GraphLogic.buildGraph(code, true);
    expect(all.nodes).toHaveLength(8);
    expect(all.nodes.filter((node) => node.kind === 'definition').map((node) => node.label)).toEqual([
        'addItem · function',
        'total · function',
        'main · function',
        'vat · function',
    ]);
    expect(all.links.filter((link) => link.kind === 'defines')).toContainEqual({ source: 0, target: 4, kind: 'defines' });
});

test('a graph too big to show definitions shows only its files', () => {
    const big: CodeGraph = { files: Array.from({ length: 1000 }, (_, index) => file(`src/f${index}.ts`, ['a', 'b', 'c', 'd'])), imports: [], left_out: 0 };
    expect(GraphLogic.buildGraph(big, true).nodes).toHaveLength(1000);
});

test('the layout pulls linked files together and pushes the others away', () => {
    const graph = GraphLogic.buildGraph(code, false);
    for (let at = 0; at < 300; at += 1) GraphLogic.step(graph, 1 - at / 300);
    const [cart, main, money, build] = graph.nodes;
    const apart = (a: typeof cart, b: typeof cart) => Math.hypot(a!.x - b!.x, a!.y - b!.y, a!.z - b!.z);
    expect(apart(main, money)).toBeLessThan(apart(build, money));
    expect(apart(cart, money)).toBeGreaterThan(5);
    expect(graph.nodes.every((node) => Number.isFinite(node.x + node.y + node.z))).toBe(true);
});

test('definitions that start on top of their file spread out without flying off', () => {
    const crowded: CodeGraph = {
        files: [
            file(
                'src/big.ts',
                Array.from({ length: 30 }, (_, index) => `part${index}`),
            ),
        ],
        imports: [],
        left_out: 0,
    };
    const graph = GraphLogic.buildGraph(crowded, true);
    for (let at = 0; at < 200; at += 1) GraphLogic.step(graph, 1 - at / 200);
    const reach = Math.max(...graph.nodes.map((node) => Math.hypot(node.x, node.y, node.z)));
    expect(reach).toBeLessThan(200);
    const [home, first, second] = graph.nodes;
    expect(Math.hypot(first!.x - second!.x, first!.y - second!.y, first!.z - second!.z), 'apart from each other').toBeGreaterThan(1);
    expect(Math.hypot(first!.x - home!.x, first!.y - home!.y, first!.z - home!.z), 'near their file').toBeLessThan(60);
});

test('the camera looks at the graph’s middle from far enough to see all of it', () => {
    const graph = GraphLogic.buildGraph({ files: [file('a.ts'), file('b.ts')], imports: [], left_out: 0 }, false);
    Object.assign(graph.nodes[0]!, { x: 100, y: 0, z: 0 });
    Object.assign(graph.nodes[1]!, { x: 300, y: 0, z: 0 });
    expect(GraphLogic.centre(graph.nodes)).toEqual({ x: 200, y: 0, z: 0 });
    const camera = GraphLogic.frame(graph.nodes);
    expect(camera.target).toEqual({ x: 200, y: 0, z: 0 });
    expect(camera.distance).toBeCloseTo(230);
});

test('a node passing the camera is left out, and a near one isn’t drawn endlessly big', () => {
    const camera = { yaw: 0, pitch: 0, distance: 100 };
    expect(GraphLogic.project({ x: 0, y: 0, z: -95 }, camera, 800, 600)).toBeNull();
    const graph = GraphLogic.buildGraph({ files: [file('a.ts')], imports: [], left_out: 0 }, false);
    graph.nodes[0]!.z = -85;
    expect(GraphLogic.shownNodes(graph.nodes, camera, 800, 600)[0]!.radius).toBeLessThanOrEqual(40);
});

test('a point in front of the camera lands on the screen, nearer ones bigger, and the pointer finds the nearest', () => {
    const camera = { yaw: 0, pitch: 0, distance: 100 };
    expect(GraphLogic.project({ x: 0, y: 0, z: 0 }, camera, 800, 600)).toMatchObject({ x: 400, y: 300 });
    const near = GraphLogic.project({ x: 0, y: 0, z: -50 }, camera, 800, 600)!;
    const far = GraphLogic.project({ x: 0, y: 0, z: 50 }, camera, 800, 600)!;
    expect(near.scale).toBeGreaterThan(far.scale);
    expect(GraphLogic.project({ x: 0, y: 0, z: -200 }, camera, 800, 600), 'behind the camera').toBeNull();
    expect(GraphLogic.project({ x: 5, y: 7, z: 0 }, { ...camera, target: { x: 5, y: 7, z: 0 } }, 800, 600), 'what it looks at is in the middle').toMatchObject({ x: 400, y: 300 });

    const shown = [
        { index: 0, x: 100, y: 100, radius: 6, depth: 200 },
        { index: 1, x: 102, y: 100, radius: 6, depth: 50 },
        { index: 2, x: 300, y: 300, radius: 6, depth: 10 },
    ];
    expect(GraphLogic.hit(shown, 101, 101)).toBe(1);
    expect(GraphLogic.hit(shown, 500, 500)).toBeNull();
});

test('a file’s neighbours, imports and importers, and a search that finds files before definitions', () => {
    const graph = GraphLogic.buildGraph(code, true);
    expect([...GraphLogic.neighbours(graph, 2)].sort((a, b) => a - b)).toEqual([0, 1, 2, 7]);
    expect(GraphLogic.importsOf(code, 1)).toEqual({ imports: [0, 2], importers: [] });
    expect(GraphLogic.importsOf(code, 2)).toEqual({ imports: [], importers: [0, 1] });
    expect(GraphLogic.find(graph, 'MONEY')).toBe(2);
    expect(GraphLogic.find(graph, 'total')).toBe(5);
    expect(GraphLogic.find(graph, 'nothing like it')).toBeNull();
    expect(GraphLogic.find(graph, '  ')).toBeNull();
});

test('a folder hidden in the legend isn’t drawn or found, and counts its own files', () => {
    const graph = GraphLogic.buildGraph(code, true);
    expect(GraphLogic.groupSizes(graph), 'files only, not their definitions').toEqual([3, 1]);
    const camera = { yaw: 0, pitch: 0, distance: 1000 };
    const hidden = new Set([0]);
    const shown = GraphLogic.shownNodes(graph.nodes, camera, 800, 600, hidden);
    expect(shown.map((node) => graph.nodes[node.index]!.label)).toEqual(['docs/build.ts']);
    expect(GraphLogic.find(graph, 'money', hidden)).toBeNull();
    expect(GraphLogic.find(graph, 'build', hidden)).toBe(3);
});

test('a click in the legend hides or shows a folder, and ⌥-click shows only it, or all again', () => {
    expect([...GraphLogic.toggleGroup(new Set(), 1, 3, false)]).toEqual([1]);
    expect([...GraphLogic.toggleGroup(new Set([1]), 1, 3, false)]).toEqual([]);
    const only = GraphLogic.toggleGroup(new Set([2]), 1, 3, true);
    expect([...only].sort((a, b) => a - b)).toEqual([0, 2]);
    expect([...GraphLogic.toggleGroup(only, 1, 3, true)], 'already the only one: all show again').toEqual([]);
    expect(
        [...GraphLogic.toggleGroup(only, 0, 3, true)].sort((a, b) => a - b),
        'another one alone instead',
    ).toEqual([1, 2]);
});

test('the stats count files and imports, and say how many were left out', () => {
    expect(GraphLogic.stats(code)).toBe('4 files · 3 imports');
    expect(GraphLogic.stats({ files: [file('a.ts')], imports: [{ from: 0, to: 0, names: [] }], left_out: 1200 })).toBe('1 file · 1 import · 1,200 more not shown');
});
