// The built-in terminal's pure logic: its colours, from the app's own.

import type { ITheme } from '@xterm/xterm';

/** The sixteen ANSI colours, chosen to read well on Vixen's dark surface. */
const darkPalette = {
    black: '#25252b',
    red: '#f87171',
    green: '#34d399',
    yellow: '#fbbf24',
    blue: '#7aa2ff',
    magenta: '#a99fff',
    cyan: '#5fd4e6',
    white: '#d4d4dc',
    brightBlack: '#6a6a74',
    brightRed: '#fca5a5',
    brightGreen: '#6ee7b7',
    brightYellow: '#fcd34d',
    brightBlue: '#a5c0ff',
    brightMagenta: '#c9c2ff',
    brightCyan: '#99e6f2',
    brightWhite: '#f3f3f6',
};

/** The sixteen ANSI colours, dark enough to read on Vixen's white surface. */
const lightPalette = {
    black: '#1c1c22',
    red: '#c81e1e',
    green: '#13803d',
    yellow: '#a15c00',
    blue: '#2754c5',
    magenta: '#5b47e0',
    cyan: '#0e7490',
    white: '#a3a3ad',
    brightBlack: '#6b6b76',
    brightRed: '#dc2626',
    brightGreen: '#16a34a',
    brightYellow: '#b45309',
    brightBlue: '#3b6ae0',
    brightMagenta: '#7c6cff',
    brightCyan: '#0891b2',
    brightWhite: '#d4d4dc',
};

/**
 * The terminal's colours: its background, text and cursor are the app's surface, text and
 * accent, read through `read` (a CSS variable's value), so it follows light and dark mode.
 */
function terminalTheme(dark: boolean, read: (variable: string) => string): ITheme {
    const fallback = dark ? { surface: '#141417', text: '#f3f3f6', accent: '#7c6cff' } : { surface: '#ffffff', text: '#1c1c22', accent: '#5b47e0' };
    const background = read('--surface') || fallback.surface;
    const accent = read('--accent') || fallback.accent;
    return {
        ...(dark ? darkPalette : lightPalette),
        background,
        foreground: read('--text') || fallback.text,
        cursor: accent,
        cursorAccent: background,
        selectionBackground: dark ? 'rgba(124, 108, 255, 0.35)' : 'rgba(91, 71, 224, 0.2)',
        scrollbarSliderBackground: dark ? 'rgba(124, 108, 255, 0.5)' : 'rgba(91, 71, 224, 0.5)',
        scrollbarSliderHoverBackground: accent,
        scrollbarSliderActiveBackground: accent,
    };
}

export { terminalTheme };
