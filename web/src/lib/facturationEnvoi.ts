// Envoi des factures émises (module Facturation) : libellés, tons et petits outils des écrans
// d'envoi. Les libellés sont ici, et non dans libelles.ts, pour que ce lot n'en touche pas le fichier.
import type { CanalEnvoiFacture, EtatEnvoiFacture } from './types.ts';
import type { Ton } from './libelles.ts';

export const CANAUX: Record<CanalEnvoiFacture, string> = {
  client: 'Mail au client',
  depot_vente: 'Dépôt Dext/Yooz (vente)',
  depot_achat: 'Dépôt Dext/Yooz (achat)',
  essai: 'Essai'
};

export const ETATS: Record<EtatEnvoiFacture, string> = {
  attente: 'En attente',
  en_cours: 'En cours',
  envoye: 'Envoyé',
  erreur: 'Échec'
};

const TONS: Record<EtatEnvoiFacture, Ton> = { attente: 'info', en_cours: 'info', envoye: 'ok', erreur: 'erreur' };

export const libelleCanal = (c: CanalEnvoiFacture) => CANAUX[c] ?? c;
export const libelleEtatEnvoi = (e: EtatEnvoiFacture) => ETATS[e] ?? e;
export const tonEtatEnvoi = (e: EtatEnvoiFacture): Ton => TONS[e] ?? 'neutre';

/** Variables des modèles d'objet et de texte (mêmes noms que le serveur : `facturation::envoi::VARIABLES`). */
export const VARIABLES: { nom: string; sens: string }[] = [
  { nom: 'numero', sens: 'numéro de la facture ou de l’avoir' },
  { nom: 'mois', sens: 'mois de la période facturée' },
  { nom: 'montant', sens: 'total TTC' },
  { nom: 'client', sens: 'raison sociale du client' },
  { nom: 'societe', sens: 'raison sociale de l’émetteur' },
  { nom: 'date', sens: 'date de la facture' },
  { nom: 'echeance', sens: 'date d’échéance' },
  { nom: 'type', sens: '« facture » ou « avoir »' }
];

/** Adresses d'un champ de saisie (une par ligne, ou séparées par , ou ;). */
export function adresses(texte: string): string[] {
  return texte
    .split(/[\n,;]/)
    .map((a) => a.trim())
    .filter(Boolean);
}

export const enAdresses = (liste: string[]) => liste.join('\n');

/** Une facture qui peut partir : émise, jamais un brouillon ni une facture annulée. */
export const envoyable = (statut: string) => ['emise', 'envoyee', 'payee'].includes(statut);

/** Aujourd'hui (AAAA-MM-JJ, heure de Paris) pour la date de paiement proposée. */
export function aujourdhui(): string {
  return new Intl.DateTimeFormat('sv-SE', { timeZone: 'Europe/Paris' }).format(new Date());
}
