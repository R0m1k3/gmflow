// Tests de la frise du cheminement : `npm test` (node --test).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { DetailRapprochement, DocRap, FicheDocument, LienVue, LivraisonLogiflow } from '#lib/types.ts';
import { frise, type EtapeFrise, type FactureFrise } from './frise.ts';

const fiche = (x: Partial<FicheDocument>): FicheDocument =>
  ({
    id: 1,
    etat: 'lu',
    type: 'facture',
    numero: '26037533',
    date_document: '2026-11-24',
    numero_commande: null,
    montant_ht: 667.4,
    remise_ht: null,
    remise_taux: null,
    annexes_ht: null,
    statut_depot: 'a_verifier',
    valide_le: null,
    verifie_le: null,
    envoi_relance: false,
    envois: [],
    societe_id: 1,
    societe_adresse_depot: 'compta@dext.cc',
    societe_outil_depot: 'dext',
    logiflow: null,
    logiflow_configure: true,
    logiflow_attendu: false,
    logiflow_livraison: null,
    ...x
  }) as FicheDocument;

const rap = (x: Partial<DetailRapprochement> = {}): DetailRapprochement => ({ lignes: [], lignes_lues: true, numeros_bl: [], ignore: false, liens: [], logiflow: [], candidats: [], ...x });
const doc = (id: number, type: 'bl' | 'facture', numero: string, ht: number): DocRap =>
  ({ id, type, numero, date_document: '2026-11-20', numero_commande: null, montant_ht: ht, remise_ht: null, annexes_ht: null, fournisseur_id: 1, fournisseur: 'X', societe: 'S', nom_fichier: 'f.pdf' }) as DocRap;
const livraison = (etat: 'trouve' | 'absent' | 'ambigu', x: Partial<LivraisonLogiflow> = {}): LivraisonLogiflow =>
  ({ vu_le: '2026-11-30T10:00:00Z', etat, possibles: etat === 'ambigu' ? 2 : 1, livraison_id: etat === 'trouve' ? 42 : null, magasin: null, fournisseur: null, bl: null, livree_le: null, montant_bl: null, facture: null, facture_ht: null, facture_ttc: null, echeance: null, rapprochee: false, ...x }) as LivraisonLogiflow;
const lien = (id: number, autre: DocRap, x: Partial<LienVue> = {}): LienVue => ({ id, methode: 'numero_bl', ecart_montant: 0, eco_bl: null, ecarts: [], auteur: null, autre, logiflow: null, ...x }) as LienVue;

const sans = new Map<number, FactureFrise>();
const cles = (e: EtapeFrise[]) => e.map((x) => x.cle);
const de = (e: EtapeFrise[], cle: string) => e.find((x) => x.cle === cle)!;

test('facture sans BL, commande pas dans Logiflow (cas LIDIS)', () => {
  const d = fiche({ numero_commande: '08876430' });
  const r = rap({ logiflow: [{ numero: '08876430', origine: 'commande', livraison: livraison('absent') }] });
  const f = frise({ d, rap: r, factures: sans, phenix: '35 lignes, 4 alertes' });
  assert.deepEqual(cles(f), ['bl', 'logiflow', 'facture', 'envoi']);
  assert.equal(de(f, 'bl').etat, 'creux');
  assert.deepEqual(de(f, 'bl').lignes, ['aucun BL rattaché']);
  assert.equal(de(f, 'bl').etiquettes[0].texte, 'Cde 08876430');
  assert.equal(de(f, 'logiflow').etat, 'alerte');
  assert.equal(de(f, 'logiflow').lignes[0], 'cde 08876430 pas encore trouvée');
  assert.equal(de(f, 'logiflow').lignes[1], 'pas encore reportée');
  const fa = de(f, 'facture');
  assert.ok(fa.ici);
  assert.equal(fa.etat, 'alerte');
  assert.ok(fa.lignes[0].includes('667,40 € HT'));
  assert.equal(fa.lignes[1], 'à contrôler');
  assert.deepEqual(fa.etiquettes.map((e) => [e.texte, e.ton, e.action]), [['Phénix : 35 lignes, 4 alertes', 'alerte', 'phenix']]);
  assert.equal(de(f, 'envoi').titre, 'Dext');
  assert.deepEqual(de(f, 'envoi').lignes, ['pas encore envoyée']);
});

test('facture à 2 BL avec un écart : écart sur la case Facture, livraisons comptées', () => {
  const d = fiche({ montant_ht: 300 });
  const r = rap({
    liens: [lien(1, doc(10, 'bl', 'B1', 100), { ecart_montant: 4.95, logiflow: livraison('trouve') }), lien(2, doc(11, 'bl', 'B2', 195.05), { ecart_montant: 4.95 })]
  });
  const f = frise({ d, rap: r, factures: sans, phenix: '9 lignes' });
  const bl = de(f, 'bl');
  assert.equal(bl.etat, 'ok');
  assert.deepEqual(bl.pieces.map((p) => [p.libelle, p.href]), [['B1', '/bl?doc=10'], ['B2', '/bl?doc=11']]);
  assert.ok(bl.lignes[0].startsWith('2 BL'));
  assert.equal(de(f, 'logiflow').lignes[0], '1/2 livraisons trouvées');
  const e = de(f, 'facture').etiquettes[0];
  assert.equal(e.ton, 'alerte');
  assert.equal(e.texte, 'écart +4,95 € avec les BL');
});

test('facture qui concorde, envoyée et reportée : tout au vert', () => {
  const d = fiche({ statut_depot: 'depose', valide_le: '2026-11-25T08:00:00Z', envois: [{ id: 1, quand: '2026-11-25T08:00:10Z', etat: 'envoye' }] as FicheDocument['envois'], logiflow: { quand: '2026-11-25T08:01:00Z', ok: true, message: 'ok', livraisons: [] } });
  const r = rap({ liens: [lien(1, doc(10, 'bl', 'B1', 667.4), { logiflow: livraison('trouve') })] });
  const f = frise({ d, rap: r, factures: sans, phenix: '' });
  assert.deepEqual(f.map((x) => x.etat), ['ok', 'ok', 'ok', 'ok']);
  assert.equal(de(f, 'facture').etiquettes[0].texte, '= BL ✓');
  assert.deepEqual(de(f, 'logiflow').lignes, ['BL B1 trouvé', 'facture reportée']);
  assert.ok(de(f, 'envoi').lignes[0].startsWith('envoyée le '));
});

test('BL lié à une facture envoyée : même frise, case ici = BL', () => {
  const d = fiche({ id: 10, type: 'bl', numero: 'B1', montant_ht: 100, statut_depot: null, verifie_le: '2026-11-21T08:00:00Z', logiflow_livraison: livraison('trouve', { facture: 'F9' }) });
  const facture = fiche({ id: 20, numero: 'F9', montant_ht: 100, statut_depot: 'depose', envois: [] });
  const rf = rap({ liens: [lien(1, doc(10, 'bl', 'B1', 100)), lien(2, doc(12, 'bl', 'B3', 0))] });
  const r = rap({ liens: [lien(1, doc(20, 'facture', 'F9', 100))], lignes: [{}, {}] as DetailRapprochement['lignes'] });
  const f = frise({ d, rap: r, factures: new Map([[20, { fiche: facture, rap: rf }]]), phenix: '12 lignes' });
  assert.deepEqual(cles(f), ['bl', 'logiflow', 'facture', 'envoi']);
  const bl = de(f, 'bl');
  assert.ok(bl.ici);
  assert.equal(bl.titre, '2 BL');
  assert.deepEqual(bl.pieces.map((p) => p.href), [null, '/bl?doc=12']);
  assert.ok(bl.lignes[1].startsWith('2 articles'));
  assert.equal(bl.etiquettes[0].texte, 'Phénix : 12 lignes');
  assert.deepEqual(de(f, 'logiflow').lignes, ['livraison n° 42', 'facture F9 saisie']);
  const fa = de(f, 'facture');
  assert.equal(fa.pieces[0].href, '/factures?doc=20');
  assert.equal(fa.lignes[1], 'envoyée');
  assert.equal(de(f, 'envoi').etat, 'ok');
});

test('BL sans facture : en attente, candidats proposés', () => {
  const d = fiche({ id: 10, type: 'bl', numero: 'B1', statut_depot: null, logiflow_configure: false });
  const f = frise({ d, rap: rap({ candidats: [{ ...doc(20, 'facture', 'F9', 1), jours_ecart: null, montant_approche: false }] }), factures: sans, phenix: '' });
  assert.deepEqual(de(f, 'facture').lignes, ['en attente de facture', '1 facture à lier ?']);
  assert.deepEqual(de(f, 'logiflow').lignes, ['non réglé']);
  assert.deepEqual(de(f, 'envoi').lignes, ['après la facture']);
});

test('avoir : facture d’origine → avoir → envoi ; rien pour une pièce non lue', () => {
  const d = fiche({ type: 'avoir', numero: 'A1' });
  const f = frise({ d, rap: rap({ liens: [lien(1, doc(20, 'facture', 'F9', 50))] }), factures: sans, phenix: '' });
  assert.deepEqual(cles(f), ['facture', 'avoir', 'envoi']);
  assert.equal(de(f, 'avoir').pieces[0].libelle, 'A1');
  assert.equal(de(f, 'facture').pieces[0].href, '/factures?doc=20');
  assert.deepEqual(frise({ d: fiche({ etat: 'a_lire' }), rap: null, factures: sans, phenix: '' }), []);
});
