// Module Facturation (factures émises) : libellés, frise, calculs d'aperçu et actions d'une facture.
// Module pur, testé par `node --test` (facturation.test.ts). Les montants affichés après
// enregistrement viennent toujours du serveur (rust_decimal) ; `totaux` ne sert qu'à l'aperçu
// pendant la saisie d'un brouillon.
import type {
  EntreeEmission,
  FicheFactureEmise,
  NatureFacture,
  SocieteEmettrice,
  StatutFactureEmise,
  TypeFactureEmise
} from './api-types/index.ts';
import type { Action } from './ui/BarreAction.svelte';
import type { EtapeFrise } from './ui/frise.ts';
import type { Ton } from './libelles.ts';

export const STATUTS: { v: StatutFactureEmise; l: string; ton: Ton }[] = [
  { v: 'brouillon', l: 'Brouillon', ton: 'pale' },
  { v: 'emise', l: 'Émise', ton: 'ok' },
  { v: 'envoyee', l: 'Envoyée', ton: 'info' },
  { v: 'payee', l: 'Payée', ton: 'ok' },
  { v: 'annulee', l: 'Annulée', ton: 'erreur' }
];

export function libelleStatut(s: StatutFactureEmise): string {
  return STATUTS.find((x) => x.v === s)?.l ?? s;
}
export function tonStatut(s: StatutFactureEmise): Ton {
  return STATUTS.find((x) => x.v === s)?.ton ?? 'neutre';
}

const NATURES: Record<NatureFacture, string> = { libre: 'Libre', rtmp: 'RTMP', rachat: 'Rachat', palettes: 'Palettes' };
export const libelleNature = (n: NatureFacture) => NATURES[n] ?? n;

export const libelleType = (t: TypeFactureEmise) => (t === 'avoir' ? 'Avoir' : 'Facture');

/** Nom affiché d'une facture : son numéro, sinon « Brouillon ». */
export function nomFacture(f: { numero: string | null; type: TypeFactureEmise }): string {
  return f.numero ?? (f.type === 'avoir' ? 'Brouillon d’avoir' : 'Brouillon de facture');
}

// ---------- Numérotation ----------

/** `FA2612-0040` : préfixe, AA et MM de la date de facture, compteur sur 4 chiffres. */
export function formatNumero(prefixe: string, date: string, n: number): string {
  const [a, m] = date.split('-');
  return `${prefixe}${a.slice(2)}${m}-${String(n).padStart(4, '0')}`;
}

/** Prochain numéro d'une société à cette date, ou `null` si le compteur de l'année n'est pas réglé. */
export function prochainNumero(s: SocieteEmettrice, date: string, type: TypeFactureEmise = 'facture'): string | null {
  const annee = Number(date.slice(0, 4));
  const c = s.compteurs.find((x) => x.annee === annee);
  if (!c) return null;
  return formatNumero(type === 'avoir' ? s.prefixe_avoir : s.prefixe_facture, date, c.dernier + 1);
}

/** Corps complet du PUT d'une société : les onglets de la carte ne changent qu'une partie, le serveur remplace le tout. */
export function entreeDe(s: SocieteEmettrice, changements: Partial<EntreeEmission> = {}): EntreeEmission {
  return {
    forme_juridique: s.forme_juridique,
    capital: s.capital,
    rcs: s.rcs,
    adresse_emission: s.adresse_emission,
    telephone: s.telephone,
    courriel_facturation: s.courriel_facturation,
    site_web: s.site_web,
    iban: s.iban,
    bic: s.bic,
    prefixe_facture: s.prefixe_facture,
    prefixe_avoir: s.prefixe_avoir,
    code_site: s.code_site,
    emettrice: s.emettrice,
    holding: s.holding,
    boite_envoi_id: s.boite_envoi_id,
    ...changements
  };
}

// ---------- Aperçu des totaux (saisie d'un brouillon) ----------

export interface LigneSaisie {
  quantite: number;
  prix_unitaire_ht: number;
  taux_tva: number;
}
export interface TotauxApercu {
  ht: number;
  tva: number;
  ttc: number;
  parTaux: { taux: number; base: number; tva: number }[];
}

const centimes = (v: number) => Math.round((v + Math.sign(v) * 1e-9) * 100) / 100;

/** Même règle que le serveur : total de ligne arrondi au centime, puis TVA par taux, TTC = HT + TVA. */
export function totaux(lignes: LigneSaisie[]): TotauxApercu {
  const bases = new Map<number, number>();
  for (const l of lignes) {
    const t = centimes((l.quantite || 0) * (l.prix_unitaire_ht || 0));
    bases.set(l.taux_tva || 0, centimes((bases.get(l.taux_tva || 0) ?? 0) + t));
  }
  const parTaux = [...bases.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([taux, base]) => ({ taux, base, tva: centimes((base * taux) / 100) }));
  const ht = centimes(parTaux.reduce((s, x) => s + x.base, 0));
  const tva = centimes(parTaux.reduce((s, x) => s + x.tva, 0));
  return { ht, tva, ttc: centimes(ht + tva), parTaux };
}

/** Nombre saisi à la française (« 1 234,5 ») ; `NaN` si illisible, 0 si vide. */
export function nombre(s: string): number {
  const t = s.replace(/[\s  ]/g, '').replace(',', '.');
  return t === '' ? 0 : Number(t);
}

// ---------- Frise ----------

/** Brouillon → Émise → Envoyée → Payée ; une facture annulée par avoir s'arrête sur « Annulée ». */
export function etapesFacture(f: FicheFactureEmise): EtapeFrise[] {
  const rang = { brouillon: 0, emise: 1, envoyee: 2, payee: 3, annulee: 1 }[f.statut];
  const jour = (d: string | null) => (d ? d.slice(0, 10).split('-').reverse().join('/') : '');
  const fait = (cle: 'brouillon' | 'emise' | 'envoyee' | 'payee', i: number, titre: string, ligne: string): EtapeFrise => ({
    cle,
    titre,
    etat: i < rang || (i === rang && f.statut !== 'brouillon') ? 'ok' : 'creux',
    ici: i === rang,
    pieces: [],
    lignes: [ligne],
    etiquettes: []
  });
  const etapes = [
    fait('brouillon', 0, 'Brouillon', f.statut === 'brouillon' ? 'sans numéro' : 'fait'),
    fait('emise', 1, 'Émise', f.numero ? `${f.numero}${f.emise_le ? `, le ${jour(f.emise_le)}` : ''}` : 'pas encore'),
    fait('envoyee', 2, 'Envoyée', rang >= 2 ? 'envoyée' : 'pas encore'),
    fait('payee', 3, 'Payée', rang >= 3 ? 'payée' : 'pas encore')
  ];
  if (f.statut === 'annulee') {
    etapes[1].etat = 'ok';
    etapes[1].ici = false;
    etapes.splice(2, 2, {
      cle: 'avoir',
      titre: 'Annulée par avoir',
      etat: 'alerte',
      ici: true,
      pieces: f.avoirs.map((a) => ({ id: a.id, libelle: a.numero ?? 'brouillon', href: `/facturation/factures?id=${a.id}` })),
      lignes: [],
      etiquettes: []
    });
  } else if (f.type === 'avoir' && f.avoir_de) {
    etapes[1].pieces = [{ id: f.avoir_de, libelle: `de ${f.avoir_de_numero ?? 'la facture'}`, href: `/facturation/factures?id=${f.avoir_de}` }];
  }
  return etapes;
}

// ---------- Actions de la fiche ----------

/** Ce que la fiche sait faire ; chaque lot ajoute ses gestionnaires (envoyer, payer…). */
export interface ContexteActions {
  enCours: boolean;
  enregistrer: () => void;
  emettre: () => void;
  supprimer: () => void;
  creerAvoir: () => void;
  telecharger: string;
  /** Lots suivants : `ctx.envoyer`, `ctx.marquerPayee`… */
  [autre: string]: unknown;
}
export type FabriqueActions = (f: FicheFactureEmise, ctx: ContexteActions) => Action[];

/** Brouillon : « Émettre et envoyer… » d'abord quand la fiche sait enchaîner (`ctx.emettreEnvoyer`). */
const actionsBrouillon: FabriqueActions = (f, c) =>
  f.statut !== 'brouillon'
    ? []
    : [
        ...(typeof c.emettreEnvoyer === 'function'
          ? [{ libelle: 'Émettre et envoyer…', onclick: c.emettreEnvoyer as () => void, enCours: c.enCours }]
          : []),
        { libelle: 'Émettre…', onclick: c.emettre, enCours: c.enCours && typeof c.emettreEnvoyer !== 'function', desactive: c.enCours },
        { libelle: 'Enregistrer', onclick: c.enregistrer, desactive: c.enCours },
        { libelle: 'Supprimer', onclick: c.supprimer, danger: true, desactive: c.enCours }
      ];

/** Envoi (lot 2) : Envoyer… est le bouton principal d'une facture émise ; Marquer payée… et Renvoyer… à côté. */
const actionsEnvoi: FabriqueActions = (f, c) => {
  const ouvrir = (nom: string) => (typeof c[nom] === 'function' ? (c[nom] as () => void) : undefined);
  if (!['emise', 'envoyee', 'payee'].includes(f.statut)) return [];
  const a: Action[] = [];
  if (f.statut === 'emise') a.push({ libelle: 'Envoyer…', onclick: ouvrir('envoyer'), desactive: c.enCours });
  else a.push({ libelle: 'Renvoyer…', onclick: ouvrir('envoyer'), desactive: c.enCours });
  if (f.type === 'facture' && f.statut !== 'payee') a.push({ libelle: 'Marquer payée…', onclick: ouvrir('marquerPayee'), desactive: c.enCours });
  return a;
};

const actionsEmise: FabriqueActions = (f, c) =>
  f.statut === 'brouillon'
    ? []
    : [
        { libelle: 'Télécharger le PDF', href: c.telecharger },
        ...(f.type === 'facture' && f.statut !== 'annulee' ? [{ libelle: 'Créer un avoir…', onclick: c.creerAvoir, desactive: c.enCours }] : [])
      ];

/**
 * Zone d'actions de la fiche : le premier de la liste est le bouton principal, les autres sont
 * secondaires. Lots 2-4 : ajouter une fabrique à ce tableau (Envoyer… avant `actionsEmise` pour
 * en faire le bouton principal d'une facture émise).
 */
export const ACTIONS_FACTURE: FabriqueActions[] = [actionsBrouillon, actionsEnvoi, actionsEmise];

export function barreActions(f: FicheFactureEmise, ctx: ContexteActions): { principal: Action; secondaires: Action[] } {
  const toutes = ACTIONS_FACTURE.flatMap((fab) => fab(f, ctx));
  return { principal: toutes[0] ?? { libelle: 'Télécharger le PDF', href: ctx.telecharger }, secondaires: toutes.slice(1) };
}
