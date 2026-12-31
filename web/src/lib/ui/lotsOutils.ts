// Textes et calculs du bloc « Lots » de la fiche (DocLots.svelte), testés à part.
import type { Ton } from "#lib/libelles.ts";
import type { EnfantLot, LotPiece } from "#lib/types.ts";

/** « 13,84 » (comme `ecrireMontant` de DocOutils.ts, qui importe un composant Svelte). */
const ecrireMontant = (v: number) => v.toFixed(2).replace(".", ",");

/** Lot qui attend « Créer » ou « Ne pas créer » (comme `lots::Lot::a_decider` côté serveur) :
 *  seul un lot inconnu du magasin ; connu sans composants, il reste un seul article sauf
 *  « Déloter ». */
export function aDecider(l: LotPiece): boolean {
  return l.etat === "nouveau" && l.creer === null;
}

/** Article connu du magasin comme un seul article : rien à décider, « Déloter » possible. */
export function connuSimple(l: LotPiece): boolean {
  return l.etat === "sans_composants";
}

/** Lot sur lequel on peut décider (nouveau, ou connu du magasin sans composants). */
export function decidable(l: LotPiece): boolean {
  return l.etat === "nouveau" || l.etat === "sans_composants";
}

/** Lot à créer dont les composants sont connus : la trame le délote (comme `lots::Lot::a_creer`). */
export function estDelote(l: LotPiece): boolean {
  return decidable(l) && l.creer === true && l.enfants.length >= 2;
}

/** État affiché à côté des boutons : ce qui est fait, jamais ce que le bouton propose. */
export function etatDecision(l: LotPiece): { texte: string; ton: Ton } {
  const connu = connuSimple(l);
  if (estDelote(l))
    return {
      texte: `${connu ? "Déloté" : "Créé"} en ${l.enfants.length}`,
      ton: "ok",
    };
  if (l.creer === true) return { texte: "Composants à saisir", ton: "alerte" };
  if (connu) return { texte: "Non déloté", ton: "neutre" };
  return l.creer === null
    ? { texte: "À décider", ton: "alerte" }
    : { texte: "Un seul article", ton: "neutre" };
}

const ORIGINE = {
  fournisseur: "lus sur le BL",
  propose: "proposés par GMFlow",
  saisi: "saisis",
} as const;

/** Sous-texte d'une ligne : « nouveau · 3 composants lus sur le BL · 13,84 / 18,46 / 27,70 ».
 *  `pieceId` : pièce ouverte ; le n° du BL est donné quand le lot vient d'un autre BL (trame commune). */
export function sousTexte(l: LotPiece, pieceId: number): string {
  const m: string[] = [];
  if (l.document_id !== pieceId) m.push(`BL ${l.numero ?? "sans n°"}`);
  if (l.etat === "identique") {
    m.push("produits identiques : pas de délotage");
    return m.join(" · ");
  }
  if (l.etat === "existe") {
    m.push(
      l.composants_magasin
        ? `existe au magasin, ${l.composants_magasin} composants`
        : "existe au magasin",
    );
    return m.join(" · ");
  }
  if (l.etat === "sans_composants" && l.creer !== true) {
    m.push("connu du magasin, vendu tel quel");
    if (l.retenue && l.creer === false) m.push("décidé sur une pièce précédente");
    return m.join(" · ");
  }
  m.push(
    l.etat !== "sans_composants"
      ? "nouveau"
      : estDelote(l)
        ? "connu du magasin, déloté dans la trame"
        : "connu du magasin, à déloter",
  );
  if (l.retenue && l.creer !== null)
    m.push(
      l.creer
        ? "créé en lot sur une pièce précédente"
        : "laissé en un article sur une pièce précédente",
    );
  const n = l.enfants.length;
  if (n === 0) {
    m.push("composants à saisir");
  } else {
    m.push(
      `${n} composant${n > 1 ? "s" : ""}${l.origine ? ` ${ORIGINE[l.origine]}` : ""}`,
    );
    const pa = l.enfants.map((e) =>
      e.prix_achat_ht === null ? "?" : ecrireMontant(e.prix_achat_ht),
    );
    m.push(pa.join(" / "));
  }
  return m.join(" · ");
}

/** Référence et gencod lus sur la pièce : « Réf. 222970B · Gencod 3560231319915 » (vide si aucun). */
export function codesLus(l: Pick<LotPiece, "reference" | "gencod">): string {
  const m: string[] = [];
  const r = l.reference?.trim();
  const g = l.gencod?.replace(/\s/g, "");
  if (r) m.push(`Réf. ${r}`);
  if (g) m.push(`Gencod ${g}`);
  return m.join(" · ");
}

/** Somme des PA des composants, au centime ; null si un PA manque. */
export function totalPa(
  enfants: { prix_achat_ht: number | null }[],
): number | null {
  let t = 0;
  for (const e of enfants) {
    if (e.prix_achat_ht === null || Number.isNaN(e.prix_achat_ht)) return null;
    t += e.prix_achat_ht;
  }
  return Math.round(t * 100) / 100;
}

/** Phrase sous le tableau des composants : le total des PA comparé au prix du lot. */
export function phraseTotal(
  enfants: { prix_achat_ht: number | null }[],
  prixLot: number | null,
): { texte: string; ecart: boolean } {
  const t = totalPa(enfants);
  if (t === null) return { texte: "PA à compléter.", ecart: true };
  if (prixLot === null)
    return { texte: `Total ${ecrireMontant(t)}.`, ecart: false };
  if (Math.abs(t - prixLot) < 0.005)
    return { texte: `Total ${ecrireMontant(t)} = prix du lot.`, ecart: false };
  return {
    texte: `Total ${ecrireMontant(t)}, le lot coûte ${ecrireMontant(prixLot)}.`,
    ecart: true,
  };
}

/** Composant vide, ajouté à la main. */
export function enfantVide(): EnfantLot {
  return {
    gencod: null,
    designation: null,
    prix_achat_ht: null,
    pv_conseille: null,
  };
}
