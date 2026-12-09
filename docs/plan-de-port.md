# dozzle-reporting — plan de port Rust en unités

Phase 1 du ticket 4216 : ce document ordonne le port ; `docs/inventaire.md` décrit l'existant. Méthode : skill `rust-anything` (oracle = l'ancien
EXÉCUTÉ dans des doublures, deux passes, bruit classé, rejeu réel en lecture seule, mutant inverse, écarts numérotés en tête de `appli/src/main.rs`).
Un port d'APPLI diffère d'un port de script sur trois points, tous traités ici : l'ancien est un **service** (état, horloge, fond), il parle à **plusieurs
voisins** (Dozzle, LLM, SMTP, IdP : chacun a son faux serveur journalisé), et il porte des **fonctions nouvelles** (parité Cloud 4283, label 4317, Cadran 4318)
qui n'ont aucun oracle TS.

## 0. Décisions qui reviennent à la session (rien n'est posé tant qu'elles ne sont pas tranchées)

| # | Décision | Reco | Pourquoi |
|---|---|---|---|
| D1 | **Moteur SQLite** : aucune crate SQLite au `Cargo.lock` de parc-tools | **C** (ci-dessous) | la base TS (WAL, ~11 Go de `log_lines`) doit s'ouvrir telle quelle |
| D2 | HTML : octet pour octet, ou « fait pour fait » ? | fait pour fait + captures d'écran | gabarits en fichiers (règle 13) : reproduire 1 868 lignes de `ui.ts` à l'octet coûte plus que l'oracle ne rapporte |
| D3 | Source de remplacement des **logs** (ingestion continue) | à mesurer (unité 1) | le flux SSE n'est que la moitié du coût dockerd mesuré par 4213 |
| D4 | Horloge figée de l'ancien (`libfaketime` dans l'image oracle) | oui, après un spike | seul moyen de rejouer les fenêtres 60 s / 1 h / 6 h / 21 h de l'ancien sans dormir |
| D5 | Vérification de l'`id_token` OIDC | non vérifié (reçu de l'endpoint de jeton en TLS, OIDC Core 3.1.3.7 pt 6) | évite RSA/JWKS à la main |

### D1 — SQLite : trois voies, chiffrées

| Voie | Contenu | Coût | Verdict |
|---|---|---|---|
| A | `rusqlite` 0.43.0 (MIT, publiée 2026-11-15, 23 j) + `libsqlite3-sys` 0.40.0 (MIT, 2026-11-11, 27 j, feature `bundled` → compile le C avec `cc` déjà au lock) + `bitflags`, `fallible-iterator`, `fallible-streaming-iterator`, `smallvec` (anciennes) | 6 crates nouvelles ; `hashbrown`/`hashlink`/`cc` déjà au lock ; les versions exactes viennent du repli de quarantaine de `construire.sh --verrou` | la plus courte ; c'est une décision d'humain (brief § 2) |
| B | FFI à la main vers `libsqlite3.so.0` par `dlopen` (`libc` est au lock) | 0 crate ; ~250 lignes `unsafe` ; `libsqlite3-0` à ajouter à l'image d'exécution ET à l'image de construction | fragile (dépendance système cachée) |
| **C** | amalgame `sqlite3.c` **versionné** dans le dépôt (domaine public, empreinte SHA-256 notée) compilé par un `build.rs` avec `cc` (déjà au lock), FFI écrite à la main (~25 fonctions) | 0 crate ; 9 Mo de C tiers dans un dépôt Rust ; mise à jour de SQLite = remplacer le fichier | **recommandée** : binaire statique, aucune dépendance système, quarantaine sans objet (pas une crate) — mais « source `.rs` versionnée » (règle 12) à confirmer pour du C tiers |

Un serveur HTTP **est tenable sans crate** : précédent `alerts-hub/src/serveur.rs` (un fil par connexion, 281 lignes) ; client HTTP/1.1 à la main ; TLS (seulement l'IdP OIDC) =
`rustls` 0.23.46 + `webpki-roots` 1.0.12 déjà au lock (même jeu de features qu'`alerts-hub`). **Je ne me suis donc pas arrêté sur ce point** ; l'arrêt porte sur SQLite seul.
Rien n'a été ajouté à `appli/Cargo.toml` (seule `serde_json = "=1.0.154"`).

## 1. Ordre des unités

Ordre demandé : collecteur, API, UI, MCP, alertes, LLM. Ordre proposé, par dépendance et par risque : **U0 fondations → U1 collecteur → U2 alertes → U3 MCP → U4 LLM → U5 API+UI → U6 auth → U7 extensions → U8 bascule.**
Écart assumé : les alertes passent avant MCP et UI parce que `mute_pattern`, `history_get_alerts` et l'Overview les lisent ; l'auth passe après l'UI mais AVANT toute exposition (jamais d'appli sans porte).
Chaque unité se livre en PR séparée, banc vert en CI, mutant inverse, sans bascule avant U8.

### U0 — fondations
Config (fait, 3 tests), serveur HTTP (fait, 3 tests), moteur de gabarits (fait, 3 tests), socle (emplacements posés : `web/templates/layout.html`, `web/static/{theme,i18n,session}.js`, CSS du design system, CMP + Umami), schéma (`sql/schema.sql` repris du TS),
accès SQLite (D1), journal `access:` (même format), `healthz`, arrêt propre. **Oracle** : le schéma réel (`sqlite_master`, `table_info`) extrait de la base créée par l'ancien dans le conteneur jetable (`docker exec` du `node:sqlite` de l'image, sortie lue par le harnais) ; migrations `addColumn` rejouées sur une base d'ancienne version.
**Ne se rejoue pas** : la durée d'un `seedSnapshots` sur 866 k lignes (mesure de bascule).

### U1 — collecteur (la raison d'être du ticket)
Port de la **logique** de `collector.ts` (diff par `(hôte, nom)`, niveaux d'exit, fantômes 3456, buckets avg+pic, `live_metrics`, `metric_roll`, retrait par hôte, instantané vide inerte) derrière une
**source remplaçable** qui n'ouvre JAMAIS `/api/events/stream` (ni `rpc_find_containers`, seul autre appelant, unité 3).
- Métriques : Prometheus/cAdvisor (`prometheus:9090`, accès vérifié le 2026-12-07) en `query_range` pas 30 s (`avg_over_time` + `max_over_time`), débits par `rate`, limite mémoire par `container_spec_memory_limit_bytes` ; même schéma `metrics`.
- Événements : diff d'états de la liste des conteneurs (Dozzle MCP `list_containers` ou séries cAdvisor `container_last_seen`/`container_start_time_seconds`) → `start/die/destroy/health` ; le code de sortie et l'OOM exigent `inspect` ou `container_oom_events_total`.
- **Mesure AVANT le code**, lecture seule, méthode du ticket 4213 (CPU de `dockerd` via `/proc/<pid>/stat` sur 60 s, Dozzle au repos) : chaque source candidate doit laisser le StatsCollector de Dozzle éteint ; une source qui le rallume est écartée.
- Logs (D3) : l'ingestion actuelle relit les logs de chaque conteneur toutes les 2 s (`maxStart`, 20 conteneurs par passe) ; c'est l'autre moitié du coût. Candidats : lecture de l'index déjà alimenté ailleurs (`journald-tirage-es`/Elasticsearch si couvert), cadence réduite et niveaux warn/error seuls, lecture à la demande. À trancher par la même mesure.
**Oracle** : (a) logique : séquences de messages SSE du faux Dozzle jouées dans le TS (horloge figée, D4), tables vidées en JSON (`docker exec`), comparées ligne à ligne au cœur Rust alimenté par les mêmes états traduits dans sa propre entrée ; les 12 tests TS collecteur/fantômes sont repris en Rust ; (b) sources neuves : faux Prometheus et faux Dozzle MCP écrits en Rust, sans équivalent TS (**pas d'oracle TS : tests de spécification + mesure dockerd réelle**).
**Ne se rejoue pas** : la charge réelle de dockerd (mesurée à la bascule, A/B 60 s, cible −0,4 cœur), les vraies valeurs cAdvisor, la dérive d'horloge entre hôtes.

### U2 — alertes et notifications
`describe`, `logPattern`, triage 4 étapes, dispatcher (`ensureDispatcher`), sourdine globale, rapport quotidien, SMTP à la main, hub `NOTIFY_URL`. **Oracle** : webhooks rejoués contre le TS à horloge figée (fenêtres 60 s, 1 h, 6 h, ×4 du pouce bas) ; le faux SMTP et le faux hub **journalisent à l'octet** (leçon parc-correspondance : `MAIL FROM:` casse comprise) ; le faux Dozzle journalise les `PUT dispatchers`. Les 8+3 tests TS alertes/dispatcher sont repris.
**Ne se rejoue pas** : le vrai relais SMTP et le vrai hub (un envoi réel, non destructif, après bascule).

### U3 — MCP (27 outils)
JSON-RPC « streamable HTTP » sans session à la main (`initialize`, `tools/list`, `tools/call`, `ping`, notifications) ; schémas des 27 outils (noms, descriptions, paramètres typés, défauts, bornes) ; jetons `dz_` ; `rpc_find_containers` sans SSE. **Oracle** : `tools/list` à l'octet ; ≥ 80 appels (nominal, paramètre manquant, hors bornes, conteneur ambigu, `ALLOW_ACTIONS=false`) sur base semée ; les 14 outils `rpc_*` contre le faux Dozzle dont le journal est un attendu.
**Ne se rejoue pas** : l'effet réel de `rpc_update/remove/restart`, la forme réelle de `image/check`.

### U4 — LLM
Client `chat` (JSON, repli `reasoning_content`), `summarizeAlert`, `ask*`, `investigate`, `ensureFix`, `reviewLogs` (blocs, secours par bloc, protection par conteneur, `kv review:*`). **Oracle** : faux LLM scénarisé (succès, 422, 429, vide, JSON invalide, lent) qui journalise les prompts à l'octet — les invites sont le contrat ; revue déclenchée par `REVIEW_HOUR` + horloge figée. Les 7+7 tests TS review/ask sont repris.
**Ne se rejoue pas** : la qualité des modèles ; un appel réel à LiteLLM est fait une fois, à la main, après bascule.

### U5 — API et UI
Les 15 pages GET, 17 actions POST, `/logo`, redirections, statiques. Gabarits en fichiers (`web/templates/*.html`), CSS/JS en fichiers (`web/static`), graphiques SVG par fragments de gabarit, FR/EN **et** de/es/pt/zh/ru (ligne 30). **Oracle** : les captures du harnais (31 cas, 1 à 2 par page) pour la **structure** ; D2 décide du niveau de comparaison. Les 31 tests `surface.test.ts` sont repris comme tests de faits (libellés, liens, comptes). Rendu visuel : captures d'écran `agent-browser` des deux versions sur la même base.
**Ne se rejoue pas** : le rendu navigateur réel, les polices, l'accessibilité fine (revue humaine).

### U6 — authentification
OIDC code + PKCE, cookies HMAC, porte de secours scrypt (vecteur : le hash du test `oidc-gate.test.ts`), limiteur, `clientIp`, CIDR. **Oracle** : faux IdP écrit en Rust (découverte, autorisation, jeton ; signature ES256 avec `p256`/`ecdsa` déjà au lock si on vérifie, sinon id_token non signé selon D5) ; cas : redirection de login (`state`/`nonce` masqués), callback nominal, groupe refusé, IdP muet → secours, 429. 12 tests TS repris.
**Ne se rejoue pas** : l'IdP Authentik réel (une connexion réelle faite par Fred, une fois, après bascule).

### U7 — extensions sans oracle TS
Lignes de `parite-cloud-dozzle.md` : 4 (rapport 07:00 + « comment corriger »), 12 (heures calmes par canal), 15 (confirmation de redémarrage), 19 (silence quand tout va bien), 20 (récurrence datée), 30 (7 langues), 39 (image de preuve), 43 (pastille d'état), 44 (carte « qu'est-ce qui a changé »), 45 (liste « toujours en cours »), 29 (rôle lecture seule), ticket 4283 `findings.reopened`/`alerts.rating` (déjà dans le TS), 4317 (filtre par label de conteneur + résumé hebdomadaire), 4318 (bouton « Confier à STA » → ticket Cadran ; **il manque encore l'entrée HTTP authentifiée côté Cadran**).
Chaque fonction : spécification écrite avant le code, tests Rust de spécification, **écart numéroté** « extension » (jamais confondu avec la parité).

### U8 — bascule
Rejeu sur copie de la base de prod (sauvegarde `db-backups/*.gz` de vm-docker, restaurée sur vm-compute-01, lecture seule) : mêmes pages, mêmes réponses MCP, faits identiques ; dérive (`git log --since` sur le dépôt TS vide ou rapportée) ; image, compose, `app-deploie.sh`, Caddy, Gatus, MetaMCP, sauvegarde ; première passe réelle relevée ; mesure dockerd (ticket 4213) ; retour arrière = redéployer l'image TS, la base reste compatible (même schéma, colonnes additives seulement).

## 2. Comment s'enregistre l'oracle

Un seul harnais, `banc-capture` (Rust, dans ce dépôt) :
1. `image` : construit `dzr-oracle:<sha TS>` sur vm-compute-01 depuis `git ls-files` du dépôt TS (le dépôt TS n'est ni modifié ni exécuté sur place).
2. `capture` : par passe, un faux Dozzle (HTTP, SSE `/api/events/stream`, MCP natif `/api/mcp`, dispatchers) et un faux LLM sur cette machine, un **conteneur jetable** (`--rm`, 512 Mo, `UI_AUTH=none`, aucun secret, `BASE_PATH=/reporting`, `BUCKET_SECONDS=2`, `REVIEW_HOUR=99`) sur vm-compute-01 joint par un tunnel SSH `127.0.0.1`, semis par 5 webhooks, 14 s de collecte, puis les cas de `oracle/cas.tsv`. Le conteneur est supprimé quoi qu'il arrive (`Drop`).
3. Deux passes sur deux conteneurs neufs ; masques nommés (`ISO`, `EPOCH_MS`, `URL_FAUX_SERVEUR`, `HORLOGE`, `DUREE_MS`, `SERIE_COOKIE`) ; ce qui diffère encore est classé `Valeurs` / `Ordre` / `Lignes` dans `bruit.tsv` et les deux réponses sont gardées.
4. Chaque faux serveur écrit son journal ; le journal des requêtes SORTANTES de l'ancien est lui aussi un attendu.
5. Suites : `comparer` (deux dossiers de captures), rejeu du MÊME fichier de cas contre le port (`--cible`), cas de l'unité en cours ajoutés à `cas.tsv`.

Jamais : l'instance de prod, un vrai secret (les seules variables posées sont des URL de faux serveurs et des réglages), un `.env`, le Dozzle réel, un LLM réel.

## 3. Couverture : les 78 tests et leurs trous

Les 78 tests TS sont portés unité par unité (tableau § 9 de l'inventaire). Trous à combler par l'oracle HTTP : statuts et en-têtes de chaque route, `/mcp` complet, webhook, POST d'actions, migration de schéma, rétention, OIDC de bout en bout, mails réels, rétablissement après coupure de Dozzle (backoff), arrêt propre.
Cas d'échec voulus de l'ancien à atteindre chacun par un scénario : 401 MCP/webhook, 404 instance, 405, 500 sur JSON invalide, 503 healthz collecteur muet, 429 secours, 403 groupe, 400 callback, refus de démarrage (`SESSION_SECRET` court, CIDR couvrant le WAN, `DOZZLE_URL` absent), `isError` de chaque outil.
Pièges sémantiques à enregistrer (Python/JS → Rust) : dates `toLocaleString("sv-SE", {timeZone})`, `Intl` pour minuit local, tri des clés JSON, `JSON.stringify` (ordre d'insertion, ` `), `encodeURIComponent`, `Number("")`, `parseTime` (`2h`, ISO), entiers au-delà de 2^53, regex `\b` Unicode (`logPattern`), `LIKE` avec échappement, `slice` en unités UTF-16 (tronquages à 140/500/2000/4000 caractères : **points de code Rust ≠ unités UTF-16**).

## 4. Dépendances (état au 2026-12-08)

`appli` : `serde_json =1.0.154`. `banc-capture` : `serde_json =1.0.154`, `regex =1.13.2` (features `std unicode perf`). Rien d'autre. Le `Cargo.lock` a été généré par `construire.sh --verrou` (quarantaine appliquée ; l'avis RUSTSEC-2026-0649 de serde_json
`RawValue` est admis par `avis-acceptes.tsv` de parc-tools ; ce dépôt n'utilise pas `RawValue`).

## 5. Ce qui n'est PAS fait en phase 1

Aucun code de port au-delà du squelette (config, HTTP, gabarits, schéma) ; aucune mesure dockerd ; aucun spike `libfaketime` ; pas de mutant inverse sur le port (il n'existe pas) — celui du **harnais** est fait (voir rapport).

## 6. Bruit mesuré par les deux passes de l'ancien (31 cas, 2026-12-08)

30 cas identiques après masques ; 1 bruit d'**ordre** : `logs` (lignes de logs de même horodatage ingérées en parallèle par 4 lectures : l'ordre des ex æquo est indéterminé dans le TS). Décision pour le port : l'ordre des ex æquo n'est PAS un contrat (trier par `ts DESC, id DESC`, écart numéroté) ; la comparaison de cette page se fait sur l'ensemble.
Masques qui ont dû être ajoutés après la 1re passe de mesure : `DUREE_MS` (« in 8ms » affiché par la page Logs) et les millisecondes de `HORLOGE`. Le masque `HORLOGE` est large (toute heure `h:mm`) : il cache aussi une vraie erreur d'heure ; la parade est l'horloge figée (D4), qui le rendra inutile.

## 7. Reprise du 2026-12-09 (session dozzle-port-4216) — état et blocage

- Reprise par la session « dozzle-port-4216 » (la session « rust » a cédé le ticket). Dépôt `analogique/dozzle-reporting`, branche `port-rust` (squelette 7c5a518) ; pas de dépôt `dozzle-reporting-rs` (jeton sans `write:user`). PR vers `port-rust`, jamais `main`.
- D1 à D5 : recos du plan retenues (D1 = voie C, amalgame `sqlite3.c` versionné + empreinte SHA-256 + `build.rs`/`cc`) ; rien posé en code tant que la CI ne tourne pas.
- **Bloquant mesuré** : la PR n°1 (workflow `.gitea/workflows/rust.yml`) reste `queued` (run 14867) : les runners `rust-bac-a-sable` (vm-ci, vm-ci-ii) ne sont enregistrés que sur `analogique/parc-tools` et `analogique/matricule`. Précédent : 10-stacks/act-runner-rust/decisions.md, 2026-12-07 (runner de portée dépôt `runner-matricule` sur vm-ci). Le geste (jeton d'enregistrement du dépôt dans OpenBao `vm-ci/act-runner-rust` clé `GITEA_RUNNER_REGISTRATION_TOKEN_DOZZLE`, service `runner-dozzle` dans le compose de vm-ci) a été **refusé par le mode auto** ; non contourné. `construire.sh` n'est pas une voie : il est lié au workspace parc-tools (base `origin/main`, installation de tous les binaires du `target/` partagé), et `CONSTRUIRE_EN_RETARD` est interdit.
- Sans CI ni construction, aucun code de port n'est écrit : du Rust jamais compilé ne serait pas une unité « à moitié verte » mais une unité non vérifiée.
- **Contrat de lecture des findings (ticket 4318, écart interdit)** : la sonde `dozzle-findings` lit en SQL, base ouverte en lecture seule, la table `findings` (`fingerprint`, `status` open/ongoing/resolved, `severity`, `reopened`, `ignored`, `resolved_at`) et les clés `kv` `review:last_ok` / `review:last_error` (écrites par `review.ts` l. 213-216, avec `review:last_run`). `appli/sql/schema.sql` reprend `findings` et `kv` à l'identique, SAUF `reopened` et `rating` (ajoutés par migration `addColumn` dans le TS, lignes 213-215 du schéma en commentaire) : le port doit jouer cette migration, la sonde lit `reopened`. Test de contrat à écrire en U0 : base créée par le port, requêtes de la sonde exécutées dessus.
