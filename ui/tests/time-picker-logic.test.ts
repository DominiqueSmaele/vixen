import { expect, test } from 'vitest';
import { TimePicker } from '../time-picker-logic.ts';

const daily = { minutesOnly: false, hour: '09' };
const hourly = { minutesOnly: true, hour: '09' };

test('a time is read however people write it', () => {
    const times: Record<string, string> = {
        '9': '09:00',
        '17': '17:00',
        '930': '09:30',
        '1730': '17:30',
        '9:5': '09:05',
        '17.30': '17:30',
        '17h30': '17:30',
        ' 09:07 ': '09:07',
        '5pm': '17:00',
        '5:30 PM': '17:30',
        '5:30 p.m.': '17:30',
        '12am': '00:00',
        '12 pm': '12:00',
        '0:00': '00:00',
    };
    for (const [typed, time] of Object.entries(times)) expect(TimePicker.parse(typed, daily), typed).toBe(time);
});

test('what isn’t a time is not guessed at', () => {
    for (const typed of ['', '24:00', '9:60', '13pm', '0am', 'noon', '9:', '12345', '-1']) expect(TimePicker.parse(typed, daily), typed).toBeNull();
});

test('for every hour only the minutes count, and the hour is kept', () => {
    for (const typed of [':15', '15', '00:15', '9:15']) expect(TimePicker.parse(typed, hourly), typed).toBe('09:15');
    expect(TimePicker.parse(':5', hourly)).toBe('09:05');
    for (const typed of ['60', ':', '', '5pm']) expect(TimePicker.parse(typed, hourly), typed).toBeNull();
    expect([TimePicker.shown('09:15', true), TimePicker.shown('09:15', false)]).toEqual([':15', '09:15']);
});

test('the arrows step by an hour or to the next five minutes, and go round at midnight', () => {
    expect(TimePicker.step('23:30', 'hour', true, false)).toBe('00:30');
    expect(TimePicker.step('00:30', 'hour', false, false)).toBe('23:30');
    expect(TimePicker.step('09:07', 'minute', true, false)).toBe('09:10');
    expect(TimePicker.step('09:07', 'minute', false, false)).toBe('09:05');
    expect(TimePicker.step('23:55', 'minute', true, false)).toBe('00:00');
    expect(TimePicker.step('00:00', 'minute', false, false)).toBe('23:55');
    expect(TimePicker.step('09:55', 'minute', true, true), 'the hour stays when only minutes count').toBe('09:00');
    expect(TimePicker.step('09:00', 'minute', false, true)).toBe('09:55');
});
