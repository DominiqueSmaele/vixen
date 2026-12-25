// What can go along with a message: which files a composer takes, and the chip a file shows as.
// No DOM, no Tauri; attachments.ts reads the files and agents.ts draws them.

const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
/** The limits `agents/attachments.rs` holds messages to. */
const MAX_IMAGES = 6;
const MAX_IMAGE_BYTES = 5 * 1024 * 1024;
const MAX_FILES = 10;
const MAX_FILE_BYTES = 100 * 1024 * 1024;

/** A file as it was pasted, dropped or picked. */
export type Picked = { type: string; size: number; folder?: boolean };

/** Whether models are shown this file itself; the agent reads any other from where Vixen keeps it. */
export function isImage(file: Pick<Picked, 'type'>): boolean {
    return IMAGE_TYPES.includes(file.type);
}

/** Which files a message can take, with `already` attached, and why any were left out. */
export function attachable<T extends Picked>(picked: T[], already: { images: number; files: number }): { take: T[]; problem: string | null } {
    const problems: string[] = [];
    const leaveOut = (files: T[], fits: (file: T, index: number) => boolean, problem: string): T[] => {
        const kept = files.filter(fits);
        if (kept.length < files.length) problems.push(problem);
        return kept;
    };
    const files = leaveOut(picked, (file) => !file.folder, 'Folders can’t be attached. Zip them first.');
    const images = leaveOut(files.filter(isImage), (file) => file.size <= MAX_IMAGE_BYTES, 'Images over 5 MB were left out.');
    const others = leaveOut(
        files.filter((file) => !isImage(file)),
        (file) => file.size <= MAX_FILE_BYTES,
        'Files over 100 MB were left out.',
    );
    const take = new Set([
        ...leaveOut(images, (_, index) => index < MAX_IMAGES - already.images, `Up to ${MAX_IMAGES} images per message. Send the rest next.`),
        ...leaveOut(others, (_, index) => index < MAX_FILES - already.files, `Up to ${MAX_FILES} files per message. Send the rest next.`),
    ]);
    return { take: files.filter((file) => take.has(file)), problem: problems[0] ?? null };
}

/** "820 B", "1.4 KB", "12.0 MB". */
export function fileSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}
