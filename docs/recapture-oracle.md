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

## Unité 4 (LLM) — `oracle/u4/{entrees,attendus}.json`

Même principe, avec un VOISIN en plus : le faux LiteLLM. Un seul fichier Rust, `appli/src/llm/faux.rs`, sert l'ancien code (ici) et le port (les
tests) ; il journalise chaque requête reçue À L'OCTET (seule la valeur de `host:` est masquée, `<LLM>`) et répond selon les règles du scénario.

1. Sur vm-claude, le faux écoute sur le LAN (le conteneur jetable, sur vm-docker, doit l'atteindre ; aucun appel LiteLLM réel, jamais) :

       banc-capture llm-faux --port 18099

2. Le programme de session (module ES, scratch, non versionné) reçoit `entrees.json` en tête de fichier (`const INP = …`), importe de
   `/app/dist` : `store/db.js` (`openDb(":memory:")`), `config.js` (`loadConfig()` réel, variables `LLM_*` posées par scénario), `dozzle/client.js`
   (un vrai `DozzleClient` dont `nativeTool` est remplacé : il enregistre `[nom, JSON.stringify(args)]` et rend le texte scripté), `llm/review.js`.
   `Date.now` est figée à 1000 pendant l'appel (les `ms=` des journaux valent 0). Avant chaque scénario il fait `POST /__scenario` (règles de
   réponse), après : `GET /__journal`. Chaque chaîne de sortie passe par `toWellFormed()` (écart 4, jamais dans le port).

       ssh <hôte docker> 'docker run --rm --read-only --tmpfs /tmp --entrypoint node -i dozzle-reporting:local --input-type=module' \
           < <programme>.mjs > <sortie>.json

3. DEUX passes, comparées (`cmp`) : identiques, sinon le bruit se classe avant de committer. Le fichier committé porte un scénario par ligne :
   `resultats`, `journal` (requêtes brutes), `logs`, `outils` (appels à `get_container_logs` avec leurs arguments exacts), `etat` (`findings`, `kv`),
   `llm` (configuration lue par `loadConfig`, clé masquée).

Les scénarios (129) : environnement (barre finale, clé absente/vide, modèles par défaut, 7 langues), chaque forme de réponse de `chat` (contenu,
`reasoning_content`, `reasoning`, vide, null, corps `null`, `choices` absent/null/vide, 422/429/500, coupure, lenteur, injoignable, 23 JSON illisibles),
`ask`, `investigate`, `summarizeAlert`, `ensureFix`, et la revue (repli par bloc, bloc en échec, blocs aux limites, réconciliation, réouverture).

## Unité 5a (interface : routage, `/ask`, `/alerts*`, actions POST d'alerte) — `oracle/u5/{entrees,attendus}.json`

L'ancien TypeScript tourne dans un conteneur jetable de vm-compute-01, **horloge figée par libfaketime** (image dérivée de `dzr-oracle:<sha>` : un `FROM`, un
`RUN apk add libfaketime`, construite par `banc-capture u5` ; `FAKETIME_TIMESTAMP_FILE` relu à chaque appel, `FAKETIME_DONT_FAKE_MONOTONIC=1`), face à un
faux Dozzle SANS flux d'événements (`fake::dozzle(0, …)` : `/api/events/stream` rend 404, le collecteur de l'ancien n'écrit rien) et au faux LiteLLM scripté de
l'unité 4 (`appli/src/llm/faux.rs`, règles de `entrees.json` ; leur `corps` est la RÉPONSE HTTP complète, pas le texte).

    banc-capture u5 [--entrees oracle/u5/entrees.json] [--attendus oracle/u5/attendus.json]

`entrees.json` : `webhooks` (chacun avec son heure `at`, UTC : le fichier d'horloge est réécrit avant chaque semis), `horloge_cas` (heure de tous les cas),
`llm` (règles du faux LiteLLM), `cas` (méthode, chemin, en-têtes, corps de formulaire). Deux passes sur deux conteneurs neufs, comparées ; sinon rien n'est écrit
(`attendus.passe2.json` sert à classer le bruit). Aucun masque : l'horloge est figée et `DOZZLE_INSTANCE_NAME=oracle` fixe le libellé de l'instance.
Chaque attendu : `statut`, `entetes` (liste de `banc-capture/src/u5.rs`), `corps` à partir de `<body>`, `llm` (requêtes reçues par le faux LiteLLM PENDANT ce cas, à l'octet).
Le port rejoue (`appli/src/pages/oracle.rs`, test `les_cas_de_l_ancien_sont_rejoues_a_l_octet`) : mêmes webhooks à la même heure (`traiter` reçoit `now`), mêmes cas.
Un attendu qui change doit s'expliquer par un changement de l'ancien code ; jamais à la main.

## Unité 5b (pages à données du collecteur, `/logs`, bouton de langue) — mêmes fichiers `oracle/u5/{entrees,attendus}.json`

Même banc que 5a (`banc-capture u5`), mêmes deux passes ; seules les ENTRÉES grandissent (170 cas au total). Ajouts de la fin de 5b :

- `dozzle_logs` : `{ "<id de conteneur>": [{ "timestamp", "ts", "level", "message" }…] }`. Un SEUL fichier Rust (`appli/src/source/faux_mcp.rs`) sert l'ancien (banc) et le port
  (tests) : `get_container_logs` / `search_container_logs` (MCP natif) ET `POST /api/containers/logs` (`min` = les N plus récentes, `levels`, `filter`, `from`, `to`).
  `message` peut ne pas être une chaîne (objet, tableau : `eventMessage` de l'ancien). La lecture directe de `/logs` ne regarde que les 5 dernières minutes avant `horloge_cas` (10:00:00).
  `c5eeeeeeeeee` (web-3) porte 25 lignes de formes variées (journaux d'accès JSON, texte, emoji, ligne de plus de 400 caractères coupée au milieu d'une paire de substitution,
  niveaux inconnus ou en majuscules, même seconde) ; `c8hhhhhhhhhh` (cache-1) en porte 230 pour le cap de 200.
- 36 cas `logs-*` (index, texte, niveaux, LogsQL, conteneur par préfixe ou identifiant, zoom, bornes illisibles ou inversées, échappement, encodage des liens, lecture directe avant/après,
  axe du volume en janvier et en septembre, FR et EN). La lecture directe INSÈRE dans l'index : l'ordre des cas fait partie de l'oracle.
- Aucun attendu antérieur n'a changé à la recapture : `diff` des 134 premiers cas vide.

Écart 47 (bouton de langue) : l'ancien rend `<button … onclick="cycleLang()">`, le port un lien `/lang?l=` ; le test du port réécrit ce seul élément dans les attendus, jamais autre chose,
et exige qu'il ait été réécrit dans au moins 90 pages.

Limite connue : le fuseau est celui de la configuration de l'oracle (UTC) ; un fuseau à décalage non entier de minutes n'est pas exercé.

## Unité 5c (constats)

`oracle/u5/entrees.json` passe à 215 cas (45 nouveaux : `findings*` pour onglets et fenêtres, `finding-1` à `finding-8`, FR, inconnu, `post-finding-*` pour ask, rate_up/down en bascule, ignore, fix, action inconnue ou absente, `post-metrique-ask*`).
`dozzle_logs` de `c8hhhhhhhhhh` reçoit 3 lignes plus anciennes lues par `search_logs` (24 h) quand l'index n'a rien ; trois réponses du faux LiteLLM (`suggested fix…`, `Finding #1`, `Finding #2`).
Le banc fixe `REVIEW_HOUR=99` : le port de test le fixe aussi. Aucun des 170 attendus précédents n'a changé. Écart 50 : voir la tête de `main.rs`.

## Unité 5c, fin (page `integrations`, jetons MCP, sourdine globale)

`oracle/u5/entrees.json` passe à 261 cas (46 nouveaux, `integrations-*`) et `semis_apres` gagne 4 jetons (`Claude Code`, `vieux`, `révoqué` révoqué, `Codex <b>` à `last_used = 0`) et
17 lignes de `mcp_calls` (le plafond de 15 est atteint). Captés par `banc-capture u5` sur l'ancien TS, deux passes identiques ; les 215 attendus précédents sont inchangés.
Couverts : les trois onglets, un onglet inconnu ou vide, FR et EN ; `mute_for` (1h, 8h, tomorrow, week, durée inconnue, durée absente) et `unmute` ; `create_token` avec nom invalide,
vide, accentué, valide, de 50 caractères (rogné à 40) ; `revoke_token` (2, `abc`, 0, 1.5, absent, ` 4 `, `0x1`) ; une action inconnue (405).

**Masque nommé `JETON_MCP`** (écart 51). Le secret d'un jeton frappé est aléatoire (`randomBytes(32)`) : libfaketime ne touche pas `getrandom`, rien ne le fige dans l'ancien.
`banc-capture u5` et `pages/oracle.rs` remplacent donc `dz_` + 43 caractères base64url par `<JETON_MCP>`, et son préfixe de 11 caractères (celui que la liste des jetons affiche) par
`<PREFIXE_JETON_MCP>` ; rien d'autre n'est masqué, un préfixe semé (`dz_aaaaaaaa`) reste lisible. Les cas actuels n'ouvrent jamais la page qui montre le secret : pour la couvrir,
ajouter après un `create_token` valide un `GET integrations?tab=mcp`, puis recapturer AVEC un `banc-capture` reconstruit (le masque est dedans ; l'exécutable de la session précède
le masque). Tant que ce n'est pas fait, le test de spécification `reglages_poses_et_jeton_montre_une_fois` porte ce chemin.

## `banc-capture` construit par la CI (2026-12-10, décision du coordinateur)

Aucun cargo sur un hôte, `cb.sh` et les conteneurs `cargo` ad hoc sont abandonnés. Le workflow `rust.yml` construit `banc-capture` en release
(`cargo build --release --locked --offline -p banc-capture`) puis le dépose en **artefact de run v4** nommé `banc-capture` (protocole twirp de l'exécuteur, jeton
d'exécution du job, adresse publique de Gitea : le proxy du bac à sable refuse l'adresse interne). Mesuré : le registre de paquets refuse le jeton de job (401),
les artefacts v3 se déposent mais l'API de dépôt ne les liste pas. Le contenu est le binaire brut, le serveur ne regarde pas le zip ; le sha256 est imprimé dans le journal
du job.

Récupération et exécution, depuis vm-claude (le banc pilote vm-compute-01 par ssh) :

    gitea-api api GET /repos/analogique/dozzle-reporting/actions/artifacts      # id de l'artefact `banc-capture` le plus récent
    gitea-api api GET /repos/analogique/dozzle-reporting/actions/artifacts/<id>/zip   # 302 : l'adresse signée `.../zip/raw?sig=…` est dans le message
    curl -sS -o banc-capture '<adresse signée>' ; sha256sum banc-capture          # doit égaler le sha256 du journal du job
    chmod +x banc-capture && banc-capture reseau                                   # le conteneur de vm-compute-01 joint-il cette machine ?
    banc-capture u5 --attendus <sortie>                                            # recapture ; cmp avec oracle/u5/attendus.json

Première exécution (2026-12-10, binaire du run 15122, sha256 993276fd…) : `reseau` joint ; `u5` recapture 261 cas depuis l'ancien TS (`dzr-oracle:55b38ecf69f0`), deux passes
identiques, sortie **identique à l'octet** à `oracle/u5/attendus.json` : le banc construit par la CI reproduit l'oracle.

### Plan : oracle de l'OIDC de l'ancien (écart 55) — NON fait

Constat : l'ancien refuse `http://` (`tlsOnly`) et l'oracle n'a pas d'IdP. À faire, dans l'ordre :
1. `banc-capture` gagne `rustls` + `ring` (déjà au `Cargo.lock`) et réutilise `source/tls_essai.rs` (`#[path]`, comme `faux_llm`) : un faux IdP HTTPS, certificat auto-signé
   `idp.test`, journal de requêtes à l'octet, jetons d'identité signés RS256 (clé d'essai `auth/cle_essai_rsa.der`) ; le certificat n'est PAS cfg(test) pour le banc : sortir le
   fabricant de certificat dans un module partagé sans dépendance de test.
2. Le conteneur oracle reçoit `OIDC_ISSUER=https://idp.test:<port>/application/o/dozzle/`, `OIDC_CLIENT_ID`, `OIDC_CLIENT_SECRET`, `SESSION_SECRET`, `--add-host idp.test:<IP du banc>`,
   le PEM monté en lecture seule (copié par `scp` sur vm-compute-01, `NODE_EXTRA_CA_CERTS`). Pas d'Authentik réel, aucun secret du parc.
3. Cas (entrées dans `oracle/auth/oidc-cas.json`) : login (cookie de flux, redirection PKCE, `next`), callback nominal, `state` faux, `error=`, jeton expiré, `nonce` faux,
   `aud` multiple, hors groupe (403), déconnexion, porte de secours. Masques nommés : `state`, `nonce`, `code_challenge`, `exp`/`iat` (horloge figée par libfaketime comme U5),
   valeurs de cookie signé (HMAC sur le secret d'essai : reproductibles si l'horloge est figée).
4. Le port rejoue les MÊMES cas contre `Porte` (test `auth/oracle.rs`, comme `pages/oracle.rs`) ; deux passes de l'ancien, bruit classé, mutants inverses en CI.
Taille estimée : un module de banc (~250 lignes), un module de test (~150), un fichier de cas ; non entrepris ici faute de temps, pas de blocage technique connu.
