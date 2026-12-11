// Tests des textes du bloc « Lots » : `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { LotPiece } from "#lib/types.ts";
import { aDecider, codesLus, phraseTotal, sousTexte, totalPa } from "./lotsOutils.ts";

const LOT: LotPiece = {
  document_id: 7,
  numero: "AM2600089302",
  ligne_id: 70,
  rang: 3,
  reference: "334123",
  designation: "MALLE PU BONIE TAUPE X3",
  gencod: "3560231341206",
  quantite: 2,
  prix_achat_ht: 60,
  pv_conseille: 129.99,
  etat: "nouveau",
  origine: "fournisseur",
  enfants: [
    {
      gencod: "3560231341213",
      designation: "MALLE S",
      prix_achat_ht: 13.84,
      pv_conseille: 29.99,
    },
    {
      gencod: "3560231341220",
      designation: "MALLE M",
      prix_achat_ht: 18.46,
      pv_conseille: 39.99,
    },
    {
      gencod: "3560231341237",
      designation: "MALLE L",
      prix_achat_ht: 27.7,
      pv_conseille: 59.99,
    },
  ],
  creer: null,
  composants_magasin: 0,
};

test("sous-texte d’un lot nouveau aux composants lus", () => {
  assert.equal(
    sousTexte(LOT, 7),
    "nouveau · 3 composants lus sur le BL · 13,84 / 18,46 / 27,70",
  );
});

test("sous-texte : n° du BL quand le lot vient d’un autre BL de la facture", () => {
  assert.equal(
    sousTexte({ ...LOT, etat: "identique", enfants: [] }, 9),
    "BL AM2600089302 · produits identiques : pas de délotage",
  );
});

test("sous-texte : composants à saisir, lot existant", () => {
  assert.equal(
    sousTexte({ ...LOT, enfants: [], origine: null }, 7),
    "nouveau · composants à saisir",
  );
  assert.equal(
    sousTexte(
      { ...LOT, etat: "existe", enfants: [], composants_magasin: 3 },
      7,
    ),
    "existe au magasin, 3 composants",
  );
});

test("à décider : nouveau ou sans composants, sans décision", () => {
  assert.equal(aDecider(LOT), true);
  assert.equal(aDecider({ ...LOT, creer: false }), false);
  assert.equal(aDecider({ ...LOT, etat: "sans_composants" }), true);
  assert.equal(aDecider({ ...LOT, etat: "identique" }), false);
});

test("total des PA comparé au prix du lot", () => {
  assert.equal(totalPa(LOT.enfants), 60);
  assert.deepEqual(phraseTotal(LOT.enfants, 60), {
    texte: "Total 60,00 = prix du lot.",
    ecart: false,
  });
  assert.deepEqual(phraseTotal(LOT.enfants.slice(1), 60), {
    texte: "Total 46,16, le lot coûte 60,00.",
    ecart: true,
  });
  assert.deepEqual(
    phraseTotal(
      [
        ...LOT.enfants,
        {
          gencod: null,
          designation: null,
          prix_achat_ht: null,
          pv_conseille: null,
        },
      ],
      60,
    ),
    {
      texte: "PA à compléter.",
      ecart: true,
    },
  );
});

test("référence et gencod lus sur la pièce", () => {
  assert.equal(codesLus(LOT), "Réf. 334123 · Gencod 3560231341206");
  assert.equal(codesLus({ reference: " 222970B ", gencod: null }), "Réf. 222970B");
  assert.equal(codesLus({ reference: null, gencod: "3560 2313 19915" }), "Gencod 3560231319915");
  assert.equal(codesLus({ reference: "", gencod: null }), "");
});
