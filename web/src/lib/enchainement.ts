// « Émettre et envoyer » : ce que l'enchaînement fera d'une facture en brouillon, dit avant la
// confirmation (EmettreEnvoyer.svelte), puis la demande d'envoi qui suit l'émission.
// Les canaux sont ceux que le dialogue « Envoyer » coche par défaut ; le message est le modèle
// du client (rien n'est réécrit ici : pour le modifier, on passe par la fiche de la facture).
import type { ApercuEnvoiFacture, DemandeEnvoiFacture } from '#lib/types.ts';

export interface PlanEnvoi {
  client: boolean;
  depotVente: boolean;
  depotAchat: boolean;
}

const parti = (a: ApercuEnvoiFacture, canal: string) => a.envois.some((e) => e.canal === canal && e.etat !== 'erreur');

/** Les canaux qui partiront : mail si rien ne le bloque, dépôts réglés ; jamais un canal déjà parti. */
export function planEnvoi(a: ApercuEnvoiFacture): PlanEnvoi {
  return {
    client: !a.blocages.length && !parti(a, 'client'),
    depotVente: !!a.depot_vente && !parti(a, 'depot_vente'),
    depotAchat: !!a.depot_achat && a.depot_achat_propose && !parti(a, 'depot_achat')
  };
}

export const rienAEnvoyer = (p: PlanEnvoi) => !p.client && !p.depotVente && !p.depotAchat;

/** La demande d'envoi (confirmée par le dialogue), avec le message du modèle du client. */
export function demandeEnvoi(p: PlanEnvoi): DemandeEnvoiFacture {
  return { confirme: true, client: p.client, depot_vente: p.depotVente, depot_achat: p.depotAchat, renvoyer: false };
}

/** Les phrases du récapitulatif, dans l'ordre où les choses se font. */
export function recapitulatif(a: ApercuEnvoiFacture, numero: string): string[] {
  const p = planEnvoi(a);
  const lignes = [`La facture reçoit le numéro ${numero} : elle ne pourra plus être modifiée, une erreur se corrige par un avoir.`];
  if (p.client) {
    const pj = a.pieces_jointes.length ? 'facture + appel en pièces jointes' : 'facture en pièce jointe';
    lignes.push(`Mail à ${a.client} (${a.message.destinataires.join(', ')}), ${pj}.`);
  }
  if (p.depotVente && a.depot_vente) lignes.push(`Dépôt en facture de vente dans ${a.depot_vente.outil ?? 'Dext/Yooz'} de ${a.societe}.`);
  if (p.depotAchat && a.depot_achat) lignes.push(`Dépôt en facture d’achat dans ${a.depot_achat.outil ?? 'Dext/Yooz'} de ${a.depot_achat.societe}.`);
  return lignes;
}

/** Ce que l'enchaînement a fait, rendu à l'écran qui l'a lancé. */
export interface ResultatEnchainement {
  factureId: number;
  numero: string | null;
  /** Phrase à afficher : ce qui a été fait. */
  texte: string;
  /** Faux quand la facture est émise mais que l'envoi n'a pas pu être demandé. */
  envoiDemande: boolean;
}
