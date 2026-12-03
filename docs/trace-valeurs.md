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

Notée à la lecture (`Ligne::normaliser`, `recaler_montants_lignes`, `completer_montants_*`) et par
les rattrapages du démarrage du worker, qui ajoutent leurs entrées à la suite. Une relecture
repart de zéro. Une correction faite à la main n'y figure pas : elle est dans le journal
(`corrigee_le`, `corrigee_par`).

Visible aujourd'hui par l'API de diagnostic (`pieces/{id}`, champ `lignes[].ajustements`) ;
l'affichage sur la fiche de la pièce reste à choisir.
