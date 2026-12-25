import { expect, test } from 'vitest';
import * as logic from '../attachments-logic.ts';

const MB = 1024 * 1024;
const none = { images: 0, files: 0 };
const png = { type: 'image/png', size: 1000 };
const pdf = { type: 'application/pdf', size: 1000 };

test('a message takes a few small images, and says why it left others out', () => {
    expect(logic.attachable([png], none)).toStrictEqual({ take: [png], problem: null });
    expect(logic.attachable([{ type: 'image/png', size: 6 * MB }], none)).toStrictEqual({ take: [], problem: 'Images over 5 MB were left out.' });
    const crowded = logic.attachable([png, { ...png }, { ...png }], { images: 5, files: 0 });
    expect(crowded.take.length).toBe(1);
    expect(crowded.problem).toMatch(/Up to 6 images/);
});

test('a message takes files of any kind beside its images, each within its own limit', () => {
    const log = { type: '', size: 90 * MB };
    const heic = { type: 'image/heic', size: 8 * MB };
    expect(logic.attachable([pdf, png, log, heic], { images: 5, files: 7 })).toStrictEqual({ take: [pdf, png, log, heic], problem: null });
    expect(logic.attachable([pdf, { type: '', size: 101 * MB }], none)).toStrictEqual({ take: [pdf], problem: 'Files over 100 MB were left out.' });
    expect(logic.attachable([pdf, { ...pdf }], { images: 0, files: 9 })).toStrictEqual({ take: [pdf], problem: 'Up to 10 files per message. Send the rest next.' });
    expect(logic.attachable([pdf], { images: 0, files: 12 }).take).toStrictEqual([]);
});

test('a folder is refused, and the files beside it are taken', () => {
    expect(logic.attachable([{ type: '', size: 96, folder: true }, pdf], none)).toStrictEqual({ take: [pdf], problem: 'Folders can’t be attached. Zip them first.' });
});

test('a file’s size reads in the unit that fits it', () => {
    expect([0, 820, 1434, 12 * MB].map(logic.fileSize)).toStrictEqual(['0 B', '820 B', '1.4 KB', '12.0 MB']);
});
