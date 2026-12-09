# Recapturer les oracles depuis l'ancien TS (procédure manuelle)

Décision de Fred, 2026-12-09 : aucun fichier JS versionné, aucune exception à `garde-rust`. Le dépôt ne garde que les ENTRÉES
(`oracle/store/scenario.json`, `oracle/auth/access-cas.json`) et les SORTIES capturées (`oracle/schema/schema-ts.tsv`,
`oracle/store/attendu.json`, `oracle/auth/access-attendu.json`, `oracle/captures/`). Le petit programme qui rejoue l'ancien code
est écrit à la main dans le scratch de la session, jamais committé.

Principe commun : exécuter l'ancien code compilé de l'image `dozzle-reporting:local` (vm-docker, `/app/dist`) dans un conteneur
jetable, sans réseau, système de fichiers en lecture seule :

    ssh -p 2422 parallels@10.234.1.43 'docker run --rm --network none --read-only --tmpfs /tmp --entrypoint node -i \
        dozzle-reporting:local --input-type=module' < <programme-de-session>.mjs > <sortie>

Le programme de session (module ES lu sur l'entrée standard) importe les modules de `/app/dist` et imprime UN document JSON sur stdout :
- schéma : `openDb` de `/app/dist/store/db.js` sur un fichier de `/tmp`, puis lignes `M` (type, nom, table, SQL aux blancs normalisés,
  trié par type puis nom, hors `sqlite_%`), `C` (`PRAGMA table_info` de chaque table : cid, nom, type, notnull, défaut, pk) et `P`
  (`journal_mode`), séparées par des tabulations → `oracle/schema/schema-ts.tsv` ;
- index des logs : `openDb(":memory:")`, `insertLines` du scénario puis de sa première ligne seule, `queryLogs` de chaque requête avec
  `now` du scénario, puis `SELECT message FROM log_lines ORDER BY ts, message` → `oracle/store/attendu.json`
  (clés `inserted`, `again`, `queries`, `messages`) ;
- `accessLine` de `/app/dist/auth/oidc-gate.js` sur chaque cas, résultat passé par `toWellFormed()` (écart 4), tableau JSON de chaînes
  → `oracle/auth/access-attendu.json`.

Les entrées se collent dans le programme de session (constante `SC` ou `CASES`). Les sorties s'écrasent : relire `git diff` avant de committer,
un attendu qui change doit s'expliquer par un changement de l'ancien code, jamais par le port.
Outil de recapture versionné : à écrire en Rust (binaire du port qui pilote `docker run` et capture la sortie) ; non fait.
