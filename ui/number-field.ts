// A small number with − and + beside it, in place of the browser's own arrows, which ignore the theme.

import { escapeHtml } from './app.ts';

/** A number field whose value is in the input `#id`; `name` is what its buttons say they change. */
export function numberFieldHtml({ id, name, value, min, max }: { id: string; name: string; value: number; min: number; max: number }): string {
    const button = (step: number, sign: string, label: string) =>
        `<button type="button" tabindex="-1" data-number-step="${step}" aria-label="${escapeHtml(`${label} ${name}`)}">${sign}</button>`;
    return `
        <div class="number-field">
            ${button(-1, '−', 'Lower')}
            <input id="${escapeHtml(id)}" type="number" aria-label="${escapeHtml(name)}" min="${min}" max="${max}" value="${value}">
            ${button(1, '+', 'Raise')}
        </div>`;
}

/** Make every number field on the page work. Called once, at start. */
export function installNumberFields(): void {
    document.addEventListener('click', (event) => {
        const button = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-number-step]') : null;
        const input = button?.parentElement?.querySelector('input');
        if (!button || !input) return;
        // These stay within the field's min and max by themselves.
        if (Number(button.dataset.numberStep) > 0) input.stepUp();
        else input.stepDown();
        input.dispatchEvent(new Event('change', { bubbles: true }));
    });
}
