import { expect, test } from 'vitest';
import * as logic from '../resize-logic.ts';

test('a pane grows when its line is dragged away from it', () => {
    expect(logic.growth('left', -40, 7), 'the browser, to the left').toBe(40);
    expect(logic.growth('left', 40, 7)).toBe(-40);
    expect(logic.growth('right', 40, 7), 'the sidebar, to the right').toBe(40);
    expect(logic.growth('top', 7, -40), 'the terminal below, up').toBe(40);
    expect(logic.growth('left', 0, 0)).toBe(0);
});

test('the arrow keys move the line the way they point, further with shift', () => {
    expect(logic.growthByKey('left', 'ArrowLeft', false)).toBe(16);
    expect(logic.growthByKey('left', 'ArrowRight', true)).toBe(-64);
    expect(logic.growthByKey('right', 'ArrowRight', false)).toBe(16);
    expect(logic.growthByKey('top', 'ArrowUp', false)).toBe(16);
    expect(logic.growthByKey('top', 'ArrowDown', false)).toBe(-16);
    expect(logic.growthByKey('top', 'ArrowLeft', false), 'not along the line').toBeNull();
    expect(logic.growthByKey('left', 'ArrowUp', false)).toBeNull();
    expect(logic.growthByKey('left', 'Enter', false)).toBeNull();
});

test('a saved size that makes no sense leaves the pane as it comes', () => {
    expect(logic.savedSize('640')).toBe(640);
    for (const saved of [null, '', 'wide', '0', '-20', 'Infinity', '99999']) expect(logic.savedSize(saved), String(saved)).toBeNull();
});
