// Puts the look picked in Settings on the page: text sizes, the code font and the colours of
// changes, as CSS variables and an attribute styles.css uses. Views that draw by hand, such as the terminal, listen for `vixen:look-changed`.

import * as Look from './look-logic.ts';
import type { Preferences } from './rust/Preferences.ts';

let current: Look.Look = Look.lookOf({});

/** How Vixen looks now. Until the settings have loaded, that's the default look. */
export function look(): Look.Look {
    return current;
}

/** Show Vixen as `preferences` say, at once. */
export function applyLook(preferences: Partial<Preferences>): void {
    const next = Look.lookOf(preferences);
    if (JSON.stringify(next) === JSON.stringify(current)) return;
    current = next;
    const root = document.documentElement;
    root.style.setProperty('--text-scale', String(next.textScale));
    root.style.setProperty('--code-scale', String(next.codeScale));
    root.style.setProperty('--mono', Look.monoFonts(next.codeFont));
    root.dataset.diffColors = next.diffColors;
    window.dispatchEvent(new CustomEvent('vixen:look-changed'));
}
