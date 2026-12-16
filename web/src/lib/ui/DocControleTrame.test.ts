// Tests de la ligne d'état du contrôle de la trame : `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ControleTrame } from '#lib/types.ts';
import { ecartsDe, ligneControle } from './DocControleTrame.ts';

function controle(m: Partial<ControleTrame['arithmetique']>, k: Partial<ControleTrame['claude']> = {}): ControleTrame {
  return {
    arithmetique: { total_controle: true, total_trame: null, total_pieces: null, total_ecart: false, note: null, rangees: 3, ecarts: [], ...m },
    claude: { etat: 'non_applicable', a_refaire: false, resultat: null, ecarts: [], modele: null, cout_usd: null, verifie_le: null, message: null, ...k },
    grave: false
  };
}
const ecart = (gravite: 'grave' | 'a_regarder') => ({ gravite, rangee: 1, article: 'A', colonne: 'PrixAchat', valeur_trame: '0,02', valeur_imprimee: '0,62', message: 'm' });
const resultat = { lignes_conformes: 12, ecarts: [], articles_manquants: [], rangees_en_trop: [], ambiguites: [], total: { trame: null, imprime: null, coherent: true }, resume: '' };

test('total de la trame différent du HT : phrase avec les deux montants', () => {
  const l = ligneControle(controle({ total_ecart: true, total_trame: 36.16, total_pieces: 557.7, ecarts: [ecart('grave')] }));
  assert.equal(l?.ton, 'erreur');
  assert.match(l?.texte ?? '', /36,16 € ≠ HT de la pièce 557,70 €/);
});

test('relecture faite sans écart : lignes conformes', () => {
  const l = ligneControle(controle({}, { etat: 'fait', resultat }));
  assert.deepEqual(l, { ton: 'ok', texte: 'Vérifiée par Claude : 12 lignes conformes' });
});

test('relecture en cours, en échec, avec écarts à regarder', () => {
  assert.equal(ligneControle(controle({}, { etat: 'en_cours' }))?.texte, 'Vérification par Claude en cours…');
  assert.match(ligneControle(controle({}, { etat: 'echec', message: 'Limite du jour' }))?.texte ?? '', /impossible : Limite du jour/);
  const l = ligneControle(controle({}, { etat: 'fait', resultat, ecarts: [ecart('a_regarder'), ecart('a_regarder')] }));
  assert.deepEqual(l, { ton: 'alerte', texte: '2 lignes à regarder' });
});

test('écarts : graves d’abord ; rien à dire sans contrôle', () => {
  const c = controle({ ecarts: [ecart('a_regarder')] }, { ecarts: [ecart('grave')] });
  assert.equal(ecartsDe(c)[0].gravite, 'grave');
  assert.equal(ligneControle(controle({})), null);
});

test('le total en écart n’est dit qu’une fois (arithmétique et Claude)', () => {
  const total = { ...ecart('grave'), colonne: 'total' };
  const c = controle({ total_ecart: true, ecarts: [ecart('grave')] }, { ecarts: [total] });
  assert.equal(ecartsDe(c).length, 1);
});
