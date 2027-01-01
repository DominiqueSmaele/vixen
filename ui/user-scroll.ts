// Scrolling the user does, apart from scrolling Vixen does: a conversation scrolls by itself
// while an agent writes, which mustn't close a menu that's open over it.

/** How long after the wheel turned a scroll still counts as the user's. */
const WHEEL_MS = 250;

/** Run `then` when the user scrolls something. What they scrolled is the event's target. */
export function onUserScroll(then: (event: Event) => void): void {
    let turned = -Infinity;
    let over: EventTarget | null = null;
    document.addEventListener(
        'wheel',
        (event) => {
            turned = performance.now();
            over = event.target;
        },
        { capture: true, passive: true },
    );
    document.addEventListener(
        'scroll',
        (event) => {
            // Only what's under the pointer: the conversation may scroll by itself at the same moment.
            const under = over instanceof Node && event.target instanceof Node && event.target.contains(over);
            if (under && performance.now() - turned < WHEEL_MS) then(event);
        },
        true,
    );
}
