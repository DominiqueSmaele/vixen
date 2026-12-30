import { expect, test } from 'vitest';
import * as logic from '../terminal-logic.ts';

test("the terminal takes the app's surface, text and accent, in light and dark", () => {
    const variables: Record<string, string> = { '--surface': '#101010', '--text': '#eeeeee', '--accent': '#8877ff' };
    const theme = logic.terminalTheme(true, (name) => variables[name] ?? '');
    expect([theme.background, theme.foreground, theme.cursor, theme.cursorAccent]).toStrictEqual(['#101010', '#eeeeee', '#8877ff', '#101010']);
    expect(theme.scrollbarSliderHoverBackground, 'its scrollbar in the app’s colour').toBe('#8877ff');
    expect(logic.terminalTheme(false, () => '').background, 'without the variables, the plain light colours').toBe('#ffffff');
    expect(logic.terminalTheme(true, () => '').red).not.toBe(logic.terminalTheme(false, () => '').red);
});
