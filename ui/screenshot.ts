// Take Screenshot, at the end of every right-click menu: drag out any part of the screen,
// Vixen or anything else, and it's on the clipboard, to paste into a message or elsewhere.
import { call, toast } from './app.ts';
import { ContextMenu } from './context-menu.ts';

export async function takeScreenshot(): Promise<void> {
    // The menu is gone before macOS's crosshair comes up, so it isn't in the picture.
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    const taken = await call<boolean>('take_screenshot').catch(() => false);
    if (taken) toast('The screenshot is on the clipboard. Paste it into a message with ⌘V, or anywhere else.');
}

export function initScreenshots(): void {
    ContextMenu.offerEverywhere(() => [{ label: 'Take Screenshot…', run: () => void takeScreenshot() }]);
}
