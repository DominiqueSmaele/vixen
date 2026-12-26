import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from 'vitest';
import * as logic from '../look-logic.ts';

test('settings without sizes or a font look as Vixen always did', () => {
    expect(logic.lookOf({})).toEqual({
        textScale: 1,
        codeScale: 1,
        terminalSize: 12.5,
        codeFont: '',
        sideBySide: false,
        hideWhitespace: false,
        diffColors: 'red_green',
        toolCalls: 'all',
    });
    expect(logic.lookOf({ interface_size: 13, code_size: 12, terminal_size: 12.5, code_font: '  ' })).toEqual(logic.lookOf({}));
    expect(logic.monoFonts('')).toBe('var(--mono-default)');
});

test('each size scales its own text', () => {
    const look = logic.lookOf({ interface_size: 14.3, code_size: 18, terminal_size: 10 });
    expect(look.textScale).toBeCloseTo(1.1);
    expect([look.codeScale, look.terminalSize]).toEqual([1.5, 10]);
});

test('changes are drawn as Settings says, and as before for a choice this Vixen doesn’t know', () => {
    expect(logic.lookOf({ diff_layout: 'side_by_side', diff_hide_whitespace: true, diff_colors: 'blue_orange' })).toMatchObject({
        sideBySide: true,
        hideWhitespace: true,
        diffColors: 'blue_orange',
    });
    expect(logic.lookOf({ tool_calls: 'hide_all' }).toolCalls).toBe('hide_all');
    expect(logic.lookOf({ diff_layout: 'three_way', diff_colors: 'pink', tool_calls: 'only_edits' })).toEqual(logic.lookOf({}));
    expect(logic.diffLayouts.map(({ value }) => value)).toEqual(['stacked', 'side_by_side']);
    expect(logic.diffColors.map(({ value }) => value)).toEqual(['red_green', 'blue_orange']);
    expect(logic.toolCalls.map(({ value }) => value)).toEqual(['all', 'hide_successful', 'hide_all']);
});

test('a size stays within its range, and one that is no number is the default', () => {
    expect(logic.clampSize('interface_size', 90)).toBe(16);
    expect(logic.clampSize('terminal_size', -3)).toBe(9);
    for (const value of [undefined, null, '14', Number.NaN, Infinity]) expect(logic.clampSize('code_size', value)).toBe(12);
    expect(logic.stepSize('terminal_size', 12.5, 1)).toBe(13);
    expect(logic.stepSize('interface_size', 16, 1)).toBe(16);
    expect(logic.stepSize('interface_size', 11, -1)).toBe(11);
});

test('a font’s name can’t end the CSS string it’s written in', () => {
    expect(logic.monoFonts(' Fira Code ')).toBe('"Fira Code", var(--mono-default)');
    expect(logic.cssString('源ノ角ゴシック')).toBe('"源ノ角ゴシック"');
    expect(logic.cssString('a"; } body { display: none')).toBe('"a\\22 \\3b  \\7d  body \\7b  display\\3a  none"');
    expect(logic.cssString('a\\')).toBe('"a\\5c "');
    expect(logic.cssString('a\n</style>')).not.toMatch(/[\n<>/]/);
});

test('Settings offers Vixen’s own font first and keeps a saved one this Mac doesn’t have', () => {
    expect(logic.codeFonts(['Menlo', 'Monaco'], 'Menlo').map(({ value }) => value)).toEqual(['', 'Menlo', 'Monaco']);
    expect(logic.codeFonts(['Menlo'], 'Fira Code').map(({ label }) => label)).toEqual(['SF Mono (default)', 'Fira Code', 'Menlo']);
    expect(logic.codeFonts([], '').map(({ value }) => value)).toEqual(['']);
});

test('every font size follows the sizes in Settings', () => {
    const css = readFileSync(join(import.meta.dirname, '../styles.css'), 'utf8');
    const fixed = [...css.matchAll(/^\s*font(?:-size)?:[^;]*\d(?:px|pt|rem)\b[^;]*;/gm)]
        .map(([rule]) => rule.trim())
        .filter((rule) => !/\* var\(--(text|code)-scale\)\)/.test(rule));
    expect(fixed, 'write calc(12px * var(--text-scale)), or --code-scale for code').toEqual(['font-size: 8.5px;']);
});
