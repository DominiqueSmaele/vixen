// The tabs of the Services view: services and languages. Each has its own subtitle and buttons in
// the header; app.ts and languages.ts draw what's in them.
import { closest, need } from './app.ts';
import { nextTab, SERVICES_TABS, type ServicesTab, tabOrDefault } from './services-logic.ts';

const KEPT = 'vixen.services.tab';
const view: { tab: ServicesTab; subtitles: Record<ServicesTab, string> } = {
    tab: tabOrDefault(localStorage.getItem(KEPT)),
    subtitles: { services: '', languages: '' },
};

/** Say how things stand in a tab, under the page's title while that tab is open. */
function setServicesSubtitle(tab: ServicesTab, text: string): void {
    view.subtitles[tab] = text;
    if (view.tab === tab) need('#services-subtitle').textContent = text;
}

function showServicesTab(tab: ServicesTab): void {
    const moved = view.tab !== tab;
    view.tab = tab;
    localStorage.setItem(KEPT, tab);
    document.querySelectorAll<HTMLElement>('[data-services-for]').forEach((part) => (part.hidden = part.dataset.servicesFor !== tab));
    document.querySelectorAll<HTMLElement>('[data-services-tab]').forEach((button) => {
        const open = button.dataset.servicesTab === tab;
        button.classList.toggle('active', open);
        button.setAttribute('aria-selected', String(open));
        button.tabIndex = open ? 0 : -1;
    });
    need('#services-subtitle').textContent = view.subtitles[tab];
    if (moved) need('#view-services .page-body').scrollTop = 0;
}

function initServicesTabs(): void {
    const tabs = need('.services-tabs');
    tabs.addEventListener('click', (event) => {
        const tab = SERVICES_TABS.find((known) => known === closest(event, '[data-services-tab]')?.dataset.servicesTab);
        if (tab) showServicesTab(tab);
    });
    tabs.addEventListener('keydown', (event) => {
        const next = nextTab(view.tab, event.key);
        if (!next) return;
        event.preventDefault();
        showServicesTab(next);
        need(`[data-services-tab="${next}"]`).focus();
    });
    showServicesTab(view.tab);
}

export { initServicesTabs, setServicesSubtitle, showServicesTab };
