// The rules for making panes bigger and smaller by the line between them. No DOM. How small and
// how large a pane may get is in styles.css, where it follows the window.

/** The side of a pane its handle is on. */
export type Edge = 'left' | 'right' | 'top';

/** How far the mouse goes before a press becomes a drag, so a double-click may tremble. */
export const DRAG_STARTS = 3;

/** How much an arrow key changes a pane, and how much with ⇧. */
const STEP = 16;
const BIG_STEP = 64;

/** The largest size believed when it's read back; styles.css then fits it to the window. */
const MOST = 10_000;

/** Whether the pane gets taller and shorter, rather than wider and narrower. */
export function isVertical(edge: Edge): boolean {
    return edge === 'top';
}

/** How much a pane grows when its `edge` moves by `x` and `y`. */
export function growth(edge: Edge, x: number, y: number): number {
    if (edge === 'right') return x;
    // `0 -` rather than `-`, which makes a -0 of 0.
    return 0 - (edge === 'left' ? x : y);
}

/** How much an arrow key grows a pane: the line goes the way the arrow points. Null for other keys. */
export function growthByKey(edge: Edge, key: string, big: boolean): number | null {
    const step = big ? BIG_STEP : STEP;
    if (isVertical(edge)) {
        if (key === 'ArrowUp') return growth(edge, 0, -step);
        return key === 'ArrowDown' ? growth(edge, 0, step) : null;
    }
    if (key === 'ArrowLeft') return growth(edge, -step, 0);
    return key === 'ArrowRight' ? growth(edge, step, 0) : null;
}

/** A size as it was saved, or null for the pane's own when there's none that makes sense. */
export function savedSize(saved: string | null): number | null {
    const size = Math.round(Number(saved));
    return size > 0 && size <= MOST ? size : null;
}
