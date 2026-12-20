// Where a form dropdown's menu opens and which option the arrow keys move to: kept apart from
// select-menu.ts, which draws the dropdowns, so it can be tested without a browser.

/** A box on the screen, as getBoundingClientRect gives it. */
export type Rect = { top: number; bottom: number; left: number; width: number };

/** The gap between a dropdown's button and its menu. */
const GAP = 4;
/** The room kept free between a menu and the window's edge. */
const MARGIN = 8;

/**
 * Where a menu of this size goes beside its button so it stays inside the window: under the
 * button, or above it when it doesn't fit below and there is more room above. `maxHeight` is
 * the room it has, so a long menu scrolls rather than running off the window.
 */
function place(button: Rect, menuWidth: number, menuHeight: number, viewWidth: number, viewHeight: number): { top: number; left: number; maxHeight: number } {
    const below = viewHeight - button.bottom - GAP - MARGIN;
    const above = button.top - GAP - MARGIN;
    const down = menuHeight <= below || below >= above;
    const maxHeight = Math.max(0, down ? below : above);
    const top = down ? button.bottom + GAP : button.top - GAP - Math.min(menuHeight, maxHeight);
    const width = Math.max(menuWidth, button.width);
    const left = Math.max(MARGIN, Math.min(button.left, viewWidth - MARGIN - width));
    return { top, left, maxHeight };
}

/**
 * The option a key moves to from `index`, among `count`, or null for a key that doesn't move:
 * the arrows step and wrap around, Home and End go to either end.
 */
function step(key: string, index: number, count: number): number | null {
    if (!count) return null;
    if (key === 'Home') return 0;
    if (key === 'End') return count - 1;
    if (key === 'ArrowDown') return index < 0 ? 0 : (index + 1) % count;
    if (key === 'ArrowUp') return index < 0 ? count - 1 : (index - 1 + count) % count;
    return null;
}

export const SelectMenu = { place, step };
