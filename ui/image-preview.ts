// Images in a conversation open large on a click: what the user attached, screenshots an
// agent took, and those waiting in the composer. A click anywhere or Escape closes it.

/** The images that open large. */
const PREVIEWED = '.message-image, .tool-image, .composer-image img, .compare-single img';

let preview: HTMLDivElement | null = null;

export function openImagePreview(source: string, label: string): void {
    closeImagePreview();
    preview = document.createElement('div');
    preview.className = 'image-preview';
    preview.setAttribute('role', 'dialog');
    preview.setAttribute('aria-label', label);
    const image = document.createElement('img');
    image.src = source;
    image.alt = label;
    preview.append(image);
    preview.addEventListener('click', closeImagePreview);
    document.body.append(preview);
}

export function closeImagePreview(): void {
    preview?.remove();
    preview = null;
}

export function installImagePreview(): void {
    document.addEventListener('click', (event) => {
        const image = event.target instanceof Element ? event.target.closest<HTMLImageElement>(PREVIEWED) : null;
        // Not one still loading: it has nothing to show yet.
        if (!image?.src) return;
        event.preventDefault();
        openImagePreview(image.src, image.alt || 'Image');
    });
    // Before anything else hears Escape, so it doesn't also close the task or the panel.
    document.addEventListener(
        'keydown',
        (event) => {
            if (event.key !== 'Escape' || !preview) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            closeImagePreview();
        },
        true,
    );
}
