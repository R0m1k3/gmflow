# Trace des valeurs

Quand le code remplace une valeur lue sur une ligne (quantité, colis, prix, montant…), la valeur
d'avant n'est plus perdue : elle est notée sur la ligne, avec la règle appliquée.

Colonne `ligne_document.ajustements` (tableau JSON, vide quand la ligne est gardée telle que lue) :

```json
[{ "regle": "colis_x_pcb", "champ": "quantite", "avant": "2", "apres": "20" }]
```

La première entrée d'un champ donne ce que le document (ou Claude) disait.

| Règle | Ce qui s'est passé |
|---|---|
| `colis_x_pcb` | la quantité imprimée était un nombre de colis : quantité = colis × conditionnement |
| `montant_sur_prix` | quantité non entière, ou égale au montant : quantité = montant ÷ prix unitaire |
| `non_entier` | colis ou conditionnement non entier : oublié |
| `quantite_fait_foi` | colis × conditionnement ne donnait pas la quantité facturée : colis recalculé ou oublié |
| `prix_x_quantite` | la colonne lue comme montant était le prix : montant = prix × quantité |
| `montant_calcule` | montant absent du document : quantité × prix unitaire |
| `hors_limites` | valeur impossible pour sa colonne (un code lu à la place d'un montant) : oubliée |
| `eco_par_ligne` | éco-participation du détail Excel donnée pour la ligne entière (somme des lignes + éco = HT) : ramenée à l'unité |
| `prix_imprime` | prix unitaire lu qui ne donne pas le montant de la ligne (0,77 lu 0,0257) : montant ÷ quantité, quand les montants font le HT de la pièce ou que ce prix est imprimé (`lecture::verif_texte`) |
| `eco_imprimee` | éco-participation unitaire lue à 3 ou 4 décimales (total ÷ quantité) alors que la pièce imprime l'éco unitaire (« ECO MAISON : 6 0.01 0.08 ») : l'éco imprimée |
| `unites_imprimees` | quantité en kg alors que le texte imprime sous la ligne « 10 pelotes à 0,70 € » (N × prix = montant) : N, l'unité et son prix |
| `quantite_imprimee` | article gratuit lu sans quantité alors que le texte imprime « 10,00 pc. 0,00 0,00 » : la quantité imprimée |
| `taxe_unitaire` | taxe par unité imprimée sous l'article (« Taxe: Taxe sucre 0,0204€ … 0,96 », LIDIS) : ajoutée au prix unitaire et au montant de la ligne, retirée des montants annexes de la pièce |
| `tva_par_code` | ligne sans taux qui imprime un code TVA (« 1 », « 2 ») traduit par le tableau « Ventilation / code TVA » : le taux du code, retrouvé sur la TVA de la pièce |

Les quatre dernières règles lisent le texte gardé de la pièce (`lecture::verif_texte`, appelée à
l'enregistrement de la lecture et, pour les pièces déjà lues, au démarrage du worker par
`corriger_lignes_selon_texte`). Elle retire aussi les rangées d'information sans quantité, prix,
montant ni gencod (« INFO CLIENT ») et, quand les lignes avec référence font déjà le HT, un
récapitulatif imprimé avant le détail (GLAMA : lignes doublées).

Notée à la lecture (`Ligne::normaliser`, `recaler_montants_lignes`, `completer_montants_*`) et par
les rattrapages du démarrage du worker, qui ajoutent leurs entrées à la suite. Une relecture
repart de zéro. Une correction faite à la main n'y figure pas : elle est dans le journal
(`corrigee_le`, `corrigee_par`).

Visible aujourd'hui par l'API de diagnostic (`pieces/{id}`, champ `lignes[].ajustements`) ;
l'affichage sur la fiche de la pièce reste à choisir.
