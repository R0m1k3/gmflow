# Versions

GMFlow suit le versionnage sémantique, en `0.x` tant que l'appli est en rodage :

- `0.x.Y` (correctif) : une correction sans nouveauté visible (ex. un BL mal lu) ;
- `0.X.0` (mineure) : une nouveauté, une migration, un changement de comportement ;
- `1.0.0` : quand Michael considère l'appli stable.

## Où est le numéro

- Une seule source : `version` de `[workspace.package]` dans `Cargo.toml` (l'app, le worker et
  `gmflow-core` la reprennent). Après l'avoir changée : `cargo update -w` (met `Cargo.lock` à jour,
  sinon la construction `--locked` échoue).
- Dans l'appli : en bas de la barre latérale, « GMFlow 0.1.0 » ; au survol, la version de l'app
  et celle du worker avec leur commit (`GET /api/version`). Si le worker tourne sur une autre
  version que l'app, elle s'affiche en orange : un des deux conteneurs n'est pas à jour.
- Images : `ghcr.io/r0m1k3/gmflow-app:0.1.0` (et `:0.1`, `:latest`, `:sha-<court>`), le commit
  court est gravé dans les binaires (`GMFLOW_COMMIT`).
- Git : le workflow « Images » pose le tag `v0.1.0` sur le premier commit publié avec ce numéro.

## Changer de version

Chaque PR qui change le comportement monte le numéro dans le même commit : `Cargo.toml`,
`cargo update -w`, et une entrée dans `CHANGELOG.md` (ce qui change pour l'utilisateur, en
français simple).
