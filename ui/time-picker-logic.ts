// Reading and stepping the times typed in a time field: kept apart from time-picker.ts, which
// draws it, so it can be tested without a browser. Times are "HH:MM", in 24 hours.

/** How a field reads what's typed. `hour` is kept while only the minutes count, as for every hour. */
export type TimeStyle = { minutesOnly: boolean; hour: string };

const two = (value: number): string => String(value).padStart(2, '0');

/** The time typed, as "HH:MM", or null when it isn't one: 9, 930, 9:30, 17.30 and 5:30 pm all are. */
function parse(text: string, { minutesOnly, hour }: TimeStyle): string | null {
    const typed = text.trim().toLowerCase();
    if (minutesOnly) {
        const minute = /^(?:\d{0,2}:)?(\d{1,2})$/.exec(typed)?.[1];
        return minute !== undefined && Number(minute) < 60 ? `${hour}:${two(Number(minute))}` : null;
    }
    const found = /^(\d{1,2})(?:[:.h ](\d{1,2})|(\d{2}))?\s*(?:([ap])\.?m?\.?)?$/.exec(typed);
    if (!found) return null;
    const [, hours, afterMark, joined, half] = found;
    let at = Number(hours);
    const minute = Number(afterMark ?? joined ?? 0);
    if (half) {
        if (at < 1 || at > 12) return null;
        at = (at % 12) + (half === 'p' ? 12 : 0);
    }
    return at < 24 && minute < 60 ? `${two(at)}:${two(minute)}` : null;
}

/** The time as its field shows it: "09:15", or ":15" when only the minutes count. */
function shown(time: string, minutesOnly: boolean): string {
    return minutesOnly ? `:${time.split(':')[1] ?? '00'}` : time;
}

/** The time an arrow key moves to: an hour, or to the next five minutes, going round at either end. */
function step(time: string, unit: 'hour' | 'minute', up: boolean, minutesOnly: boolean): string {
    const [hour = 0, minute = 0] = time.split(':').map(Number);
    if (unit === 'hour') return `${two((hour + (up ? 1 : 23)) % 24)}:${two(minute)}`;
    const next = up ? Math.floor(minute / 5) * 5 + 5 : Math.ceil(minute / 5) * 5 - 5;
    if (minutesOnly) return `${two(hour)}:${two((next + 60) % 60)}`;
    const total = (hour * 60 + next + 1440) % 1440;
    return `${two(Math.floor(total / 60))}:${two(total % 60)}`;
}

export const TimePicker = { parse, shown, step, two };
