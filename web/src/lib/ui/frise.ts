// Frise du cheminement, en haut de la pièce ouverte : BL → Logiflow → Facture → Dext/Yooz (avoir :
// Facture → Avoir → Dext/Yooz). La même frise sur un BL et sur sa facture : seule la case « ici »
// change, pour savoir où l'on en est en passant de l'une à l'autre. Chaque case : une pastille
// (ok, à voir, pas encore), les pièces (liens vers leur page), une ou deux lignes, des étiquettes
// (commande, Phénix, écart avec les BL). Le détail est dans la colonne de la fiche (DocChaine).
// Module pur : testé par `node --test` (frise.test.ts).
import { jourListeDe, dateListe } from '#lib/format.ts';
import type { DetailRapprochement, FicheDocument, LivraisonLogiflow } from '#lib/types.ts';
import { additionRapprochement, type Addition } from './addition.ts';

/** Pastille d'une case : vert, ambre ou creux. */
export type EtatEtape = 'ok' | 'alerte' | 'creux';
export type CleEtape = 'bl' | 'logiflow' | 'facture' | 'avoir' | 'envoi';
export type TonEtiquette = 'neutre' | 'ok' | 'alerte';

export interface PieceFrise {
  id: number;
  libelle: string;
  /** Page de la pièce ; null pour la pièce affichée. */
  href: string | null;
}

export interface EtiquetteFrise {
  texte: string;
  ton: TonEtiquette;
  /** Clic : la fiche montre la carte Export Phénix. */
  action?: 'phenix';
}

export interface EtapeFrise {
  cle: CleEtape;
  titre: string;
  etat: EtatEtape;
  /** La pièce affichée est dans cette case. */
  ici: boolean;
  pieces: PieceFrise[];
  lignes: string[];
  etiquettes: EtiquetteFrise[];
}

/** Facture liée à un BL, lue par ses deux routes (null : lecture en échec ou en cours). */
export interface FactureFrise {
  fiche: FicheDocument | null;
  rap: DetailRapprochement | null;
}

export interface EntreeFrise {
  d: FicheDocument;
  rap: DetailRapprochement | null;
  /** BL : ses factures liées (absente : en cours de lecture). */
  factures: Map<number, FactureFrise>;
  /** Résumé de l'export Phénix de la pièce (« 35 lignes, 4 alertes »), vide sinon. */
  phenix: string;
  /** « Relancer » Logiflow cliqué : le résultat arrive. */
  attenteLogiflow?: boolean;
}

const fmt = new Intl.NumberFormat('fr-FR', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
/** « 667,40 € HT » (espaces insécables). */
export function ht(v: number | null | undefined): string {
  return v === null || v === undefined ? '' : `${fmt.format(v).replace(/[\u202f\u00a0\s]/g, '\u00a0')}\u00a0€ HT`;
}
function signe(v: number): string {
  return `${v > 0 ? '+' : v < 0 ? '−' : ''}${fmt.format(Math.abs(v)).replace(/[\u202f\u00a0\s]/g, '\u00a0')}\u00a0€`;
}
const pluriel = (n: number, mot: string, s = 's') => `${n} ${mot}${n > 1 ? s : ''}`;
const joindre = (...p: (string | null | undefined | false)[]) => p.filter(Boolean).join(' · ');

export function nomOutilFrise(outil: string | null | undefined): string {
  return outil === 'dext' ? 'Dext' : outil === 'yooz' ? 'Yooz' : 'Dext / Yooz';
}

/** État court d'une pièce, au féminin pour une facture. */
export function etatPiece(f: Pick<FicheDocument, 'type' | 'etat' | 'statut_depot' | 'valide_le' | 'verifie_le'>): { texte: string; etat: EtatEtape } {
  const e = f.type === 'facture' ? 'e' : '';
  if (f.etat === 'ignore') return { texte: `écarté${e}`, etat: 'creux' };
  if (f.statut_depot === 'depose') return { texte: `envoyé${e}`, etat: 'ok' };
  if (f.statut_depot === 'erreur') return { texte: 'envoi échoué', etat: 'alerte' };
  if (f.statut_depot === 'doublon') return { texte: 'doublon', etat: 'alerte' };
  if (f.statut_depot === 'en_envoi') return { texte: 'envoi en cours', etat: 'ok' };
  if (f.valide_le || f.verifie_le) return { texte: `validé${e}`, etat: 'ok' };
  if (f.etat !== 'lu') return { texte: 'en lecture', etat: 'creux' };
  return { texte: 'à contrôler', etat: 'alerte' };
}

/** Case Dext / Yooz d'une facture ou d'un avoir. */
function envoiDe(f: FicheDocument): { texte: string; etat: EtatEtape } {
  const e = f.type === 'facture' ? 'e' : '';
  const s = f.statut_depot;
  if (s === 'depose') {
    const q = f.envois.find((x) => x.etat === 'envoye')?.quand ?? f.envois[0]?.quand;
    return { texte: q ? `envoyé${e} le ${dateListe(new Date(q))}` : `envoyé${e}`, etat: 'ok' };
  }
  if (s === 'erreur') return { texte: 'envoi échoué', etat: 'alerte' };
  if (s === 'doublon') return { texte: 'refusé : doublon', etat: 'alerte' };
  if (s === 'en_envoi') return { texte: 'envoi en cours', etat: 'creux' };
  if (f.etat === 'ignore') return { texte: `écarté${e}, pas envoyé${e}`, etat: 'creux' };
  if (f.valide_le || f.envoi_relance) return { texte: 'envoi demandé', etat: 'creux' };
  if (!f.societe_adresse_depot && f.societe_id !== null) return { texte: 'pas d’adresse d’envoi', etat: 'alerte' };
  return { texte: `pas encore envoyé${e}`, etat: 'creux' };
}

/** Addition d'une facture face à ses BL (même calcul que la chaîne de la fiche). */
export function additionDe(f: FicheDocument, r: DetailRapprochement): Addition | null {
  const l0 = r.liens[0];
  if (!l0 || l0.ecart_montant === null) return null;
  return additionRapprochement(
    { ht: f.montant_ht, remise_ht: f.remise_ht, remise_taux: f.remise_taux, annexes_ht: f.annexes_ht },
    r.liens.map((l) => ({ id: l.autre.id, numero: l.autre.numero, ht: l.autre.montant_ht })),
    l0.ecart_montant,
    l0.ecarts,
    l0.eco_bl
  );
}

/** Étiquette « écart avec les BL » d'une facture, ou rien sans comparaison. */
export function etiquetteEcart(a: Addition | null): EtiquetteFrise | null {
  if (!a || a.verdict === 'sans') return null;
  if (a.verdict === 'concorde') {
    return a.causes.length ? { texte: `${pluriel(a.causes.length, 'article')} en écart`, ton: 'alerte' } : { texte: '= BL ✓', ton: 'ok' };
  }
  return { texte: a.reste !== null ? `écart ${signe(a.reste)} avec les BL` : 'écart avec les BL', ton: 'alerte' };
}

// Le titre de la case dit déjà le type : la pièce n'est que son n°.
const lienBl = (id: number, numero: string | null, fichier: string): PieceFrise => ({ id, libelle: numero ?? fichier, href: `/bl?doc=${id}` });
const lienFacture = (id: number, numero: string | null, fichier: string, type = 'facture'): PieceFrise => ({
  id,
  libelle: numero ?? fichier,
  href: `/${type === 'avoir' ? 'avoirs' : 'factures'}?doc=${id}`
});
const ici = (d: FicheDocument): PieceFrise => ({ id: d.id, libelle: d.numero ?? d.nom_fichier, href: null });

function etiquettesPiece(d: FicheDocument, phenix: string): EtiquetteFrise[] {
  const e: EtiquetteFrise[] = [];
  if (phenix) e.push({ texte: `Phénix : ${phenix}`, ton: /alerte|échec/.test(phenix) ? 'alerte' : 'neutre', action: 'phenix' });
  return e;
}
const etiquetteCommande = (n: string | null): EtiquetteFrise[] => (n ? [{ texte: `Cde ${n}`, ton: 'neutre' }] : []);

/** Livraison Logiflow d'un n° : trouvée, ambiguë ou absente. */
const etatLivraison = (ll: LivraisonLogiflow | null | undefined) => (!ll ? 'absent' : ll.etat);

// ---------- Facture affichée ----------
function friseFacture({ d, rap, phenix, attenteLogiflow }: EntreeFrise): EtapeFrise[] {
  const liens = rap?.liens ?? [];
  const cites = rap?.logiflow.filter((n) => n.origine === 'bl') ?? [];
  const commande = rap?.logiflow.find((n) => n.origine === 'commande') ?? null;

  // 1. BL
  const bl: EtapeFrise = { cle: 'bl', titre: 'BL', etat: 'creux', ici: false, pieces: [], lignes: [], etiquettes: etiquetteCommande(d.numero_commande) };
  bl.pieces = liens.map((l) => lienBl(l.autre.id, l.autre.numero, l.autre.nom_fichier));
  if (liens.length === 1) {
    const b = liens[0].autre;
    bl.etat = 'ok';
    bl.lignes.push(joindre(jourListeDe(b.date_document), ht(b.montant_ht)) || 'reçu');
  } else if (liens.length > 1) {
    bl.etat = 'ok';
    bl.lignes.push(joindre(`${liens.length} BL`, ht(liens.reduce((t, l) => t + (l.autre.montant_ht ?? 0), 0))));
  } else if (rap?.ignore) {
    bl.lignes.push('pas de BL attendu');
  } else if (rap?.numeros_bl.length) {
    bl.etat = 'alerte';
    bl.lignes.push('aucun BL reçu', `cite ${rap.numeros_bl.join(', ')}`);
  } else {
    bl.lignes.push('aucun BL rattaché');
  }
  if (liens.length && cites.length) {
    bl.etat = 'alerte';
    bl.lignes.push(`${pluriel(cites.length, 'BL cité')}, pas reçu${cites.length > 1 ? 's' : ''}`);
  }
  if (!liens.length && rap && !rap.ignore && rap.candidats.length) bl.lignes.push(`${pluriel(rap.candidats.length, 'BL')} à lier ?`);

  // 2. Logiflow : livraison retrouvée (BL liés, BL cités, sinon commande), puis report après l'envoi.
  const lf: EtapeFrise = { cle: 'logiflow', titre: 'Logiflow', etat: 'creux', ici: false, pieces: [], lignes: [], etiquettes: [] };
  if (!d.logiflow_configure && !d.logiflow) {
    lf.lignes.push('non réglé');
  } else {
    const nums = [
      ...liens.map((l) => ({ nom: `BL ${l.autre.numero ?? l.autre.nom_fichier}`, etat: etatLivraison(l.logiflow) })),
      ...cites.map((n) => ({ nom: `BL ${n.numero}`, etat: etatLivraison(n.livraison) }))
    ];
    if (commande && etatLivraison(commande.livraison) === 'trouve') {
      lf.etat = 'ok';
      lf.lignes.push(`cde ${commande.numero} trouvée`);
    } else {
      if (!nums.length && commande) nums.push({ nom: `cde ${commande.numero}`, etat: etatLivraison(commande.livraison) });
      const trouves = nums.filter((n) => n.etat === 'trouve').length;
      const ambigus = nums.filter((n) => n.etat === 'ambigu').length;
      if (!nums.length) {
        lf.lignes.push('aucun n° à chercher');
      } else if (trouves === nums.length) {
        lf.etat = 'ok';
        lf.lignes.push(nums.length === 1 ? `${nums[0].nom} trouvé${nums[0].nom.startsWith('cde') ? 'e' : ''}` : `${trouves}/${nums.length} livraisons trouvées`);
      } else {
        lf.etat = 'alerte';
        if (nums.length === 1) {
          const n = nums[0];
          const f = n.nom.startsWith('cde') ? 'e' : '';
          lf.lignes.push(n.etat === 'ambigu' ? `${n.nom} : plusieurs livraisons` : `${n.nom} pas encore trouvé${f}`);
        } else {
          lf.lignes.push(`${trouves}/${nums.length} livraisons trouvées${ambigus ? `, ${ambigus} à choisir` : ''}`);
        }
      }
    }
    // Report de la facture (après l'envoi à Dext / Yooz).
    if (d.logiflow) {
      lf.lignes.push(d.logiflow.ok ? 'facture reportée' : 'report à regarder');
      if (!d.logiflow.ok) lf.etat = 'alerte';
      else if (lf.etat === 'creux') lf.etat = 'ok';
    } else if (d.statut_depot === 'depose') {
      lf.lignes.push(d.logiflow_attendu || attenteLogiflow ? 'report en cours' : 'pas encore reportée');
    } else if (d.logiflow_configure) {
      lf.lignes.push('report après l’envoi');
    }
  }

  // 3. Facture (ici)
  const ep = etatPiece(d);
  const fa: EtapeFrise = { cle: 'facture', titre: 'Facture', etat: ep.etat, ici: true, pieces: [ici(d)], lignes: [joindre(jourListeDe(d.date_document), ht(d.montant_ht)), ep.texte].filter(Boolean), etiquettes: [] };
  const ecart = rap ? etiquetteEcart(additionDe(d, rap)) : null;
  if (ecart) fa.etiquettes.push(ecart);
  // Phénix depuis la facture : seulement sans BL (sinon, l'export se fait depuis le BL).
  if (!liens.length) fa.etiquettes.push(...etiquettesPiece(d, phenix));

  // 4. Dext / Yooz
  const en = envoiDe(d);
  const envoi: EtapeFrise = { cle: 'envoi', titre: nomOutilFrise(d.societe_outil_depot), etat: en.etat, ici: false, pieces: [], lignes: [en.texte], etiquettes: [] };
  return [bl, lf, fa, envoi];
}

// ---------- BL affiché ----------
function friseBl({ d, rap, factures, phenix }: EntreeFrise): EtapeFrise[] {
  const liens = rap?.liens ?? [];

  // Les autres BL des factures de ce BL (« même facture »), une fois chacun.
  const vus = new Set<number>([d.id]);
  const autres: PieceFrise[] = [];
  for (const l of liens) {
    for (const x of factures.get(l.autre.id)?.rap?.liens ?? []) {
      if (vus.has(x.autre.id)) continue;
      vus.add(x.autre.id);
      autres.push(lienBl(x.autre.id, x.autre.numero, x.autre.nom_fichier));
    }
  }

  // 1. BL (ici)
  const ep = etatPiece(d);
  const n = rap?.lignes.length ?? 0;
  const bl: EtapeFrise = {
    cle: 'bl',
    titre: autres.length ? `${autres.length + 1} BL` : 'BL',
    etat: ep.etat,
    ici: true,
    pieces: [ici(d), ...autres],
    lignes: [joindre(jourListeDe(d.date_document), ht(d.montant_ht)), joindre(n ? pluriel(n, 'article') : '', ep.texte)].filter(Boolean),
    etiquettes: [...etiquetteCommande(d.numero_commande), ...etiquettesPiece(d, phenix)]
  };

  // 2. Logiflow : livraison de ce BL.
  const ll = d.logiflow_livraison;
  const lf: EtapeFrise = { cle: 'logiflow', titre: 'Logiflow', etat: 'creux', ici: false, pieces: [], lignes: [], etiquettes: [] };
  if (!ll) lf.lignes.push(d.logiflow_configure ? 'pas encore dans Logiflow' : 'non réglé');
  else if (ll.etat === 'ambigu') {
    lf.etat = 'alerte';
    lf.lignes.push(`${ll.possibles} livraisons possibles`, 'à rapprocher à la main');
  } else if (ll.etat === 'absent') {
    lf.lignes.push('pas encore dans Logiflow');
  } else {
    lf.etat = 'ok';
    lf.lignes.push(joindre(ll.livraison_id !== null ? `livraison n° ${ll.livraison_id}` : 'livraison trouvée', ll.livree_le ? jourListeDe(ll.livree_le) : ''));
    lf.lignes.push(ll.rapprochee ? 'facture rapprochée' : ll.facture ? `facture ${ll.facture} saisie` : 'sans facture');
  }

  // 3. Facture(s)
  const fa: EtapeFrise = { cle: 'facture', titre: liens.length > 1 ? `${liens.length} factures` : 'Facture', etat: 'creux', ici: false, pieces: [], lignes: [], etiquettes: [] };
  fa.pieces = liens.map((l) => lienFacture(l.autre.id, l.autre.numero, l.autre.nom_fichier, l.autre.type));
  const lues = liens.map((l) => factures.get(l.autre.id));
  if (!liens.length) {
    fa.lignes.push(rap?.ignore ? 'pas de facture attendue' : 'en attente de facture');
    if (rap && !rap.ignore && rap.candidats.length) fa.lignes.push(`${pluriel(rap.candidats.length, 'facture')} à lier ?`);
  } else {
    const etats = lues.map((f) => (f?.fiche ? etatPiece(f.fiche) : null));
    if (liens.length === 1) {
      const f = lues[0]?.fiche;
      const a = liens[0].autre;
      fa.lignes.push(joindre(jourListeDe(a.date_document), ht(f ? f.montant_ht : a.montant_ht)));
      fa.lignes.push(lues[0] === undefined ? 'lecture…' : (etats[0]?.texte ?? ''));
    } else {
      fa.lignes.push(etats.every((e) => e?.texte === 'envoyée') ? 'toutes envoyées' : `${etats.filter((e) => e?.texte === 'envoyée').length}/${liens.length} envoyées`);
    }
    fa.lignes = fa.lignes.filter(Boolean);
    fa.etat = etats.some((e) => e?.etat === 'alerte') ? 'alerte' : etats.every((e) => e?.etat === 'ok') ? 'ok' : 'creux';
    // Écart avec les BL : le premier qui n'est pas « = BL ».
    const eti = lues.map((f) => (f?.fiche && f.rap ? etiquetteEcart(additionDe(f.fiche, f.rap)) : null)).filter((e): e is EtiquetteFrise => !!e);
    const ecart = eti.find((e) => e.ton === 'alerte') ?? eti[0];
    if (ecart) {
      fa.etiquettes.push(ecart);
      if (ecart.ton === 'alerte') fa.etat = 'alerte';
    }
  }

  // 4. Dext / Yooz : l'envoi de la (des) facture(s).
  const fiches = lues.map((f) => f?.fiche).filter((f): f is FicheDocument => !!f);
  const envoi: EtapeFrise = { cle: 'envoi', titre: nomOutilFrise(fiches[0]?.societe_outil_depot ?? d.societe_outil_depot), etat: 'creux', ici: false, pieces: [], lignes: [], etiquettes: [] };
  if (!fiches.length) envoi.lignes.push(liens.length ? 'lecture…' : 'après la facture');
  else if (fiches.length === 1) {
    const en = envoiDe(fiches[0]);
    envoi.etat = en.etat;
    envoi.lignes.push(en.texte);
  } else {
    const ens = fiches.map(envoiDe);
    const k = fiches.filter((f) => f.statut_depot === 'depose').length;
    envoi.lignes.push(`${k}/${fiches.length} envoyées`);
    envoi.etat = ens.some((e) => e.etat === 'alerte') ? 'alerte' : k === fiches.length ? 'ok' : 'creux';
  }
  return [bl, lf, fa, envoi];
}

// ---------- Avoir affiché ----------
function friseAvoir({ d, rap, phenix }: EntreeFrise): EtapeFrise[] {
  const liens = rap?.liens ?? [];
  const fa: EtapeFrise = { cle: 'facture', titre: 'Facture d’origine', etat: 'creux', ici: false, pieces: [], lignes: [], etiquettes: [] };
  fa.pieces = liens.map((l) => lienFacture(l.autre.id, l.autre.numero, l.autre.nom_fichier, l.autre.type));
  if (liens.length === 1) {
    fa.etat = 'ok';
    fa.lignes.push(joindre(jourListeDe(liens[0].autre.date_document), ht(liens[0].autre.montant_ht)));
  } else if (liens.length > 1) fa.etat = 'ok';
  else {
    fa.lignes.push(rap?.ignore ? 'pas de facture attendue' : 'aucune facture rattachée');
    if (rap && !rap.ignore && rap.candidats.length) fa.lignes.push(`${pluriel(rap.candidats.length, 'pièce')} à lier ?`);
  }
  const ep = etatPiece(d);
  const av: EtapeFrise = { cle: 'avoir', titre: 'Avoir', etat: ep.etat, ici: true, pieces: [ici(d)], lignes: [joindre(jourListeDe(d.date_document), ht(d.montant_ht)), ep.texte].filter(Boolean), etiquettes: etiquettesPiece(d, phenix) };
  const en = envoiDe(d);
  const envoi: EtapeFrise = { cle: 'envoi', titre: nomOutilFrise(d.societe_outil_depot), etat: en.etat, ici: false, pieces: [], lignes: [en.texte], etiquettes: [] };
  return [fa, av, envoi];
}

/** Les cases de la frise de la pièce affichée (facture, BL ou avoir lus) ; vide sinon. */
export function frise(e: EntreeFrise): EtapeFrise[] {
  if (e.d.etat !== 'lu') return [];
  if (e.d.type === 'facture') return friseFacture(e);
  if (e.d.type === 'bl') return friseBl(e);
  if (e.d.type === 'avoir') return friseAvoir(e);
  return [];
}
