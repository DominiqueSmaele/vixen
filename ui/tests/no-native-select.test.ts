// Vixen draws its own dropdowns (select-menu.ts): WebKit's native select is a grey macOS
// menu that ignores the theme and can't be styled. This keeps one from coming back.

import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { expect, test } from 'vitest';

const ui = join(import.meta.dirname, '..');

/** Every TypeScript file under ui/, and the page itself. */
function uiFiles(): string[] {
    const files = readdirSync(ui, { recursive: true, encoding: 'utf8' })
        .filter((file) => file.endsWith('.ts') && !file.split(/[\\/]/).includes('node_modules'))
        .map((file) => join(ui, file));
    return [...files, join(ui, 'index.html')];
}

/** A native select written as markup or made in code; built from parts so this file passes its own test. */
const NATIVE_SELECT = new RegExp(['<', 'select\\b', '|', 'createElement\\(\\s*[\'"`]', 'select'].join(''), 'i');

test('no file in the UI draws a native select, only the app’s own dropdown', () => {
    const found = uiFiles().flatMap((file) =>
        readFileSync(file, 'utf8')
            .split('\n')
            .flatMap((line, index) => (NATIVE_SELECT.test(line) ? [`${relative(ui, file)}:${index + 1}: ${line.trim()}`] : [])),
    );
    expect(found, 'use selectMenuHtml from select-menu.ts instead').toEqual([]);
});

test('no file in the UI draws the browser’s own time or date field', () => {
    const native = /type=\\?["'](?:time|date|datetime-local|month|week)["']/;
    const found = uiFiles()
        .filter((file) => !file.includes('/tests/'))
        .filter((file) => native.test(readFileSync(file, 'utf8')));
    expect(found, 'use timePickerHtml from time-picker.ts instead').toEqual([]);
});

test('the check finds a native select in markup and in code', () => {
    expect(NATIVE_SELECT.test(['<', 'select class="input">'].join(''))).toBe(true);
    expect(NATIVE_SELECT.test(['document.createElement(', "'", 'select', "')"].join(''))).toBe(true);
    expect(NATIVE_SELECT.test('selectMenuHtml({ id })')).toBe(false);
    expect(NATIVE_SELECT.test('<div class="select-menu">')).toBe(false);
});
