import { expect, test } from 'vitest';
import { SelectMenu } from '../select-menu-logic.ts';

const button = (top: number, left = 100, width = 200) => ({ top, bottom: top + 30, left, width });

test('a menu opens under its button when it fits there', () => {
    expect(SelectMenu.place(button(100), 200, 150, 1000, 800)).toEqual({ top: 134, left: 100, maxHeight: 658 });
});

test('a menu opens above its button when only there is room for it', () => {
    const placed = SelectMenu.place(button(700), 200, 150, 1000, 800);
    expect(placed.top).toBe(700 - 4 - 150);
    expect(placed.maxHeight).toBe(688);
});

test('a menu too tall for either side takes the larger one and scrolls', () => {
    expect(SelectMenu.place(button(300), 200, 900, 1000, 800)).toEqual({ top: 334, left: 100, maxHeight: 458 });
    const above = SelectMenu.place(button(500), 200, 900, 1000, 800);
    expect(above).toEqual({ top: 8, left: 100, maxHeight: 488 });
});

test('a menu wider than the room to its right moves left to stay in the window', () => {
    expect(SelectMenu.place(button(100, 850, 100), 300, 100, 1000, 800).left).toBe(692);
    expect(SelectMenu.place(button(100, 4, 100), 300, 100, 1000, 800).left).toBe(8);
});

test('the arrows step through the options and wrap around; Home and End go to either end', () => {
    expect(SelectMenu.step('ArrowDown', 1, 4)).toBe(2);
    expect(SelectMenu.step('ArrowDown', 3, 4)).toBe(0);
    expect(SelectMenu.step('ArrowUp', 0, 4)).toBe(3);
    expect(SelectMenu.step('ArrowDown', -1, 4)).toBe(0);
    expect(SelectMenu.step('ArrowUp', -1, 4)).toBe(3);
    expect(SelectMenu.step('Home', 2, 4)).toBe(0);
    expect(SelectMenu.step('End', 0, 4)).toBe(3);
    expect(SelectMenu.step('x', 0, 4)).toBeNull();
    expect(SelectMenu.step('ArrowDown', 0, 0)).toBeNull();
});
