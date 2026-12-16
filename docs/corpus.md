# Corpus de rejeu

De vrais fichiers reçus (BL, factures) repassés dans la vraie chaîne de lecture, et comparés
champ par champ à ce qui est attendu. Sert à savoir, avant de fusionner un changement de lecture,
ce qu'il améliore et ce qu'il casse.

Le corpus contient des données réelles : il reste hors du dépôt (`/root/dev/gmflow-corpus/` sur
le serveur de développement), jamais sur GitHub.

## Forme

```
<corpus>/<fournisseur>/<pièce>/
  <fichier d'origine>     PDF, tableur, XML
  attendu.json            ce que la lecture doit donner (en-tête + lignes)
  piece.json              la pièce telle que le VPS la connaît (si tirée par l'API de diagnostic)
  claude/<empreinte>.json réponses de Claude enregistrées, une par appel
  claude/defaut.json      réponse rendue quand aucune n'est enregistrée pour l'appel
  lu.json                 dernière lecture (écrit par le rejeu)
<corpus>/rapport.md       dernier rapport
```

`attendu.json` : `validee` (un humain a validé la pièce : c'est la vérité), `fichier`,
`fournisseur`, `entete`, `lignes`. Une pièce non validée n'est qu'un repère : elle montre ce qui
change, pas ce qui est juste.

## Lancer

```
GMFLOW_CORPUS=/root/dev/gmflow-corpus \
  cargo test -p gmflow-worker --all-features --test corpus -- --ignored --nocapture
```

Chaque pièce est lue dans une base neuve. Le test échoue dès qu'une pièce s'écarte de son attendu ;
le rapport donne les pièces sans écart et les lignes justes par fournisseur, les champs en écart
et le détail.

| Variable | Effet |
|---|---|
| `GMFLOW_CORPUS_FILTRE=JJA` | seulement les dossiers dont le chemin contient ce texte |
| `GMFLOW_CORPUS_ACCEPTER=1` | la lecture du jour remplace l'attendu des pièces non validées (jamais d'une pièce validée) |
| `GMFLOW_CORPUS_JETON=<jeton>` | mode réel : une réponse de Claude absente est demandée au vrai CLI et enregistrée (`GMFLOW_CORPUS_CLAUDE` = chemin du CLI) |

Sans jeton, le rejeu est gratuit : il ne rejoue que les réponses enregistrées. Une réponse est
retrouvée par l'empreinte des arguments de l'appel : si le prompt ou le modèle change, elle manque
(les arguments sont notés dans `claude/manque-<empreinte>.txt`) et il faut un passage en mode réel.
C'est voulu : un changement de prompt se mesure avec le vrai Claude.

## Ajouter une pièce

- Depuis le VPS : `outils/diag.py tirer <id>` (API de diagnostic, `docs/diagnostic.md`) écrit le
  fichier, `piece.json` et `attendu.json`.
- À la main : un dossier avec le fichier seul ; le premier rejeu écrit `attendu.json` comme
  repère (`validee: false`), à relire.

## Limites

- Chaque pièce est lue seule dans une base vide : le corpus mesure la lecture, pas la
  reconnaissance du fournisseur ni la liaison BL / facture.
- Tableurs : le code lit les lignes, Claude l'en-tête. Les 22 BL JJA de départ ont un en-tête
  recopié des cases de la feuille (`claude/defaut.json`), pas une vraie réponse de Claude : ils
  mesurent les lignes.

## Survol hors ligne des trames

`crates/gmflow-core/tests/survol.rs` (ignoré par défaut) calcule la trame de chaque pièce tirée de
l'API de diagnostic (`pieces/ID`, un `ID.json` par pièce) avant et après les corrections d'après le
texte (`lecture::verif_texte`) et compte les rangées dont Qté × PrixAchat ne donne pas le montant de
leur ligne : `GMFLOW_SURVOL=<dossier> GMFLOW_SURVOL_SORTIE=<fichier.json> cargo test -p gmflow-core
--all-features --test survol -- --ignored --nocapture`. Sans Claude, sans coût.
