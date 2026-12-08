# dozzle-reporting — inventaire de l'appli TypeScript à porter

Phase 1 du ticket 4216. Source : `10-stacks/dozzle-reporting/src` du vault, commit **55b38ecf69f0** (« infobulle multi-séries »),
arbre propre. Lu en entier ; rien d'exécuté hors du conteneur jetable du harnais (`banc-capture`). Aucune valeur de secret
ni de `.env` lue : seuls des NOMS figurent ici.

## 0. Chiffres

| | |
|---|---|
| Sources TS | 6 494 lignes en 22 fichiers (dont `web/ui.ts` 1 868, `mcp/tools.ts` 696, `index.ts` 618, `dozzle/client.ts` 539) ; 127 de ces lignes sont du JS/CSS navigateur (`charts.js`, `charts.css`) |
| Tests | 1 261 lignes, 9 fichiers, **78 tests** (§ 9) |
| Routes HTTP | 3 hors UI (`/healthz`, `/mcp`, webhook) + 4 de session (`/auth/*`) + 1 logo + 4 redirections + **15 pages GET** + **17 actions POST** |
| Outils MCP | **27** (12 history/metrics/mute/logs, 15 rpc) |
| Tables SQLite | **16** (+ 3 colonnes ajoutées par migration) |
| Variables d'environnement | **59** noms lus (dont 11 secrets, § 8) |
| Dépendances npm | 5 (`@hono/node-server`, `hono` : **déclarées, jamais importées** ; `@modelcontextprotocol/sdk`, `openid-client`, `zod`) |
| Sorties réseau de l'appli | Dozzle (HTTP + SSE + MCP natif), LLM OpenAI-compatible, hub `NOTIFY_URL`, SMTP clair, fournisseur OIDC, URL d'alerte de la porte de secours |

Écarts de comptage avec les notes du vault : le ticket 4216 dit « ~6 300 lignes » (6 367 sans les assets navigateur) ; le README du
stack dit « 27 outils » : exact.

## 1. Architecture d'exécution (un processus Node)

1. `loadConfig()` puis `openDb()` (SQLite WAL, `node:sqlite`) puis `seedSnapshots()` (remplit `live_metrics` et `metric_roll` si vides).
2. Un `DozzleClient` et un `Collector` par instance (`DOZZLE_INSTANCES` ou `DOZZLE_URL` : en prod, **une** instance `main`).
3. `ensureDispatcher()` au démarrage (aligne l'URL du dispatcher webhook de chaque Dozzle sur `WEBHOOK_BASE_URL`).
4. `startLogIngest()` : boucle de fond qui remplit l'index de logs (§ 5.3).
5. Minuteur 60 s : à `REVIEW_HOUR` (21 h, fuseau `TZ`) une fois par jour local : revue LLM (si LLM configuré) puis rapport quotidien (`digest:last`).
6. Minuteur 1 h : `prune()` (rétention `RETENTION_DAYS`, 30 j).
7. Serveur `node:http` unique sur `PORT` (8095). Pas de framework (hono est mort).
8. Arrêt sur SIGTERM/SIGINT : coupe l'ingestion, arrête les collecteurs, ferme le serveur, `exit(0)` après 2 s.

`healthz` rend 503 tant qu'un collecteur n'a pas reçu un message du flux : une panne de Dozzle met donc le conteneur « unhealthy » (sonde Gatus).

## 2. Routes HTTP

Préfixe `BASE_PATH` (`/reporting`). `/mcp` et `/healthz` existent aussi hors préfixe. Journal d'accès : une ligne `access:` par requête
(sauf `/healthz`), jamais de query string ni de jeton. Caddy publie `/reporting*` mais 404 sur `/reporting/mcp*` et `/reporting/hooks*` au WAN.

### 2.1 Hors UI

| Méthode | Chemin | Auth | Entrées | Sorties |
|---|---|---|---|---|
| GET | `/healthz` | aucune | — | 200/503 JSON `{ok, collectors, version}` |
| POST | `/mcp`, `/reporting/mcp` | Bearer `MCP_TOKEN` (acteur « litellm ») ou jeton `dz_…` (sha256 en base) ; **ouvert si aucun des deux n'existe** ; 401 `unauthorized` | corps JSON-RPC ≤ 2 Mo | JSON-RPC MCP « streamable HTTP » sans session, `enableJsonResponse` ; journal `mcp_calls` + compteur du jeton. GET/PUT… → 405 `method not allowed` (après l'auth) ; JSON invalide → 500 `internal error` |
| POST | `/hooks/dozzle/<instance>`, `/reporting/hooks/dozzle/<instance>` | Bearer `WEBHOOK_SECRET` si posé (401) | notification Dozzle JSON (type `log`/`event`/`metric`) | 202 `{alert, status}` ; instance inconnue 404 `unknown instance` ; JSON invalide 500 |

### 2.2 Session (seulement si `OIDC_ISSUER` posé ; sinon `TRUST_USER_HEADER` → 401 sans en-tête, ou `UI_AUTH=none`, ou 403 « UI disabled… »)

| Méthode | Chemin | Rôle |
|---|---|---|
| GET | `/reporting/auth/login?next=` | Code + PKCE S256, `state`, `nonce` ; cookie `dzr_flow` (signé, 600 s, HttpOnly, Secure, Lax) ; 302 vers l'IdP ; 503 si IdP injoignable (ou 302 vers la porte de secours si elle est permise) |
| GET | `/reporting/auth/callback` | échange du code, `OIDC_REQUIRE_GROUP` (403), cookie `dzr_session` signé HMAC-SHA256 (identité seule, `SESSION_MAX_AGE` 8 h), log `oidc: login ok user= ip=` ; échec 400 |
| GET | `/reporting/auth/logout` | efface le cookie, `end_session_endpoint` si connu |
| GET/POST | `/reporting/auth/breakglass` | porte de secours scrypt (§ 4.1) ; 404 hors conditions ; 429 limiteur |
| — | autre `/auth/*` | 404 |
| — | non authentifié, hors `/auth/` | 302 `…/auth/login?next=<chemin>` |

### 2.3 Pages (GET, HTML, `Cache-Control: no-store`, `X-Frame-Options: DENY`, `Referrer-Policy: same-origin`)

| Chemin | Paramètres | Données lues |
|---|---|---|
| `` (overview) | — | alerts, findings, changes, log_volume, live_metrics (graphique d'erreurs 6 h/24 h/7 j, épingles) |
| `/findings` | `w` (15m…30d) | findings |
| `/findings/<id>` | — | findings + `search_logs` en direct (4 conteneurs max) + `findingGroups`/`findingEvidence` ; **peut appeler le LLM** (`ensureFix`, 45 s) |
| `/updates` | — | changes (kind=image) |
| `/alerts`, `/alerts/events`, `/alerts/muted` | `p` `q` `w` `tab` | alerts, events, mute_rules |
| `/alerts/<id>` | — | alerts + events + `kv alert:invest:<id>` |
| `/metrics` | `state` `sort` `w` | live_metrics, metric_roll |
| `/metrics/host/<hôte>` | `w` | metrics sommées par hôte |
| `/metrics/<instance>/<hôte>/<conteneur>` | `w` `raw` | metrics, alerts, events |
| `/logs` | `q` (LogsQL réduit : `level:`, `container_name:`), `container`, `from`, `to`, `live` | log_lines, log_volume ; **lit Dozzle en direct** pour un conteneur (`tailContainer`) |
| `/instances` | — | containers, hosts + `GET /api/version` (cache 10 min) |
| `/integrations` | `tab` (mcp, chat…) | api_tokens, mcp_calls, kv mute, catalogue des 27 outils (lu par un client MCP en mémoire) |
| `/ask` | — | formulaire |
| `/logo/<clé>` | `[a-z0-9._-]{1,80}` | PNG de `ASSETS_DIR/{app-tiles,stack-logos}`, `Cache-Control: private, max-age=86400` ; 404 |
| `/integrations/chat` | — | 303 → `/integrations?tab=chat` |
| `/settings`, `/link`, `/integrations/*` | — | 303 → `/integrations` |

Langue : cookie `lang=fr|en`, sinon `Accept-Language` commençant par `fr`, sinon `en`. 77 clés i18n × 2 langues. Thème : `data-theme` posé par un script inline.
Autres chemins : 404 `not found`. Méthodes autres que GET/POST sous le préfixe : 405.

### 2.4 Actions (POST `application/x-www-form-urlencoded` ≤ 32 000 octets, champ `action`)

| Chemin | `action` | Effet | Réponse |
|---|---|---|---|
| `/integrations` | `create_token` (`name` ≤ 40, `[\w .@+-]`) | jeton `dz_<32 octets base64url>`, hash sha256 stocké, secret en `kv token:flash` (affiché une fois) | 303 `/integrations?tab=mcp` |
| `/integrations` | `revoke_token` (`id`) | `api_tokens.revoked=1` | 303 |
| `/integrations` | `mute_for` (`for` : 1h, 8h, week, tomorrow) | `kv mute_until` ; saute hub ET mail | 303 `/integrations` |
| `/integrations` | `unmute` | `mute_until=0` | 303 |
| `/alerts/<id>` | `fix` | `status=resolved` | 303 |
| `/alerts/<id>` | `mute` | ligne `mute_rules`, `status=muted` | 303 |
| `/alerts/<id>` | `rate_up`, `rate_down` | `alerts.rating` ±1 (2e clic = 0) | 303 |
| `/alerts/<id>` | `ask` | logs 2 h + événements → `investigate()` LLM | **200 HTML** (réponse intégrée) |
| `/alerts/<id>` | `investigate` | `askAbout()` → `kv alert:invest:<id>` | 303 |
| `/findings/<id>` | `fix`, `ignore`, `rate_up`, `rate_down` | `findings.status/ignored/rating` | 303 |
| `/findings/<id>` | `ask` | `findingContext` → `investigate()` | 200 HTML |
| `/metrics/<i>/<h>/<n>` | `ask` | moyennes 1 h → `askResult()` | 200 HTML |
| `/ask` | `ask` (`q`) | vue d'ensemble 24 h → `askResult()` | 200 HTML |

Constats pour le port (à décider, pas à copier à l'aveugle) : aucune protection CSRF (seul `SameSite=Lax`) ; les erreurs de corps (JSON invalide)
donnent 500 et non 400 ; `/mcp` est ouvert si aucun jeton n'existe ; une `action` inconnue sur un chemin POST valide retombe sur 405.

## 3. Outils MCP (27)

Noms exacts du catalogue Dozzle Cloud ; schémas `zod` ; `readOnlyHint`/`destructiveHint` posés ; toute erreur rendue `isError` avec le préfixe `<outil> failed: `.
Fenêtres relatives `30m`, `2h`, `3d` ou ISO ; défaut 7 j (events, alertes, changements) ou 1 h (logs, stats).

| # | Outil | Lit / écrit | Remarque de port |
|---|---|---|---|
| 1 | `history_get_events` | SQLite `events` | filtre conteneur par résolution de nom puis `LIKE` |
| 2 | `metrics_container_stats` | SQLite `metrics` | agrégat pondéré par `samples` ; tri cpu/memory/network/disk |
| 3 | `metrics_container_timeseries` | SQLite `metrics` | pas = ⌈fenêtre/points/30 s⌉×30 s |
| 4 | `history_get_alerts` | `alerts` | |
| 5 | `history_get_findings` | `findings` + `kv review:*` | avertissement si revue figée > 36 h (ticket 3530) |
| 6 | `ignore_finding` | écrit `findings` | |
| 7 | `mute_pattern` | écrit `mute_rules` | |
| 8 | `list_mute_rules` | `mute_rules` | |
| 9 | `unmute_pattern` | écrit `mute_rules` | |
| 10 | `history_container_changes` | `changes` + `events` | repli des `die` consécutifs « (×N) » |
| 11 | `search_logs` | **Dozzle en direct** (MCP natif) | 8 lectures en parallèle, `max_containers` 60 |
| 12 | `list_dozzle_instances` | Dozzle `GET /api/version` + SQLite | |
| 13 | `rpc_check_image_updates` | Dozzle `GET /api/image/check` | |
| 14-16 | `rpc_create_{event,log,metric}_notification` | Dozzle `POST /api/notifications/rules` | `ALLOW_ACTIONS` ; crée/aligne le dispatcher |
| 17 | `rpc_find_containers` | **`GET /api/events/stream` (SSE)** via `containers()` | seul appelant du flux hors collecteur : à remplacer aussi |
| 18 | `rpc_get_running_container_stats` | SQLite `metrics` | |
| 19 | `rpc_inspect_container` | Dozzle `…/inspect` | 60 000 car. max |
| 20 | `rpc_list_hosts` | Dozzle `GET /` (config injectée dans l'HTML) | |
| 21 | `rpc_list_notifications` | Dozzle `GET /api/notifications/rules` | |
| 22-23, 25-26 | `rpc_{remove,restart,start,stop}_container` | Dozzle `POST …/actions/<a>` | `ALLOW_ACTIONS` |
| 24 | `rpc_rollback_container` | SQLite `changes` | échoue toujours, en citant l'image précédente |
| 27 | `rpc_update_container` | Dozzle `…/actions/update` + écrit `changes` (kind `update-request`) | |

Résolution d'un nom de conteneur (`resolveContainer`) : égalité, puis préfixe d'id, puis préfixe de nom, puis sous-chaîne ; un seul par `(instance, hôte, nom)` ; ambigu → message listant les candidats.

## 4. Authentification

### 4.1 `auth/oidc-gate.ts` (426 lignes)

OIDC par `openid-client` (découverte mise en cache 10 min, délai 3 s). Cookies HMAC-SHA256 (`dzr_session`, `dzr_flow`). Porte de secours **conforme au contrat
`oidc_gate.py` v4** (hash `scrypt:n:r:p:sel:clé`, N=2^15 par défaut) : désactivée sans `OIDC_BREAKGLASS_HASH`, mode `idp-down` (IdP muet 3 s) ou `always`, CIDR
`OIDC_BREAKGLASS_CIDRS` (défaut `100.64.0.0/10`), IP cliente par `X-Forwarded-For` **seulement** depuis `OIDC_TRUSTED_PROXIES`, refus au démarrage si un CIDR couvre
`OIDC_BREAKGLASS_FORBIDDEN_IPS`, limiteur 5/IP et 20 au total sur 15 min, alerte POST JSON `{channel:"security",title,message}` vers `OIDC_BREAKGLASS_ALERT_URL`,
session de secours `OIDC_BREAKGLASS_MAX_AGE` (3 600 s), formulaire HTML bilingue. `safeNext` : chemins sous le préfixe seulement (pas de `//`, pas de `\`).

À écrire à la main en Rust (aucune crate) : IPv4/IPv6/CIDR, HMAC-SHA256 (`hmac`/`sha2` sont au lock), base64url, scrypt (PBKDF2-HMAC-SHA256 + Salsa20/8 ; vecteur de
test = le hash produit par `oidc_gate.py`), PKCE, client HTTPS (rustls déjà au lock via `alerts-hub`). Validation de l'`id_token` : il vient directement de l'endpoint de
jeton en TLS, la signature peut ne pas être vérifiée (OIDC Core § 3.1.3.7 point 6) ; à confirmer par la session.

### 4.2 Jetons MCP

`MCP_TOKEN` d'environnement (acteur « litellm », non tourné) + jetons `dz_` hashés sha256 (`api_tokens`), comparaison en temps constant, journal 7 j (`mcp_calls`).

### 4.3 Dozzle

`DOZZLE_AUTH` : `none`, `forward-proxy` (en-têtes utilisateur et rôles ; en prod `DOZZLE_PROXY_ROLES=all`), `simple` (login `POST /api/token`, cookie `jwt`, relogin sur 401).
`DOZZLE_MCP_TOKEN` en Bearer vers le MCP natif.

## 5. Collecteur, ingestion, sources externes

### 5.1 Collecteur (`collector.ts`, 333 lignes) — À REMPLACER (décision de Fred, ticket 4213)

Aujourd'hui : un flux `GET /api/events/stream` (SSE) par instance Dozzle. Messages traités : `containers-changed` (instantané ; ignoré si vide ; retire les id absents d'un hôte),
`container-updated`, `container-stat` (1/s/conteneur, ~330 msg/s), `container-event`, `container-health`, `update-host`. Effets :

| Effet | Détail |
|---|---|
| `containers` | upsert par `(instance, id)` ; **changements comparés par (hôte, nom)** (un conteneur recréé change d'id mais pas de nom) : kinds `image` (origine `dozzle` si `container-updated`, sinon `outside`), `config` (label `com.docker.compose.config-hash`), `exit`, `oom` |
| `events` | `die` (niveau `error` sauf code 0/130/143 ; 137 → `warning`), `oom` (error), `start`, `destroy`, `health_status` (unhealthy → warning) ; `die/destroy` → `containers.state='exited'` + supprime `live_metrics` ; `start` → `running` (ticket 3456) |
| `metrics` | buckets de `BUCKET_SECONDS` (30) : moyenne+pic CPU, mémoire (octets et %), débit réseau/disque = delta de compteurs cumulés / durée ; en plus `live_metrics` (dernier échantillon) et `metric_roll` (cumul horaire pondéré par `samples`) ; une transaction par flush |
| `hosts` | `GET /` + extraction du tableau `"hosts":[...]` de la config injectée dans l'HTML (pas d'endpoint JSON) |

Reconnexion : backoff 1 s → 60 s. À la déconnexion, flush final. **Le port ne doit plus ouvrir ce flux** : la connexion démarre le StatsCollector de Dozzle, qui survit 6 h
(`collector_lifecycle.go`, `Release(6h)`). Source de remplacement et mesure sur dockerd : plan § Unité 1.

### 5.2 Appels sortants vers Dozzle (hors flux)

`GET /` (hôtes), `GET /api/version`, `POST /api/token` (mode simple), `POST /api/containers/logs` (3 formes : `min` pour la queue, `maxStart` pour le remplissage, plage libre), `POST /api/mcp`
(MCP natif : `initialize`, `notifications/initialized`, `tools/call` `get_container_logs` / `search_container_logs`, session `Mcp-Session-Id` réinitialisée sur 400/404),
`GET …/inspect`, `POST …/actions/{start,stop,restart,remove,update}`, `GET …/image/check`, `GET /api/image/check`, `GET/POST /api/notifications/rules`, `GET/POST/PUT /api/notifications/dispatchers[/<id>]`.
Niveaux de log : liste explicite obligatoire (liste vide = zéro ligne).

### 5.3 Ingestion des logs (`logs/ingest.ts`) — consommateur de dockerd à part entière

Boucle : toutes les 5 s (2 s quand du travail attend), les 20 conteneurs `running` au curseur le plus ancien, 4 en parallèle, page de 500 lignes la plus ancienne
(`maxStart`) depuis le curseur (ou 30 j en arrière). `log_lines` (index unique `(instance, conteneur, ts, message)`), `log_volume` (compteurs 15 min par niveau), `log_cursor`.
404 de Dozzle → conteneur marqué `exited` (ticket 3456). **Mesuré par le ticket 4213 : ces relectures continues pèsent sur dockerd autant que le flux de stats** ; le port
doit repenser la source (plan § Unité 1).

### 5.4 Webhook d'alertes (`alerts.ts`, 208 lignes)

Notification Dozzle → `describe()` (kind, niveau, motif normalisé par `logPattern` : uuid, ip, date, hex, nombres → jetons), empreinte
`instance|règle|hôte|conteneur|kind|motif`. Triage dans l'ordre : (1) même empreinte dans `batchMs` (60 s) → fusion (`event_count`) ; (2) règle de sourdine → `muted` ;
(3) alerte `sent` de même empreinte dans `incidentMs` (6 h, **×4 si un pouce bas existe**) → `suppressed` « rolled into prior incident », `absorbed+1` ; (4) ≥ 6 alertes `sent`/conteneur/h →
`suppressed` « held back » ; sinon `sent` et `onSent`. `onSent` : résumé LLM (`LLM_SUMMARY_MODEL`), puis `notify()` = (hors sourdine globale) mail SMTP puis hub `NOTIFY_URL`.

### 5.5 Notifications (`notify/*`)

`dispatcher.ts` : retrouve/crée/réaligne le dispatcher webhook Dozzle « dozzle-reporting » (id en cache `kv dispatcher:<instance>`, en-tête `Authorization: Bearer <WEBHOOK_SECRET>`).
`mute.ts` : sourdine globale jusqu'à 1 h / 8 h / 7 j / minuit local (calcul de fuseau par `Intl`). `digest.ts` : rapport quotidien fr/en (alertes 24 h, constats ouverts,
mises à jour d'image, constats revenus ; rien à dire → pas d'envoi). `smtp.ts` : SMTP clair **sans AUTH ni STARTTLS** à la main (EHLO, MAIL FROM, RCPT TO, DATA, QUIT ; en-têtes MIME,
sujet encodé base64 si non ASCII, dot-stuffing). Hub : POST JSON `{channel,title,message}` (`NOTIFY_FORMAT=json`) ou ntfy (en-tête `Title` ASCII).

### 5.6 Revue LLM (`llm/review.ts`, 299 lignes)

`chat()` : `POST <LLM_BASE_URL>/chat/completions`, `temperature 0.1`, `response_format json_object` au besoin, délai `LLM_TIMEOUT_MS` (300 s), repli sur `reasoning_content` si `content` vide.
`summarizeAlert` (JSON `{title, summary}`), `askAbout`/`askResult`/`investigate` (invites en anglais, réponse dans `LLM_LANGUAGE`, repli `LLM_MODEL` → `LLM_SUMMARY_MODEL` → notice),
`ensureFix` (génère et stocke le correctif manquant d'un constat), `reviewLogs` : lit 24 h de warn/error/fatal par conteneur `running` (MCP natif, 8 en parallèle, dédoublonnage par forme,
8 motifs max/conteneur), découpe en blocs de `LLM_CHUNK_CHARS` (12 000), chaque bloc retente sur `LLM_SUMMARY_MODEL`, réconcilie les `findings` (nouveau → `open`, revu → `ongoing`,
absent → `resolved`, `resolved` revu → `open` + `reopened+1`), un bloc en échec protège les constats de ses conteneurs ; `kv review:last_run|last_ok|last_error`.

## 6. Stockage

SQLite, un fichier (`DB_PATH`, `/data/dozzle-reporting.db`), WAL, `synchronous=NORMAL`, `busy_timeout=5000`. Schéma réel : `appli/sql/schema.sql` (repris tel quel de `store/db.ts`).

| Table | Rôle | Écrite par |
|---|---|---|
| `containers`, `hosts` | instantané Dozzle | collecteur |
| `events`, `changes` | cycle de vie, changements | collecteur, `rpc_update_container` |
| `metrics`, `live_metrics`, `metric_roll` | buckets 30 s, dernier échantillon, cumul horaire | collecteur |
| `alerts`, `mute_rules` | alertes, sourdines | webhook, UI, MCP |
| `findings` | constats de la revue | revue, UI, MCP |
| `kv` | état divers (`review:*`, `digest:last`, `mute_until`, `dispatcher:*`, `alert:invest:*`, `token:flash`, `token:err`) | partout |
| `api_tokens`, `mcp_calls` | jetons MCP, journal 7 j | UI, `/mcp` |
| `log_lines`, `log_volume`, `log_cursor` | index de logs | ingestion |

Rétention : `prune()` 30 j sur metrics/events/changes/alerts(`last_ts`)/findings résolus/metric_roll/log_lines/log_volume, 7 j sur `mcp_calls`. Migrations : `addColumn` (`findings.reopened`, `alerts.rating`, `findings.rating`).
**Le port doit ouvrir le fichier TS existant tel quel** (rejeu sur copie, retour arrière sans conversion).

## 7. Frontend actuel et ce qu'il impose

`web/ui.ts` (1 868 lignes) fabrique **tout le HTML, le CSS et trois scripts en chaînes TypeScript** (`CSS`, `THEME_JS`, `LOG_ZOOM`, pages) : interdit par la règle 13 pour le port.
Graphiques en SVG produits côté serveur (`spark`, `dayChart`, `logBars`, histogrammes) avec infobulles `data-tt` (JSON) lues par `charts.js` (110 lignes, vrai fichier).
Page sans JS obligatoire (rafraîchissement par `<meta refresh>` en mode Live). `deploy/savethemall/head.html` injecte le CMP (`HEAD_INCLUDE`). 14 pages, 47 icônes Lucide inline (`icons.ts`).
Le socle appli maison (OIDC + secours, thème, FR/EN, pied légal, Umami) est posé en emplacements dans ce dépôt : `web/templates/layout.html`, `web/static/*` (copies du design system), § plan.

## 8. Variables d'environnement (noms seulement)

**Secrets** (OpenBao `vm-docker/dozzle-reporting`, jamais lus ici) : `LLM_API_KEY`, `MCP_TOKEN`, `WEBHOOK_SECRET`, `SESSION_SECRET` (≥ 32 car.), `OIDC_CLIENT_SECRET`, `OIDC_BREAKGLASS_HASH`,
`DOZZLE_PASSWORD`, `DOZZLE_MCP_TOKEN`, `NOTIFY_TOKEN`, `NOTIFY_URL` (traitée comme secrète : « jamais rendue »), `OIDC_BREAKGLASS_ALERT_URL`.

Dozzle : `DOZZLE_URL`, `DOZZLE_INSTANCES` (JSON), `DOZZLE_INSTANCE_ID`, `DOZZLE_INSTANCE_NAME`, `DOZZLE_AUTH`, `DOZZLE_PROXY_USER_HEADER`, `DOZZLE_PROXY_USER`, `DOZZLE_PROXY_ROLES_HEADER`, `DOZZLE_PROXY_ROLES`, `DOZZLE_USERNAME`.
Service : `DB_PATH`, `PORT`, `BASE_PATH`, `PUBLIC_URL`, `TZ`, `RETENTION_DAYS`, `BUCKET_SECONDS`, `ALLOW_ACTIONS`, `ASSETS_DIR`, `HEAD_INCLUDE`, `WEBHOOK_BASE_URL`, `MCP_ADVERTISE_URL`, `LITELLM_MCP_URL`.
LLM : `LLM_BASE_URL`, `LLM_MODEL`, `LLM_SUMMARY_MODEL`, `LLM_LANGUAGE`, `LLM_TIMEOUT_MS`, `LLM_CHUNK_CHARS`, `REVIEW_HOUR`.
Notifications : `SMTP_HOST`, `SMTP_PORT`, `SMTP_FROM`, `NOTIFY_EMAIL`, `NOTIFY_FORMAT`, `NOTIFY_CHANNEL`.
Auth UI : `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `OIDC_REQUIRE_GROUP`, `SESSION_MAX_AGE`, `OIDC_TRUSTED_PROXIES`, `OIDC_BREAKGLASS_{USER,MODE,CIDRS,MAX_AGE,FORBIDDEN_IPS}`, `TRUST_USER_HEADER`, `UI_AUTH`.

Prod (compose hôte, `decisions.md`) : conteneur `dozzle-reporting`, `mem_limit 512m`, `init: true`, port `10.234.1.43:8295`, volume `/opt/docker/dozzle-reporting/data`, montage lecture seule `00-infra/assets`,
réseau `infrastructure_network`, `LLM_MODEL=mistral-large`, `LLM_SUMMARY_MODEL` = modèle local, `WEBHOOK_BASE_URL=http://10.234.1.43:8295`. Sauvegarde `db-backup-all.sh` (17:15). MetaMCP serveur `dozzle`. Sonde Gatus `/healthz`.

## 9. Les 78 tests pnpm (vitest) et ce qu'ils couvrent

| Fichier | Tests | Couvre |
|---|---|---|
| `alerts.test.ts` | 8 | `logPattern` ; triage (fusion de lot, absorption dans l'incident, nouvelle alerte après fenêtre, plafond/h, `resolve`, sourdine/levée) ; pouce bas = fenêtre ×4 |
| `collector.test.ts` | 8 | homonymes sur deux hôtes ≠ changement ; changement d'image sur recréation ; bucket (moyenne, pic, débits) ; retrait par hôte ; instantané vide sans effet ; `live`+`roll` ; niveau d'exit ; `parseSse` à cheval sur les chunks |
| `dispatcher.test.ts` | 3 | réalignement d'URL, dispatcher déjà aligné, création |
| `ghosts.test.ts` | 4 | `die`/`destroy`/`start` suivent l'état ; 404 d'ingestion retire le conteneur |
| `logfetch.test.ts` | 3 | queue de conteneur (dernières lignes), `min` jamais `maxStart` |
| `logindex.test.ts` | 2 | comptage, doublons, filtres |
| `oidc-gate.test.ts` | 12 | CIDR v4/v6, `clientIp`, cookies signés, hash de secours compatible Python, limiteur, refus CIDR/WAN, `accessLine` |
| `review.test.ts` | 7 | secours par bloc (3530), bloc en échec protège ses conteneurs, `reasoning_content`, notice jamais vide, journal `ask:` |
| `surface.test.ts` | 31 | rendu HTML des pages FR/EN, instances, métriques, logs, constats, alertes, intégrations, jetons, sourdine globale, SMTP réel vers un faux relais, logos, graphique d'Overview, page d'hôte, catalogue MCP, infobulles, page constat, « Ask about this » |

Ce que les tests **ne couvrent pas** et que l'oracle doit couvrir : les routes HTTP réelles et leurs statuts/en-têtes, `/mcp` de bout en bout (27 outils), le webhook, l'OIDC de bout en bout,
les POST d'actions, la revue complète, les mails réels, la migration de schéma, la rétention. Le port des tests : 78 cas Rust à parité + ces trous (plan § Couverture).

## 10. Dépôt et déploiement de l'ancien

Dépôt `analogique/dozzle-reporting` (Gitea, source) + `Fguarien/dozzle-reporting` (GitHub public, MIT) ; déploiement `app-deploie.sh dozzle-reporting --reel --build` (image Node 24 alpine
épinglée par digest, `pnpm install --frozen-lockfile`, utilisateur `node`, `HEALTHCHECK wget /healthz`). Exception garde-Rust posée pour `src/web/assets/**` (ticket 4307).
