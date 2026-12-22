import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ecrirePrix, lireNombre, lirePrix } from './palettesOutils.ts';

test('nombre de palettes : entier, vide = 0', () => {
  assert.equal(lireNombre(''), 0);
  assert.equal(lireNombre(' 53 '), 53);
  assert.equal(lireNombre('1 200'), 1200);
  for (const t of ['5,5', '-3', 'dix', '12345']) assert.equal(lireNombre(t), null, t);
});

test('prix : positif, virgule ou point', () => {
  assert.equal(lirePrix('4,25'), 4.25);
  assert.equal(lirePrix('1.1 €'), 1.1);
  for (const t of ['', '0', '0,00', '-1', '4,12345', 'x']) assert.equal(lirePrix(t), null, t);
});

test('prix affiché dans le champ', () => {
  assert.equal(ecrirePrix(null), '');
  assert.equal(ecrirePrix(4), '4,00');
  assert.equal(ecrirePrix(4.5), '4,50');
  assert.equal(ecrirePrix(4.125), '4,125');
});
