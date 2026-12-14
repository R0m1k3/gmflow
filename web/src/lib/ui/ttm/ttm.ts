// Appels à facture TTM (rachat carton / plastique) : appels à l'API et libellés.
// Isolé du reste de l'interface (lot 3 de la Facturation) ; routes : /api/facturation/ttm/*.
import { api, requete } from '#lib/api.ts';
import type { Ton } from '#lib/libelles.ts';
import type {
  DepotAppelTtm,
  DepotAppelTtmRecu,
  EntreeAppel,
  EntreeStatutAppelTtm,
  EntreeTarifRachat,
  FactureRachatCreee,
  FicheAppelTtm,
  ResumeAppelTtm,
  SoldeTtmMois,
  TarifRachat
} from '#lib/types.ts';

const BASE = '/api/facturation/ttm';

export interface FiltreAppels {
  etat?: string | null;
  societe_id?: number | null;
  mois?: string | null;
  q?: string | null;
}

export const appelsTtm = {
  liste: (f: FiltreAppels = {}) => api.get<ResumeAppelTtm[]>(`${BASE}/appels${requete({ ...f })}`),
  fiche: (id: number) => api.get<FicheAppelTtm>(`${BASE}/appels/${id}`),
  creer: (e: EntreeAppel) => api.post<FicheAppelTtm>(`${BASE}/appels`, e),
  modifier: (id: number, e: EntreeAppel) => api.put<FicheAppelTtm>(`${BASE}/appels/${id}`, e),
  statut: (id: number, e: EntreeStatutAppelTtm) => api.post<FicheAppelTtm>(`${BASE}/appels/${id}/statut`, e),
  facturer: (id: number) => api.post<FactureRachatCreee>(`${BASE}/appels/${id}/facture`),
  urlPdf: (id: number) => `${BASE}/appels/${id}/pdf`,
  depots: (societe_id: number | null = null) => api.get<DepotAppelTtm[]>(`${BASE}/depots${requete({ societe_id })}`),
  tarifs: () => api.get<TarifRachat[]>(`${BASE}/tarifs`),
  enregistrerTarif: (t: EntreeTarifRachat) => api.post<TarifRachat[]>(`${BASE}/tarifs`, t),
  supprimerTarif: (id: number) => api.del<TarifRachat[]>(`${BASE}/tarifs/${id}`),
  solde: (annee: number) => api.get<SoldeTtmMois[]>(`${BASE}/solde${requete({ annee })}`)
};

/** Dépose un PDF d'appel (corps brut) ; la lecture se fait ensuite en arrière-plan. */
export async function deposerPdf(fichier: File): Promise<DepotAppelTtmRecu> {
  const rep = await fetch(`${BASE}/depot${requete({ nom: fichier.name })}`, {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'X-GMFlow': '1', 'Content-Type': 'application/pdf' },
    body: fichier
  });
  if (!rep.ok) {
    let texte = `Le dépôt de ${fichier.name} a échoué (${rep.status}).`;
    try {
      const j = await rep.json();
      if (typeof j?.message === 'string') texte = j.message;
    } catch {
      /* corps vide */
    }
    throw new Error(texte);
  }
  return (await rep.json()) as DepotAppelTtmRecu;
}

/** Libellé et ton d'un état d'appel (`ResumeAppelTtm.etat`). */
export const ETATS: Record<string, { libelle: string; ton: Ton }> = {
  a_verifier: { libelle: 'À vérifier', ton: 'alerte' },
  pret: { libelle: 'À facturer', ton: 'info' },
  brouillon: { libelle: 'Facture en brouillon', ton: 'neutre' },
  facturee: { libelle: 'Facturé', ton: 'ok' },
  deja_facture: { libelle: 'Déjà facturé', ton: 'ok' },
  ecarte: { libelle: 'Écarté', ton: 'neutre' }
};

export const SOURCES: Record<string, string> = { mail: 'Reçu par mail', pdf: 'PDF déposé', formulaire: 'Saisi à la main' };

/** Deux filtres : ce qui reste à faire, et tout (facturés et écartés compris, l'étiquette les distingue). */
export const FILTRES = [
  { cle: 'a_facturer', libelle: 'À facturer' },
  { cle: 'tous', libelle: 'Tous' }
] as const;

export type CleEtapeAppel = 'recu' | 'facture' | 'envoi';
export interface EtapeAppel {
  cle: CleEtapeAppel;
  titre: string;
  etat: 'ok' | 'alerte' | 'creux';
  detail: string;
}

/** Les trois étapes d'un appel : reçu et contrôlé, facturé, envoyé à TTM. */
export function etapesAppel(f: FicheAppelTtm): EtapeAppel[] {
  const bloquantes = f.alertes.filter((a) => a.gravite === 'bloquant').length;
  const avert = f.alertes.length - bloquantes;
  const hors = f.etat === 'deja_facture';
  const emise = f.facture_statut === 'emise' || f.facture_statut === 'envoyee' || f.facture_statut === 'payee';
  const envoyee = f.facture_statut === 'envoyee' || f.facture_statut === 'payee';
  return [
    {
      cle: 'recu',
      titre: 'Reçu et contrôlé',
      etat: bloquantes ? 'alerte' : 'ok',
      detail: bloquantes
        ? `${bloquantes} point${bloquantes > 1 ? 's' : ''} à corriger`
        : avert
          ? `${avert} à relire`
          : (SOURCES[f.source] ?? f.source)
    },
    {
      cle: 'facture',
      titre: 'Facturé',
      etat: emise || hors ? 'ok' : 'creux',
      detail: hors
        ? `Hors GMFlow${f.facture_externe ? ` (${f.facture_externe})` : ''}`
        : emise
          ? (f.facture_numero ?? 'Émise')
          : f.facture_id
            ? 'Brouillon'
            : 'Pas encore'
    },
    {
      cle: 'envoi',
      titre: 'Envoyé à TTM',
      etat: envoyee || hors ? 'ok' : 'creux',
      detail: hors ? 'Fait avant GMFlow' : envoyee ? 'Envoyée' : 'Pas encore'
    }
  ];
}

/** Tonnes en français, trois décimales : « 3,520 T ». */
const fmtTonnes = new Intl.NumberFormat('fr-FR', { minimumFractionDigits: 3, maximumFractionDigits: 3 });
export const tonnes = (v: number | null | undefined) => (v === null || v === undefined ? '—' : `${fmtTonnes.format(v)} T`);
