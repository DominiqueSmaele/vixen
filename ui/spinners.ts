// Keeps every spinner turning in step. One that's drawn again, as when a tool call beside it
// ends, goes on from where the others are instead of starting over at the top.

/** Put each spinner on the page's own clock as it starts. Called once, at start. */
export function installSpinners(): void {
    document.addEventListener('animationstart', (event) => {
        if (event.animationName !== 'spin' || !(event.target instanceof Element)) return;
        for (const animation of event.target.getAnimations()) animation.startTime = 0;
    });
}
