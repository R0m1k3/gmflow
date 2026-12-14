// Tests du module Facturation (libellés, numéros, totaux, frise, actions) : `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { FicheFactureEmise, SocieteEmettrice } from './api-types/index.ts';
import { barreActions, entreeDe, etapesFacture, formatNumero, nombre, nomFacture, prochainNumero, totaux } from './facturation.ts';

const societe = {
  id: 1, raison_sociale: 'MS CONSULTANTS', prefixe_facture: 'FA', prefixe_avoir: 'AV', emettrice: true, holding: true,
  boite_envoi_id: 7, code_site: 'X', capital: 4000, iban: null, bic: null, forme_juridique: null, rcs: null,
  adresse_emission: null, telephone: null, courriel_facturation: null, site_web: null, siret: null, tva: null,
  archivee: false, compteurs: [{ annee: 2026, dernier: 2 }]
} as SocieteEmettrice;

const fiche = (statut: FicheFactureEmise['statut'], type: FicheFactureEmise['type'] = 'facture') =>
  ({ statut, type, numero: statut === 'brouillon' ? null : 'FA2612-0003', avoirs: [], avoir_de: null, emise_le: null }) as unknown as FicheFactureEmise;

test('numéros : FA{AA}{MM}-{NNNN}', () => {
  assert.equal(formatNumero('FA', '2026-12-01', 40), 'FA2612-0040');
  assert.equal(prochainNumero(societe, '2026-12-01'), 'FA2612-0003');
  assert.equal(prochainNumero(societe, '2026-12-01', 'avoir'), 'AV2612-0003');
  assert.equal(prochainNumero(societe, '2027-01-05'), null);
});

test('cas réel de novembre : 4 785,37 + 957,07 = 5 742,44', () => {
  const t = totaux([{ quantite: 1, prix_unitaire_ht: 4785.37, taux_tva: 20 }]);
  assert.deepEqual([t.ht, t.tva, t.ttc], [4785.37, 957.07, 5742.44]);
});

test('totaux par taux et arrondi ligne par ligne', () => {
  const t = totaux([
    { quantite: 3.52, prix_unitaire_ht: 38, taux_tva: 0 },
    { quantite: 3, prix_unitaire_ht: 0.335, taux_tva: 20 }
  ]);
  assert.equal(t.parTaux.length, 2);
  assert.equal(t.parTaux[0].base, 133.76);
  assert.equal(t.parTaux[1].base, 1.01);
  assert.equal(t.ttc, 134.97);
});

test('nombre saisi à la française', () => {
  assert.equal(nombre('1 234,5'), 1234.5);
  assert.equal(nombre(''), 0);
  assert.ok(Number.isNaN(nombre('abc')));
});

test('frise : brouillon, émise, annulée', () => {
  const b = etapesFacture(fiche('brouillon'));
  assert.deepEqual(b.map((e) => e.etat), ['creux', 'creux', 'creux', 'creux']);
  assert.equal(b[0].ici, true);
  const e = etapesFacture(fiche('emise'));
  assert.deepEqual(e.map((x) => x.etat), ['ok', 'ok', 'creux', 'creux']);
  assert.equal(e[1].ici, true);
  const a = etapesFacture(fiche('annulee'));
  assert.equal(a.length, 3);
  assert.equal(a[2].etat, 'alerte');
});

test('actions : brouillon émet, facture émise propose l’avoir, un avoir non', () => {
  const ctx = { enCours: false, enregistrer() {}, emettre() {}, supprimer() {}, creerAvoir() {}, telecharger: '/x.pdf' };
  assert.equal(barreActions(fiche('brouillon'), ctx).principal.libelle, 'Émettre…');
  const b = barreActions(fiche('brouillon'), { ...ctx, emettreEnvoyer: () => {} });
  assert.equal(b.principal.libelle, 'Émettre et envoyer…');
  assert.deepEqual(b.secondaires.map((a) => a.libelle), ['Émettre…', 'Enregistrer', 'Supprimer']);
  const e = barreActions(fiche('emise'), ctx);
  assert.equal(e.principal.libelle, 'Envoyer…');
  assert.deepEqual(e.secondaires.map((a) => a.libelle), ['Marquer payée…', 'Télécharger le PDF', 'Créer un avoir…']);
  // Envoyée : « Renvoyer… » ; un avoir ne se paie pas et ne se double pas d'un avoir.
  assert.equal(barreActions(fiche('envoyee'), ctx).principal.libelle, 'Renvoyer…');
  assert.deepEqual(barreActions(fiche('payee'), ctx).secondaires.map((a) => a.libelle), ['Télécharger le PDF', 'Créer un avoir…']);
  assert.deepEqual(barreActions(fiche('emise', 'avoir'), ctx).secondaires.map((a) => a.libelle), ['Télécharger le PDF']);
  assert.equal(nomFacture(fiche('brouillon')), 'Brouillon de facture');
});

test('entreeDe garde tout ce que l’onglet ne change pas', () => {
  const e = entreeDe(societe, { rcs: 'Nancy 1' });
  assert.equal(e.boite_envoi_id, 7);
  assert.equal(e.code_site, 'X');
  assert.equal(e.rcs, 'Nancy 1');
  assert.equal(e.holding, true);
});
