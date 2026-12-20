import { expect, test } from 'vitest';
import { prettyJson } from '../json-logic.ts';

test('json is laid out as JSON.stringify lays it out, two spaces deep', () => {
    const samples = [
        '{"id":"evt_1","data":{"object":{"amount":1200,"tags":["a","b"],"paid":true,"refund":null}}}',
        '[1, 2, {"a": [], "b": {}}]',
        '  {\n "nested" : [ [ ], { } , [ 1 ] ] }  ',
        '"just a string"',
        '42',
        '{"quote":"she said \\"hi\\", then: {left}","path":"C:\\\\temp"}',
    ];
    for (const sample of samples) expect(prettyJson(sample), sample).toBe(JSON.stringify(JSON.parse(sample), null, 2));
});

test('numbers keep the digits they were sent with, past what JavaScript can count exactly', () => {
    expect(prettyJson('{"id":12345678901234567890,"price":1.0,"tiny":1e-7}')).toBe('{\n  "id": 12345678901234567890,\n  "price": 1.0,\n  "tiny": 1e-7\n}');
});

test('strings keep their escapes as they were sent', () => {
    expect(prettyJson('{"name":"Jos\\u00e9"}')).toBe('{\n  "name": "Jos\\u00e9"\n}');
});

test('text that is not json is left for the caller to show as it came', () => {
    expect(prettyJson('{not json')).toBeNull();
    expect(prettyJson('')).toBeNull();
    expect(prettyJson('{"a":1} trailing')).toBeNull();
});
