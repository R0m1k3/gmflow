// Tests de la saisie du CA RTMP : `npm test` (node --test).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { decaler, lireCa, texteCa } from './rtmpOutils.ts';

test('lireCa lit les formes usuelles', () => {
  assert.equal(lireCa('398781'), 398781);
  assert.equal(lireCa('398 781,00'), 398781);
  assert.equal(lireCa('398 781,5'), 398781.5);
  assert.equal(lireCa('398781.25'), 398781.25);
});

test('lireCa refuse le reste', () => {
  for (const t of ['', 'abc', '12,345', '-5', '1e3', '12,3,4']) assert.equal(lireCa(t), null, t);
});

test('texteCa écrit avec la virgule', () => {
  assert.equal(texteCa(398781), '398781');
  assert.equal(texteCa(396101.44), '396101,44');
});

test('decaler passe les années', () => {
  assert.equal(decaler('2026-01', -1), '2025-12');
  assert.equal(decaler('2026-12', 1), '2027-01');
  assert.equal(decaler('2026-11', 0), '2026-11');
});
