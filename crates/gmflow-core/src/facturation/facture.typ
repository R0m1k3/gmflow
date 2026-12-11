// Gabarit de la facture émise par GMFlow (module Facturation). Versionné avec le code : une
// modification du gabarit change l'aspect des factures émises ensuite, jamais celui des PDF déjà
// figés. Les données arrivent déjà formatées (`donnees.json`, voir `pdf.rs`) ; rien n'est calculé ici.
#let d = json("donnees.json")
#let accent = rgb("#2D6A4F")
#let encre = rgb("#1C2520")
#let discret = rgb("#5E6962")
#let filet = rgb("#C9D3CC")
#let fond = rgb("#F1F5F2")

#set document(
  title: d.titre,
  author: d.emetteur.nom,
  date: datetime(year: d.date_iso.annee, month: d.date_iso.mois, day: d.date_iso.jour),
)
#set text(font: "Source Sans 3", size: 9.5pt, lang: "fr", region: "FR", fill: encre)
#set par(leading: 0.55em, spacing: 0.8em)
#set page(
  paper: "a4",
  margin: (x: 18mm, top: 16mm, bottom: 30mm),
  background: if d.brouillon {
    rotate(-35deg, text(size: 110pt, weight: "bold", fill: rgb("#2D6A4F").transparentize(90%))[BROUILLON])
  },
  footer: context [
    #set text(size: 7.5pt, fill: discret)
    #line(length: 100%, stroke: 0.5pt + filet)
    #v(2pt)
    #grid(
      columns: (1fr, auto),
      align: (left, right),
      [#d.pied_legal.join(linebreak())],
      [#counter(page).display() / #counter(page).final().first()],
    )
  ],
)

#let lignes(texte) = texte.split("\n").join(linebreak())

// En-tête : titre à gauche, repères à droite.
#grid(
  columns: (1fr, auto),
  column-gutter: 10mm,
  align: (left + top, right + top),
  [
    #text(size: 11pt, fill: discret)[#d.nature_titre]
    #v(-2pt)
    #text(size: 24pt, weight: "semibold", fill: accent)[#d.numero_affiche]
    #if d.reference_avoir != none [
      #v(-2pt)
      #text(fill: discret)[#d.reference_avoir]
    ]
  ],
  [
    #set text(size: 9.5pt)
    #grid(
      columns: (auto, auto),
      column-gutter: 8pt,
      row-gutter: 4pt,
      align: (right, right),
      text(fill: discret)[Date de facturation], [*#d.date_facture*],
      text(fill: discret)[Date d'échéance], [*#d.date_echeance*],
      ..if d.code_client != none { (text(fill: discret)[Code client], [*#d.code_client*]) } else { () },
    )
  ],
)

#v(8mm)

// Émetteur et client.
#grid(
  columns: (1fr, 1fr),
  column-gutter: 8mm,
  block(width: 100%, inset: 10pt, radius: 6pt, fill: fond)[
    #text(size: 8pt, weight: "semibold", fill: discret)[ÉMETTEUR]
    #v(2pt)
    #text(size: 11pt, weight: "semibold")[#d.emetteur.nom] \
    #lignes(d.emetteur.adresse)
    #if d.emetteur.telephone != none [ \ Tél. : #d.emetteur.telephone ]
    #if d.emetteur.courriel != none [ \ #d.emetteur.courriel ]
    #if d.emetteur.site_web != none [ \ #d.emetteur.site_web ]
  ],
  block(width: 100%, inset: 10pt, radius: 6pt, stroke: 0.7pt + filet)[
    #text(size: 8pt, weight: "semibold", fill: discret)[ADRESSÉ À]
    #v(2pt)
    #text(size: 11pt, weight: "semibold")[#d.client.nom] \
    #lignes(d.client.adresse)
    #if d.client.tva != none [ \ N° TVA : #d.client.tva ]
    #if d.client.siret != none [ \ SIRET : #d.client.siret ]
  ],
)

#v(6mm)
#grid(
  columns: (1fr, auto),
  text(fill: discret)[Catégorie d'opérations : #d.categorie],
  text(fill: discret)[Montants exprimés en euros],
)
#v(2mm)

// Lignes.
#let entete(c, al: left) = table.cell(align: al + bottom, text(size: 8pt, weight: "semibold", fill: discret, c))
#table(
  columns: (1fr, 13mm, 24mm, 22mm, 26mm),
  stroke: (x, y) => if y == 0 { (bottom: 0.9pt + accent) } else { (bottom: 0.4pt + filet) },
  inset: (x: 4pt, y: 6pt),
  align: (left, right, right, right, right),
  entete[DÉSIGNATION], entete(al: right)[TVA], entete(al: right)[P.U. HT], entete(al: right)[QUANTITÉ], entete(al: right)[TOTAL HT],
  ..for l in d.lignes {
    (
      [
        #l.designation
        #if l.detail != none [
          #v(2pt)
          #set text(size: 8.5pt, fill: discret)
          #lignes(l.detail)
        ]
      ],
      [#l.taux],
      [#l.prix],
      [#l.quantite],
      [#l.total],
    )
  },
)

#v(4mm)

// Totaux, à droite ; conditions à gauche.
#grid(
  columns: (1fr, 78mm),
  column-gutter: 10mm,
  align: (left + top, right + top),
  [
    #set text(size: 9pt)
    *Conditions de règlement :* #d.conditions
    #if d.iban != none [
      #v(3pt)
      *Règlement par virement* \
      IBAN : #d.iban \
      #if d.bic != none [BIC : #d.bic]
    ]
  ],
  [
    #grid(
      columns: (1fr, auto),
      row-gutter: 5pt,
      align: (left, right),
      [Total HT], [#d.total_ht],
      ..for t in d.par_taux { ([Total TVA #t.taux], [#t.tva]) },
      grid.cell(colspan: 2, line(length: 100%, stroke: 0.5pt + filet)),
      text(weight: "semibold", size: 11pt)[#d.libelle_ttc], text(weight: "semibold", size: 11pt, fill: accent)[#d.total_ttc],
    )
  ],
)

#v(6mm)

// Mentions.
#set text(size: 8.5pt)
#if d.autoliquidation [
  #block(inset: 8pt, radius: 4pt, fill: fond)[*#d.mention_autoliquidation*]
  #v(2mm)
]
#if d.mentions != none [
  #lignes(d.mentions)
  #v(2mm)
]
#text(fill: discret)[#d.mentions_legales.join(linebreak())]
