# API de diagnostic (lecture seule)

Sert à comprendre une erreur de lecture, de fournisseur, de lien BL/facture ou de trame sur les
vraies pièces, et à copier des pièces validées dans le corpus de rejeu. Code :
`crates/gmflow-app/src/routes/diagnostic.rs`, tables de la migration `0036_diagnostic.sql`.

## Accès

- Un administrateur crée une clé dans **Réglages > Avancé > Accès de diagnostic**. Elle est
  montrée une seule fois, gardée sous forme d'empreinte, valable 30 jours, révocable.
- Elle s'envoie en `Authorization: Bearer gmd_…`. Sans clé valable : 401 (une session ne suffit
  pas). Dix mauvaises clés depuis une adresse : attente (429).
- La clé agit au nom de l'administrateur qui l'a créée : s'il est désactivé, elle ne vaut plus.
- Chaque appel est noté (`diagnostic_appel` : clé, heure, route, adresse) ; les 30 derniers
  s'affichent sous les clés.

## Ce qu'elle ne fait pas

- Aucune écriture : que des `GET`, et la clé n'ouvre aucune autre route de l'application.
- Ni le courrier ni les réponses : seulement les pièces (facture, avoir, BL) et les fournisseurs.
  Du mail d'une pièce, seuls l'expéditeur, l'objet et la date sont rendus.
- Aucun secret : mots de passe des boîtes, clés et jetons ne sont dans aucune table lue.
- Les IBAN sont masqués (« FR76…1234 ») dans tout le JSON : colonne, texte extrait, réponse de
  Claude, journal. Le fichier d'origine est rendu tel qu'il a été reçu.

## Routes (`/api/diagnostic/…`)

| Route | Rend |
|---|---|
| `resume` | pièces par type, état, statut et voie ; liens par méthode ; pièces signalées ; par fournisseur : pièces lues, validées, en-tête corrigé, lignes corrigées, avec message |
| `pieces?fournisseur=&type=&etat=&corrigee=&signalee=&validee=&numero=&avant=&limite=` | liste, de la plus récente à la plus ancienne (200 au plus, `avant` = id pour la page suivante) |
| `pieces/{id}` | `document` (valeurs retenues, `corrections` avec la valeur lue d'origine, `confiance`, `controles`, `message`, `resultat` = réponse de Claude, `texte`), `mail`, `fichier`, `societe`, `fournisseur`, `lignes`, `liens`, `candidats` (pièces de l'autre sorte du même fournisseur, non liées), `doubles`, `notes`, `appels_claude`, `tranches`, `envois`, `journal` |
| `pieces/{id}/fichier` | le PDF, tableur ou XML d'origine (les pages de la pièce pour un PDF découpé) |
| `pieces/{id}/export` | état de l'export Phénix et alertes de la matrice et de la trame |
| `pieces/{id}/export/matrice`, `…/trame` | les fichiers xlsx, comme les boutons |
| `fournisseurs` | fiches actives (noms, domaines, codes, nombre de pièces) et paires de fiches qui se ressemblent |
| `fournisseurs/{id}` | fiche, groupe, marques, fiches fusionnées, ligne du magasin, pièces par état, derniers rattachements (`par` : identifiant, domaine, nom, claude…) |

## Signaler un problème

Une note interne peut porter `signalement: true` (`POST /api/documents/{id}/notes`) : elle dit
ce qui est faux sur la pièce. `pieces?signalee=true` les liste.

## Gestion des clés (session d'administrateur)

`GET /api/admin/diagnostic`, `POST /api/admin/diagnostic/cles`,
`DELETE /api/admin/diagnostic/cles/{id}` ; création et révocation sont au journal.
