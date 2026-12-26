// How Vixen looks: the sizes and the font from Settings, made safe for CSS. No DOM, no Tauri,
// so it can be tested without a browser.

import type { ToolCalls } from './agents-logic.ts';
import type { Preferences } from './rust/Preferences.ts';

/** The text sizes in Settings, by the preference that holds each. */
type SizeKey = 'interface_size' | 'code_size' | 'terminal_size';

/** The preferences a look is made from. Missing ones, as an older Vixen sends them, get today's look. */
type LookPreferences = Partial<Pick<Preferences, SizeKey | 'code_font' | 'diff_layout' | 'diff_hide_whitespace' | 'diff_colors' | 'tool_calls'>>;

/** How Vixen looks now, with every value in range. */
type Look = {
    /** What the interface's and code's font sizes are multiplied by; 1 is the default. */
    textScale: number;
    codeScale: number;
    /** The terminal's font size, in pixels. */
    terminalSize: number;
    /** The font for code and the terminal; empty is Vixen's own choice. */
    codeFont: string;
    /** Changes are drawn with the old and new file beside each other, where there's room. */
    sideBySide: boolean;
    /** Lines whose whitespace alone changed are left out of the changes. */
    hideWhitespace: boolean;
    /** Which colours added and removed lines have: a value of `diffColors`. */
    diffColors: string;
    /** Which tool calls conversations show. */
    toolCalls: ToolCalls;
};

/** Each size's range and default, in pixels. `SIZES` in config.rs holds the same ranges. */
const SIZES: Record<SizeKey, { min: number; max: number; standard: number }> = {
    interface_size: { min: 11, max: 16, standard: 13 },
    code_size: { min: 9, max: 20, standard: 12 },
    terminal_size: { min: 9, max: 24, standard: 12.5 },
};

/** How much one press on + or − changes a size, in pixels. */
const SIZE_STEP = 0.5;

/** How Settings offers to lay out changes. */
const diffLayouts = [
    { value: 'stacked', label: 'Stacked' },
    { value: 'side_by_side', label: 'Side by side' },
];

/** The colours Settings offers for removed and added lines. */
const diffColors = [
    { value: 'red_green', label: 'Red and green' },
    { value: 'blue_orange', label: 'Blue and orange' },
];

/** Which tool calls Settings offers to show in conversations. */
const toolCalls: { value: ToolCalls; label: string }[] = [
    { value: 'all', label: 'Show all' },
    { value: 'hide_successful', label: 'Hide successful' },
    { value: 'hide_all', label: 'Hide all' },
];

function isSizeKey(key: string | undefined): key is SizeKey {
    return key !== undefined && Object.hasOwn(SIZES, key);
}

/** `value` within the range of size `key`; its default when it's no number at all. */
function clampSize(key: SizeKey, value: unknown): number {
    const { min, max, standard } = SIZES[key];
    return typeof value === 'number' && Number.isFinite(value) ? Math.min(Math.max(value, min), max) : standard;
}

/** Size `key` a step up (1) or down (-1) from `value`, no further than its range goes. */
function stepSize(key: SizeKey, value: unknown, direction: 1 | -1): number {
    return clampSize(key, clampSize(key, value) + direction * SIZE_STEP);
}

/**
 * `text` as a CSS string. Everything but letters, digits, spaces, dashes and underscores is
 * written as its code, so nothing in a font's name can end the string or the rule it's in.
 */
function cssString(text: string): string {
    return `"${text.replace(/[^\p{L}\p{N} _-]/gu, (character) => `\\${character.codePointAt(0)?.toString(16) ?? ''} `)}"`;
}

/** The value of `--mono`: the font picked, then Vixen's own for when this Mac doesn't have it. */
function monoFonts(font: string): string {
    const name = font.trim();
    return name ? `${cssString(name)}, var(--mono-default)` : 'var(--mono-default)';
}

/** The fonts to show code in: Vixen's own first, and the saved one even when this Mac doesn't have it. */
function codeFonts(installed: string[], saved: string): { value: string; label: string; own?: boolean }[] {
    const missing = saved && !installed.includes(saved) ? [{ value: saved, label: saved, own: true }] : [];
    return [{ value: '', label: 'SF Mono (default)' }, ...missing, ...installed.map((font) => ({ value: font, label: font }))];
}

function lookOf(preferences: LookPreferences): Look {
    const scale = (key: SizeKey) => clampSize(key, preferences[key]) / SIZES[key].standard;
    return {
        textScale: scale('interface_size'),
        codeScale: scale('code_size'),
        terminalSize: clampSize('terminal_size', preferences.terminal_size),
        codeFont: (preferences.code_font ?? '').trim(),
        sideBySide: preferences.diff_layout === 'side_by_side',
        hideWhitespace: preferences.diff_hide_whitespace ?? false,
        diffColors: preferences.diff_colors === 'blue_orange' ? 'blue_orange' : 'red_green',
        // A choice this Vixen doesn't know hides nothing.
        toolCalls: toolCalls.find(({ value }) => value === preferences.tool_calls)?.value ?? 'all',
    };
}

export { SIZES, clampSize, codeFonts, cssString, diffColors, diffLayouts, isSizeKey, lookOf, monoFonts, stepSize, toolCalls };
export type { Look, SizeKey };
