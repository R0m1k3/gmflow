// Tests de l'enchaînement « Émettre et envoyer » : `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ApercuEnvoiFacture } from './api-types/index.ts';
import { demandeEnvoi, planEnvoi, recapitulatif, rienAEnvoyer } from './enchainement.ts';

const apercu = (plus: Partial<ApercuEnvoiFacture> = {}) =>
  ({
    facture_id: 1, numero: null, statut: 'brouillon', client: 'TTM ENVIRONNEMENT', societe: 'FROUARD DISTRIBUTION',
    message: { destinataires: ['compta@ttm.example'], copie: [], objet: 'Facture', corps: 'Bonjour' },
    boite: null, depot_vente: { societe: 'FROUARD DISTRIBUTION', adresse: 'frouard@dext.example', outil: 'Dext' },
    depot_achat: null, depot_achat_propose: false, blocages: [], pieces_jointes: ['AA-07-26100125.pdf'], avertissements: [],
    essai_a: null, payee_le: null, montant_paye: null, total_ttc: 75.6, envois: [], ...plus
  }) as ApercuEnvoiFacture;

test('rachat TTM : mail au client avec l’appel, dépôt de vente, pas de dépôt d’achat', () => {
  const p = planEnvoi(apercu());
  assert.deepEqual(p, { client: true, depotVente: true, depotAchat: false });
  assert.deepEqual(demandeEnvoi(p), { confirme: true, client: true, depot_vente: true, depot_achat: false, renvoyer: false });
  const r = recapitulatif(apercu(), 'FA2612-0055');
  assert.equal(r.length, 3);
  assert.match(r[0], /FA2612-0055/);
  assert.match(r[1], /compta@ttm\.example\), facture \+ appel/);
  assert.match(r[2], /Dext de FROUARD DISTRIBUTION/);
});

test('mail bloqué (pas de destinataire) : seul le dépôt part, et le récapitulatif ne promet pas de mail', () => {
  const a = apercu({ blocages: ['le client n’a aucun destinataire'] });
  assert.deepEqual(planEnvoi(a), { client: false, depotVente: true, depotAchat: false });
  assert.equal(recapitulatif(a, 'FA2612-0055').some((l) => l.startsWith('Mail')), false);
});

test('rien de réglé : l’enchaînement se réduit à l’émission', () => {
  const a = apercu({ blocages: ['aucune boîte d’envoi'], depot_vente: null });
  assert.equal(rienAEnvoyer(planEnvoi(a)), true);
  assert.equal(recapitulatif(a, 'FA2612-0055').length, 1);
});

test('RTMP : dépôt d’achat chez la société cliente quand il est proposé ; un canal déjà parti ne repart pas', () => {
  const achat = { societe: 'NANCY DIFFUSION', adresse: 'nancy@dext.example', outil: null };
  const a = apercu({ pieces_jointes: [], depot_achat: achat, depot_achat_propose: true });
  assert.equal(planEnvoi(a).depotAchat, true);
  assert.match(recapitulatif(a, 'FA2612-0003')[3], /achat dans Dext\/Yooz de NANCY DIFFUSION/);
  const deja = apercu({ envois: [{ canal: 'client', etat: 'envoye' }] as ApercuEnvoiFacture['envois'] });
  assert.equal(planEnvoi(deja).client, false);
});
