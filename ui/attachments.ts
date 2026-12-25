// Reads what the user pastes, drops or picks for a message. Images are held here until they're
// sent; any other file goes to Vixen piece by piece as it's attached, so a large one never has to
// fit in memory. Uses call, invoke and toast from app.ts; agents.ts draws them in the composer.

import { call, invoke, toast } from './app.ts';
import { isImage } from './attachments-logic.ts';

/** How much of a file goes to Vixen at a time. */
const PIECE_BYTES = 4 * 1024 * 1024;

/** An image waiting in a composer: what Vixen takes, and a data URL to show it. */
export type WaitingImage = { kind: 'image'; media_type: string; data: string; url: string };

/** Any other file waiting in a composer. */
export type WaitingFile = {
    kind: 'file';
    name: string;
    size: number;
    /** What Vixen calls it, once it has all of it. */
    id: Promise<string>;
    state: 'adding' | 'ready' | 'failed' | 'removed';
};

export type WaitingAttachment = WaitingImage | WaitingFile;

/** What was picked, and whether it's a folder. */
export type PickedFile = { file: File; type: string; size: number; folder: boolean };

/** The files of a paste or drop. To be called while its event is handled: they're gone after. */
export function pickedFrom(transfer: DataTransfer | null): PickedFile[] {
    const entries = [...(transfer?.items ?? [])].flatMap((item) => (item.kind === 'file' ? [item.webkitGetAsEntry()] : []));
    const folders = new Set(entries.flatMap((entry) => (entry?.isDirectory ? [entry.name] : [])));
    return picked([...(transfer?.files ?? [])], folders);
}

export function picked(files: File[], folders = new Set<string>()): PickedFile[] {
    return files.map((file) => ({ file, type: file.type, size: file.size, folder: folders.has(file.name) }));
}

/** Start taking in a file; `changed` hears when it's all there, or can't be. */
export function waitFor({ file }: PickedFile, changed: () => void): Promise<WaitingAttachment> {
    if (isImage(file)) return readImage(file);
    const waiting: WaitingFile = { kind: 'file', name: file.name, size: file.size, id: Promise.resolve(''), state: 'adding' };
    waiting.id = upload(file, waiting);
    waiting.id
        .then(
            () => {
                if (waiting.state === 'adding') waiting.state = 'ready';
            },
            () => (waiting.state = 'failed'),
        )
        .finally(changed);
    return Promise.resolve(waiting);
}

async function upload(file: File, waiting: WaitingFile): Promise<string> {
    const id = await call<string>('start_attachment', { name: file.name, size: file.size });
    try {
        for (let at = 0; at < file.size && waiting.state === 'adding'; at += PIECE_BYTES) {
            const piece = await file
                .slice(at, at + PIECE_BYTES)
                .arrayBuffer()
                .catch(() => {
                    // Moved or changed since, or a folder that looks like a file, such as an app.
                    toast(`“${file.name}” can’t be read.`, 'error');
                    throw new Error('unreadable');
                });
            await call('add_to_attachment', new Uint8Array(piece), { headers: { attachment: id } });
        }
    } catch (error) {
        letGo(id);
        throw error;
    }
    return id;
}

function letGo(file: string): void {
    invoke('discard_attachment', { file }).catch(() => {});
}

/** Take an attachment off its message: Vixen forgets the file too. */
export function remove(attachment: WaitingAttachment): void {
    if (attachment.kind !== 'file') return;
    attachment.state = 'removed';
    attachment.id.then(letGo, () => {});
}

/** The images of a message, as Vixen takes them. */
export function imagesOf(attachments: WaitingAttachment[]): { media_type: string; data: string }[] {
    return attachments.flatMap((attachment) => (attachment.kind === 'image' ? [{ media_type: attachment.media_type, data: attachment.data }] : []));
}

/** What Vixen calls the message's other files, once it has them all. Fails when one couldn't be read. */
export function filesOf(attachments: WaitingAttachment[]): Promise<string[]> {
    return Promise.all(attachments.flatMap((attachment) => (attachment.kind === 'file' ? [attachment.id] : [])));
}

function readImage(file: File): Promise<WaitingImage> {
    return new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => {
            const url = typeof reader.result === 'string' ? reader.result : '';
            resolve({ kind: 'image', media_type: file.type, data: url.slice(url.indexOf(',') + 1), url });
        };
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(file);
    });
}
