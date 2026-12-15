//! dozzle-reporting — port Rust de l'appli TypeScript (`10-stacks/dozzle-reporting/src`, ticket 4216).
//!
//! PHASE 1 (squelette) : le binaire démarre, lit sa configuration, sert `/healthz` et les fichiers
//! statiques du frontend (`web/static`). Le reste du périmètre est décrit dans `docs/inventaire.md`
//! et ordonné dans `docs/plan-de-port.md`. Aucun écart assumé n'est encore posé : ils seront
//! numérotés ICI, en tête de ce fichier, au fil des unités (règle du parc : un écart non nommé est un bug).
//!
//! ÉCARTS ASSUMÉS (numérotés ; un écart non nommé est un bug)
//!  1. `build.rs` appelle `cc` et `ar` directement : pas de crate `cc` (aucune ligne de plus au Cargo.lock).
//!  2. L'ordre des ex æquo de `ts` dans la page Logs n'est pas un contrat (le TS les rend dans un ordre indéterminé, bruit
//!     d'ordre mesuré sur le cas `logs`) : tri par `ts DESC` seul, comme le TS, sans départage.
//!  3. Journal d'accès : `ip=` est l'adresse du pair TCP tant que `clientIp` (X-Forwarded-For de confiance) n'est pas porté (U6) ;
//!     `user=` vaut `-` tant que l'auth n'est pas portée.
//!  4. Un substitut UTF-16 isolé (tronquage `slice(0, n)` au milieu d'un emoji : 200 pour le journal, 500 pour les logs) est écrit
//!     U+FFFD : une `String` Rust ne peut pas en porter. C'est aussi ce que node écrit sur stdout ; l'oracle est normalisé par
//!     `toWellFormed()` dans le cas, jamais dans le port.
//!  5. Arrêt : SIGTERM/SIGINT sortent en code 0 sous 100 ms (2 s au plus quand un collecteur vide son bucket en cours) (le TS ferme ses serveurs, sort au plus tard à 2 s) ; SQLite est
//!     transactionnel, rien à vider.
//!  6. `config_json` (table containers) : clés triées, le TS garde l'ordre d'insertion de Dozzle ; même JSON, comparé comme tel.
//!  7. `update-host` (rafraîchissement des hôtes) appartient à la source de données, pas au cœur du collecteur.
//!  8. EXTENSION 4317 : label `dozzle.reporting.niveau` (debug/info, warn, error, off) ; aucun oracle TS, tests de spécification.
//!  9. Métriques : un échantillon `query_range` par pas de 15 s alimente le cœur (moyenne et pic sur 30 s calculés par lui), pas `avg_over_time`.
//! 10. Mémoire en % : limite cAdvisor nulle (sans limite) = 0 %, Dozzle la rapportait à la mémoire de l'hôte.
//! 11. Session MCP de Dozzle : une seule initialisation (le TS ré-initialise à chaque appel quand Dozzle ne rend pas d'`Mcp-Session-Id`).
//! 12. Au plus 25 `inspect` par passe de liste ; au-delà `die` sans code de sortie.
//! 13. Un conteneur qui disparaît de la liste sans état non-`running` intermédiaire n'émet pas d'événement ; `containers-changed` le retire.
//! 14. Reprise : après une coupure, rattrapage depuis Prometheus (30 min au plus) ; le TS perdait les échantillons de la coupure.
//! 15. `parseSse` (flux SSE de Dozzle) sans objet : le flux n'est jamais ouvert.
//! 16. Logs : l'outil MCP rend les N plus récentes lignes ; le port remonte sur 3 pages au plus, le reste plus ancien est perdu (le TS paginait du plus ancien).
//! 17. Logs : lecture séquentielle, cadence 60 s (le TS : 4 en parallèle, 2 s).
//! 18. Logs : une ligne sans horodatage lisible est ignorée.
//! 19. Fuseaux (U2) : les fichiers TZif sont lus dans `ZONEINFO_DIR` (défaut `/usr/share/zoneinfo`) ; Node embarque ICU. L'image finale du
//!     port devra fournir `tzdata` (à traiter en U8) ; fuseau introuvable = UTC et une ligne de journal.
//! 20. `muteDeadline("tomorrow")` : les deux défauts du TS sont REPRODUITS (décalage mesuré à `now`, pas à minuit ; millisecondes de `now`
//!     ajoutées à l'échéance). Le texte d'une erreur de connexion SMTP (`connect ...`) est celui du système, pas celui de Node.
//! 21. Les requêtes sortantes vers le hub et vers Dozzle (dispatcher) sont écrites comme le `fetch` de Node (mêmes octets, mêmes en-têtes dans
//!     le même ordre) ; le banc ne masque que le port de la ligne `host:` (`<HUB>`, `<DOZZLE>`), il change à chaque essai.
//! 22. Les variables des canaux (`SMTP_*`, `NOTIFY_*`) sont lues au démarrage, le TS les relit à chaque envoi. Le résumé LLM de l'alerte
//!     (`summarizeAlert`) est l'unité 4 : en attendant, le corps de la notification est l'échantillon brut (le TS sans `LLM_BASE_URL`).
//!     U4 : FERMÉ pour le résumé (`summarizeAlert`, modèle `LLM_SUMMARY_MODEL`) ; seule la lecture des variables au démarrage reste.
//! 23. Une seule instance Dozzle (`DOZZLE_INSTANCE_ID`, « main ») ; `DOZZLE_INSTANCES` n'est pas porté.
//! 24. Hub en `http://` seulement (une URL `https://` donne « notify failed: fetch failed ») ; les redirections ne sont pas suivies.
//! 25. EXTENSION 4317 : résumé hebdomadaire du problème principal (règle dans `notify/hebdo.rs`, planifié par `notify/planif.rs`, lundi à
//!     `REVIEW_HOUR` locale) ; aucun oracle TS, tests de spécification et mutant inverse.
//! 26. U3 : `rpc_find_containers` (et `trouver`) lit la liste par `list_containers` du MCP natif de Dozzle, comme le collecteur, et non
//!     par le flux `/api/events/stream` du TS (qui rallume le StatsCollector de Dozzle). Seule trace de plus côté Dozzle : la poignée de main MCP.
//! 27. U3 : `search_logs` interroge les conteneurs un par un (le TS : 8 à la fois). Les poignées de main sont imitées (`amorcer_concurrent`) ;
//!     l'ORDRE des requêtes n'est pas comparé par l'oracle pour cet outil. Un horodatage invalide (`NaN`) rend le comparateur du tri
//!     incohérent : V8 range alors par insertion dichotomique, imitée ici (exacte pour moins de 64 lignes, ordre non garanti au-delà).
//! 28. U3 : `Date.parse` : seules les formes ISO 8601 (`AAAA[-MM[-JJ]][T| ]HH:MM[:SS[.fff]][Z|±HH:MM]`) sont reconnues ; les formes de l'ancien
//!     analyseur de V8 (« Jan 14 2027 », `2027/01/14`, `2027-1-4`) donnent « invalide » ici, une date valide là-bas.
//! 29. U4 : `LLM_TIMEOUT_MS` et `LLM_CHUNK_CHARS` sont lues au démarrage (le TS les relit à chaque appel). Un délai négatif, infini ou
//!     illisible vaut 300 000 (le TS lève une erreur à chaque appel). Le délai borne la connexion et chaque lecture du port (pas la durée totale) :
//!     même message d'erreur (`The operation was aborted due to timeout`, `fetch failed`).
//! 30. U4 : un champ de réponse du LLM qui n'est pas une chaîne (`reasoning_content: 5`) est converti en texte ; le TS le rend tel quel puis échoue plus loin.
//! 31. U4 : `summarizeAlert` : un `title` ou `summary` qui n'est pas une chaîne est traité comme absent (le TS le passe à SQLite : « 5.0 »).
//! 32. U4 : la revue lit les conteneurs UN par UN et ne fait qu'une poignée de main MCP (le TS : 8 lectures à la fois, 8 poignées de main) ; l'ordre
//!     des preuves est celui de `containers` (le TS : ordre d'arrivée, indéterminé avec de vraies latences). Aucune requête vers Dozzle n'est comparée.
//! 33. U4 : une trouvaille dont `key`, `headline`, `severity`, `why` ou `fix` n'est pas une chaîne est ignorée (`key`, `headline`) ou stockée NULL
//!     (`why`, `fix`) ; le TS lie le nombre à SQLite (`5` devient « 5.0 ») ou échoue (booléen). Une `severity` non chaîne est convertie en texte.
//! 34. U4 : une charge utile envoyée au LLM coupée au milieu d'un emoji porte le substitut isolé comme `JSON.stringify` (`\ud83d`) : écart 4 FERMÉ pour les
//!     requêtes vers LiteLLM (caractère de l'usage privé du plan 16, réécrit en échappement). Les journaux et les avis gardent U+FFFD.
//! 35. (FERMÉ par U6b, écart 56) U4 : `LLM_BASE_URL` en `https://` n'était pas lue ; le client parle désormais TLS (rustls), certificat vérifié contre les racines embarquées (+ `TLS_CA_FILE`).
//! 36. U4 : les messages d'erreur de `JSON.parse` de V8 sont reproduits par un validateur (`llm/v8.rs`), vérifiés par 24 cas de l'oracle ; une forme
//!     que ces cas n'atteignent pas peut différer dans le texte d'un avis.
//! 37. U5a : la TÊTE du document (`<head>`) est celle du socle maison (`web/templates/layout.html` : CSS `homelab-sta-inc.css`, `charts.css`, `app.css`,
//!     JS `theme.js`, `i18n.js`, CMP, `charts.js` en fichiers statiques, règle 13) ; l'ancien inlinait CSS et JS. L'oracle compare le corps à partir de
//!     `<body>`, à l'octet. Le `<header>` du socle (`data-session`) n'est plus dans le corps : l'avatar de l'ancien en tient lieu (la session vient avec U6).
//! 38. U5a : deux langues, FR et EN, comme l'ancien serveur (`web/data/i18n.tsv`, extrait de `i18n.ts`). de/es/pt/zh/ru n'ont aucun oracle : U7.
//! 39. U5a : authentification de l'interface. L'OIDC (`OidcGate`) n'est pas porté (U6) : sans `TRUST_USER_HEADER` ni `UI_AUTH=none`, l'interface rend 403
//!     (le message de l'ancien) ; avec l'en-tête de proxy, 401 s'il manque. Seul `UI_AUTH=none` est couvert par l'oracle.
//! 40. U5a, FERMÉ en U5b : `fetchLogs` est porté (`pages/journaux.rs`) ; « Demander » et « Investiguer » envoient au modèle les vraies lignes error/warn/fatal des 2 h
//!     (couvert par l'oracle : faux MCP de journaux partagé par le banc et les tests, `source/faux_mcp.rs`).
//! 41. U5a : cadrage du corps. L'ancien répond en `Transfer-Encoding: chunked`, le port en `Content-Length` : même contenu, non comparé. `Allow` n'est jamais émis
//!     (comme l'ancien). Le bouton FR/EN du socle (`cycleLang` de `i18n.js`) ne posait pas le cookie `lang` lu par le serveur : FERMÉ par l'écart 47 (lien `/lang`, sans JavaScript).
//! 42. U5b : `h` non numérique (`?h=abc`, `NaN` dans l'ancien, qui n'affiche alors plus aucune série) vaut 24 ; les valeurs numériques sont bornées à [1, 720] comme l'ancien.
//! 43. U5b : `fetchLogs` lit les conteneurs UN par UN (l'ancien : 6 à la fois, avec une poignée de main MCP par lecteur, imitée par `amorcer_concurrent`) ; à horodatages
//!     égaux entre deux conteneurs, l'ordre est celui des cibles (l'ancien : ordre d'arrivée, indéterminé). Les requêtes chez Dozzle ne sont pas comparées par l'oracle.
//! 44. U5b : la version de Dozzle de `/instances` est gardée 10 minutes quand elle a été lue, comme l'ancien, mais dans une variable du processus (sans lecture vide gardée).
//!     La branche « hors ligne » (Dozzle muet) n'est pas atteignable par l'oracle (le faux répond toujours) : test de spécification `instances_hors_ligne_quand_dozzle_ne_repond_pas`.
//! 45. U5b : le séparateur de milliers de `fr-BE` est U+202F, celui de `en-US` la virgule (`grouper`) ; hors de ces deux langues rien n'est prévu (l'interface n'en sert que deux).
//! 46. U5b, FERMÉ : `/logs` est porté (`pages/logs.rs` : `parseLogsql`, `parseAccess`, `tailContainer`, `logsPage`, script de zoom en gabarit `logs_zoom.html`) ;
//!     lecture directe `logsNewest` = `Dozzle::logs_newest` (`POST /api/containers/logs`), index lu par `query_logs`. 32 cas de l'oracle (dont le zoom, le texte cherché, le cap de 200).
//! 47. U5b : le bouton FR/EN du socle est un LIEN `GET <base>/lang?l=fr|en` (cookie `lang`, 303 vers le `Referer` du même hôte, sinon l'accueil ; 400 pour toute autre valeur),
//!     et non plus le bouton à script `cycleLang()` de l'ancien : aucun JavaScript ajouté, aucune exception à `garde-rust` (décision de Fred, 2026-12-10). L'oracle réécrit, côté
//!     attendus et pour cet seul élément, `<button … onclick="cycleLang()">X</button>` en `<a … href="/reporting/lang?l=…">X</a>` (`bouton_langue_en_lien`) ; le reste du corps est comparé à l'octet.
//! 48. U5b : la note « aucun conteneur ne correspond » de `logsPage` n'est jamais produite par l'ancien (`queryLogs` ne rend pas de `note`) : elle n'est pas portée. Dans la lecture
//!     directe le délai « en N ms » vaut la durée réelle (`Env::horloge`) ; sous l'oracle (horloge figée) il vaut 0, comme l'ancien sous libfaketime.
//! 49. U5b : `Dozzle::logs_newest` garde `ts` entier (l'ancien le gardait flottant) ; une ligne dont `ts` est un booléen `true` vaut 1 comme `Number(true)`, une chaîne hexadécimale n'est pas lue.
//!     L'axe du volume en français (`fr-BE`) écrit mois et jour sur deux chiffres (`05/01`), en anglais sans zéro (`1/5`) : vérifié par l'oracle en janvier, septembre et décembre.
//! 50. U5c : `GET /findings/<id>` appelle `ensure_fix` sans la course de 45 s de l'ancien (`Promise.race`) ; la durée est bornée par le délai HTTP du client LLM. Une borne `id` hors des entiers sûrs de JS est lue comme `Number()` puis tronquée.
//!     `Env.mcp` donne aux pages le serveur MCP (outil `search_logs` appelé par le détail d'un constat, arguments validés comme par l'ancien `callTool`). U5c livre `/findings`, `/findings/<id>` et leurs POST (fix, ignore, rate_up, rate_down, ask) et le `ask` d'une métrique ; `integrations` reste à faire.
//! 51. U5c (fin) : le secret d'un jeton MCP frappé (`dz_` + 32 octets base64url, tirés de `/dev/urandom` comme `randomBytes`) est ALÉATOIRE : masque nommé `JETON_MCP`
//!     (`<JETON_MCP>` et `<PREFIXE_JETON_MCP>` pour le préfixe de 11 caractères de la liste), appliqué par `banc-capture u5` aux pages de l'ancien et par `pages/oracle.rs`
//!     au port. Les cas d'oracle rejoués (261) n'ouvrent JAMAIS la page qui montre le secret (POST `create_token` valide en fin de liste, aucun GET ensuite) : le masque est
//!     écrit et testé, il attend une recapture avec un `banc-capture` reconstruit ; le chemin « jeton montré une fois puis effacé » est un test de spécification du port.
//! 52. U5c (fin) : l'ancien tourne dans l'oracle SANS courriel, hub ni URL MCP posés : les branches « posées » de la page `integrations` (courriel `ON`, trois cartes de chat,
//!     URL MCP et ligne LiteLLM) ne sont couvertes que par le test de spécification `reglages_poses_et_jeton_montre_une_fois`. `Config` gagne `smtp`, `notify_email`,
//!     `mcp_advertise_url`, `litellm_mcp_url`, `notify_channel`, `hub_configured` (l'URL du hub n'est jamais gardée).
//! 53. (FERMÉ par U6b : pile TLS, écarts 56-58 ; texte d'origine conservé) U6 (ferme l'écart 39) : AUCUNE pile TLS dans le port. L'émetteur reste l'adresse publique en `https://` (l'ancien refuse `http://`), mais la découverte et l'échange du
//!     code passent par `OIDC_INTERNAL_URL` (variable NOUVELLE, `http://` interne) avec l'en-tête `Host` de l'émetteur ; sans elle, la découverte échoue et seule la porte de
//!     secours reste. La signature du jeton d'identité n'est pas vérifiée (comme `openid-client`, qui fait confiance au canal TLS ; ici, le réseau interne). L'URL de
//!     redirection de l'IdP (`authorization_endpoint`) reste publique : c'est le navigateur qui la suit.
//! 54. U6 : divergences voulues : un cookie dont le `decodeURIComponent` échoue est tenu pour absent (l'ancien lève et répond 500) ; une IPv6 illisible n'est dans aucune plage ;
//!     un préfixe CIDR vide vaut 0 (`Number("")`) ; `OIDC_BREAKGLASS_HASH` illisible rend 500 à la tentative (comme l'ancien qui lève). `clientIp` : ferme l'écart 3.
//! 55. (FERMÉ par l'oracle OIDC de l'ancien, 2026-12-10) U6 : l'ancien refuse `http://` et l'oracle n'avait pas de fournisseur. Maintenant : un faux fournisseur HTTPS (`auth/oidc_banc.rs`, certificat
//!     auto-signé, jeton RS256 de la clé d'essai) sert l'ancien (conteneur jetable de vm-compute-01, `NODE_EXTRA_CA_CERTS`, `--add-host`, horloge figée) ET le port (`auth/oracle_oidc.rs`) : 14 scénarios,
//!     deux passes identiques, `oracle/auth/oidc-attendus.json`. Octet pour octet : statut, `Location`, `Set-Cookie` (flux et session), corps, requêtes reçues par le fournisseur ; seul l'aléatoire
//!     est masqué (`<STATE>`, `<NONCE>`, `<CHALLENGE>`, `<VERIFIER>`, `<IDP>`, `<FLUX …>`) et la cohérence PKCE est CALCULÉE. Seuls les écarts 57 et 61 subsistent.
//! 56. U6b (ferme 35 et 53) : pile TLS `rustls` 0.23.46 + `ring` 0.17.14, racines Mozilla EMBARQUÉES (`webpki-roots` 1.0.12, figées à la compilation : une racine révoquée ou ajoutée
//!     attend une reconstruction ; le magasin système de l'image n'est pas lu). `TLS_CA_FILE` (variable NOUVELLE, PEM) ajoute des autorités (autorité interne du parc ; les tests y posent
//!     la racine de leur certificat auto-signé). TLS 1.2 et 1.3, une connexion par requête (pas de reprise), certificat et nom TOUJOURS vérifiés. Une fin de flux sans `close_notify` est
//!     acceptée si la longueur annoncée est atteinte (sinon : erreur de troncature). `OIDC_INTERNAL_URL` reste un saut optionnel, plus requis. Pas de proxy HTTP(S) (`fetch` n'en lit pas non plus).
//! 57. U6b : signature du jeton d'identité VÉRIFIÉE (RS256 par la clé du `jwks_uri` annoncé à la découverte, `kid` s'il y en a un ; HS256 par le secret du client), ce que `openid-client`
//!     ne fait pas (il se fie au canal TLS). Sans `jwks_uri`, ou pour un autre algorithme annoncé, rien n'est vérifié (comme l'ancien). JWKS relu à chaque connexion, sans cache.
//! 58. U6b : AUCUN oracle de l'ancien pour TLS ni pour la signature (l'oracle n'a ni autorité ni IdP) : tests de SPÉCIFICATION contre un faux serveur HTTPS rustls au certificat auto-signé
//!     fabriqué par l'essai (`source/tls_essai.rs`), journal de requêtes à l'octet, mutants inverses en CI. L'oracle OIDC de l'ancien (écart 55) : plan dans `docs/recapture-oracle.md`.
//! 59. U7 (ligne 30 de la parité Cloud, ferme l'écart 38) : sept langues, `web/data/i18n.tsv` à huit colonnes (clé, fr, en, de, es, pt, zh, ru). de/es/pt/zh/ru n'ont AUCUN oracle (l'ancien ne les
//!     connaît pas) : textes rédigés pour le port, gardés par les tests de complétude de `pages/texte.rs` (huit colonnes, aucun vide, mêmes variables que le français, colonnes réellement
//!     traduites, écritures attendues). Le choix suit l'ancien (cookie `lang`, puis `Accept-Language`) ; un cookie ou un en-tête de/es/pt/zh/ru est reconnu, un autre code retombe sur
//!     `en`. `GET /lang?l=` accepte les sept codes ; le bouton de page reste un basculeur (FR→EN, EN→FR, autre langue→EN) : la page ne propose pas de menu, le choix passe par l'URL
//!     `/lang?l=de` ou par le navigateur. Dates, heures, nombres, durées relatives et les quelques messages codés en dur (« Ask needs LLM_BASE_URL. »…) restent au format ANGLAIS dans les cinq
//!     langues ajoutées ; la langue des rapports du LLM (`LLM_LANGUAGE`) reste fr ou en.
//! 60. U7 (ligne 4 de la parité Cloud) : le rapport quotidien ajoute, sous chaque constat OUVERT qui porte un correctif (`findings.fix`), une ligne « Comment corriger : … » (EN : « How to
//!     fix: … »), blancs repliés, 240 caractères au plus ; sans correctif, rien. L'ancien `digest.ts` n'a pas cette ligne : seuls les cas d'oracle dont un constat a un `fix` pourraient
//!     différer (aucun dans `oracle/u2`). Test de spécification dans `notify/digest.rs`. L'heure d'envoi (21:00, `REVIEW_HOUR`, pas 07:00) reste celle de l'ancien.
//! 61. Oracle OIDC : la FORME des requêtes vers le fournisseur. L'ancien (`undici`) écrit `host:` en minuscules, `connection: keep-alive`, `accept-language: *`, `sec-fetch-mode: cors` et
//!     `accept-encoding: br, gzip, deflate` ; le port écrit `Host:`, `Connection: close` et ne dit ni langue, ni mode, ni codage (il ne décompresse pas : un `accept-encoding` ferait compresser
//!     la réponse). `oracle_oidc.rs` ramène les deux côtés à une forme canonique SANS ces quatre en-têtes (noms en minuscules, triés) ; chemin, hôte, `accept`, `content-type`, `user-agent`,
//!     `content-length` et corps restent comparés à l'octet. Écart 57 vu par l'oracle : l'ancien accepte un jeton à signature fausse (302, session ouverte) ; le port le refuse (400) et lit `/jwks/` :
//!     l'étape `jetons/signature-fausse` est vérifiée à part (400 contre 302), la requête `/jwks/` est retirée du côté du port avant comparaison.
//! 62. U7c (lignes 19, 20, 43, 44, 45 de la parité Cloud, `docs/extensions-u7.md`) : routes NOUVELLES `/ext/ongoing`, `/ext/changes`, `/ext/containers`, `/ext/recurrence`, `/ext/baseline` (aucune page de
//!     l'ancien ne change d'un octet : l'oracle U5 reste identique) ; textes en FR et EN seulement (les cinq autres langues retombent sur l'anglais) ; liens de menu posés à la bascule. Option
//!     `DIGEST_NOUVEAU_SEULEMENT=1` (désarmée par défaut) : le rapport quotidien omet les alertes « connues » (3 jours UTC distincts dans les 14 jours qui précèdent les dernières 24 h) et les constats
//!     ouverts depuis plus de 24 h ; sans elle, le rapport est celui de l'ancien. « Redémarrages » de la pastille = événements `die` des 7 derniers jours.
//! 63. U7d (lignes 12 et 39 de la parité Cloud, `docs/extensions-u7.md`) : `QUIET_HOURS_EMAIL` / `QUIET_HOURS_HUB` (plage `HH:MM-HH:MM` en heure locale, franchit minuit ; le canal ne reçoit rien dans la plage, pas de rattrapage ;
//!     illisible : le démarrage s'arrête) ; route nouvelle `/ext/proof/<id>[?m=cpu]` (SVG calculé, mémoire ou CPU de l'alerte). La ligne 39 reste PARTIELLE : ni le compte d'un motif, ni l'image dans la page d'alerte ou le courriel.
//! 64. U8 (décision 14 de la bascule) : option `EXT_MENU=1` (désarmée par défaut) pose cinq liens de menu vers `/ext/ongoing|changes|containers|recurrence|baseline` après le bloc Intégrations (FR/EN). Désarmée, le gabarit de l'ancien
//!     reste identique à l'octet (oracle U5 inchangé, recapture de l'ancien par `banc-capture u5` : 261 cas identiques) ; armée, la page change, par choix. Test de spécification `le_menu_pose_les_cinq_liens_ext_seulement_quand_ext_menu_est_arme`.
//! 65. Ticket 4914 (pièce 7 du socle, `20-runbooks/socle-appli-maison.md`) : la COQUILLE de l'interface est celle de Carbon (`web/templates/shell.html`, `web/static/app.css`, `web/static/session.js` resynchronisé sur le socle (staT, jamais window.t),
//!     modèle `00-infra/design-system/gabarit-appli.html`) : en-tête de 48 px (marque, utilisateur `data-session`, drapeau de la langue CIBLE, bouton de thème), index latéral et
//!     pied de page listant toutes les pages (le pied de page vient AVANT le pied légal du CMP), angles vifs, aucune ombre, couleurs des seuls jetons de `homelab-sta-inc.css`.
//!     Disparaissent : la recherche d'en-tête, les boutons cloche/cloud/engrenage (`/notifications`, `/settings` n'étaient que des
//!     redirections) et l'icône « demander » (devenue une entrée de l'index sous son libellé). Le corps n'est donc plus à l'octet celui de l'ancien (révise l'écart 37) ;
//!     le CONTENU de `<main>` l'est toujours. BANC : les attendus de l'ancien (`oracle/u5/attendus.json`, `oracle/captures`) ne sont NI recapturés NI réécrits (recapturer
//!     relancerait l'image TypeScript, interdit sur vm-claude, et effacerait l'oracle) : des deux côtés la coquille (de `<body>` à l'ouverture de `<main>`, et après `</main>`)
//!     devient un marqueur fixe avant comparaison (`pages::oracle::sans_coquille`, `banc-capture comparer` : `masques::sans_coquille`), le contenu de `<main>` reste comparé
//!     à l'octet. Un test (`la_coquille_est_neutralisee…`) prouve qu'un octet de `<main>` reste vu.

// Squelette de phase 1 : la plupart des éléments ne sont pas encore appelés.
#![allow(dead_code)]

mod alerts;
mod jsjson;
mod notify;
mod sha256;
mod tz;
mod webhook;
#[cfg(test)]
mod u2_oracle;
mod auth;
mod collector;
mod config;
mod horloge;
mod http;
mod llm;
mod mcp;
mod source;
#[cfg(test)]
use source::tls_essai;
mod store;
mod pages;
mod ui;

use http::{Reponse, Requete};
use std::net::TcpListener;
use std::path::{Component, Path};

fn type_de(nom: &str) -> &'static str {
    match nom.rsplit('.').next().unwrap_or("") {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Fichier statique sous `<web_dir>/static`, sans sortie du dossier (`..`, chemin absolu).
fn statique(web_dir: &str, relatif: &str) -> Reponse {
    let p = Path::new(relatif);
    if relatif.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Reponse::texte(404, "not found");
    }
    match std::fs::read(Path::new(web_dir).join("static").join(p)) {
        Ok(corps) => Reponse { code: 200, entetes: vec![("Content-Type".into(), type_de(relatif).into())], corps },
        Err(_) => Reponse::texte(404, "not found"),
    }
}

/// Réglages de l'interface lus à l'environnement au démarrage (`UI_AUTH`, `TRUST_USER_HEADER`) et fuseau d'affichage.
struct Interface {
    fuseau: tz::Fuseau,
    logos: pages::Logos,
    sans_auth: bool,
    en_tete_confiance: Option<String>,
    /// La porte OIDC (U6), quand `OIDC_ISSUER` est posée.
    porte: Option<auth::Porte>,
    /// `OIDC_TRUSTED_PROXIES` : d'où l'on croit `X-Forwarded-For` (journal d'accès compris).
    de_confiance: Vec<auth::Cidr>,
}

fn traiter(cfg: &config::Config, etat: Option<&webhook::Etat>, r: &Requete, now: i64) -> Reponse {
    if let Some(e) = etat {
        if let Some(rep) = webhook::traiter(e, r, now, &journal) {
            return rep;
        }
        if let Some(rep) = MCP.get().and_then(|m| m.traiter(e, r, now)) {
            return rep;
        }
    }
    if r.chemin == "/healthz" {
        // Phase 1 : pas encore de collecteur ; le champ `collectors` reste à 0.
        let corps = serde_json::json!({ "ok": true, "collectors": 0, "version": env!("CARGO_PKG_VERSION") }).to_string();
        return Reponse { code: 200, entetes: vec![("Content-Type".into(), "application/json".into())], corps: corps.into_bytes() };
    }
    let prefixe = format!("{}/static/", cfg.base_path);
    if r.methode == "GET" {
        if let Some(rel) = r.chemin.strip_prefix(&prefixe) {
            return statique(&cfg.web_dir, rel);
        }
    }
    if let (Some(e), Some(i)) = (etat, UI.get()) {
        let env = pages::Env { cfg, etat: e, fz: &i.fuseau, logos: &i.logos, now, horloge: Some(&crate::horloge::maintenant_ms), log: &journal, dz: MCP.get().map(|m| &m.dz), mcp: MCP.get(), sans_auth: i.sans_auth, porte: i.porte.as_ref(), en_tete_confiance: i.en_tete_confiance.clone() };
        if let Some(rep) = pages::servir(&env, r) {
            return rep;
        }
    }
    Reponse::texte(404, "not found")
}

fn main() {
    let env = |k: &str| std::env::var(k).ok();
    let cfg = match config::Config::depuis(&env) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    };
    let ecoute = match TcpListener::bind(("0.0.0.0", cfg.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("fatal: écoute sur :{} impossible : {e}", cfg.port);
            std::process::exit(1);
        }
    };
    println!("dozzle-reporting {} (squelette) écoute sur :{}", env!("CARGO_PKG_VERSION"), cfg.port);
    // Collecteur : seulement si PROMETHEUS_URL est posée. Sa base est la sienne (un fil, une connexion SQLite).
    let collecteur = match source::depuis_env(&env, &cfg, horloge::maintenant_ms()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    };
    if let Some(mut b) = collecteur {
        let base = match store::open_db(&cfg.db_path) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("fatal: {e}");
                std::process::exit(1);
            }
        };
        COLLECTEUR_ACTIF.store(true, std::sync::atomic::Ordering::SeqCst);
        std::thread::spawn(move || {
            b.executer(&base, &ARRET, &horloge::maintenant_ms, &std::thread::sleep);
            COLLECTEUR_ACTIF.store(false, std::sync::atomic::Ordering::SeqCst);
        });
    }
    let cfg = std::sync::Arc::new(cfg);
    let etat = match demarrer_services(&cfg, &env) {
        Ok(e) => Some(e),
        Err(m) => {
            eprintln!("fatal: {m}");
            std::process::exit(1);
        }
    };
    arret_propre();
    for flux in ecoute.incoming().flatten() {
        let cfg = cfg.clone();
        let etat = etat.clone();
        let pair = flux.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
        std::thread::spawn(move || {
            http::servir(flux, &|r| {
                auth::poser_pair(&pair);
                auth::poser_acteur(None);
                let rep = traiter(&cfg, etat.as_deref(), r, horloge::maintenant_ms());
                if r.chemin != "/healthz" {
                    let xff: Vec<&str> = r.entetes.iter().filter(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for")).map(|(_, v)| v.as_str()).collect();
                    let ip = UI.get().map_or_else(|| pair.clone(), |i| auth::ip_client(&pair, &xff.join(", "), &i.de_confiance));
                    let acteur = auth::prendre_acteur();
                    let l = auth::access_line(Some(&r.methode), &r.chemin, rep.code, acteur.as_deref(), Some(&ip));
                    println!("{} {l}", horloge::iso(horloge::maintenant_ms()));
                }
                rep
            })
        });
    }
}

/// Ligne de journal horodatée, comme `log()` du TS.
fn journal(m: &str) {
    println!("{} {m}", horloge::iso(horloge::maintenant_ms()));
}

/// Unité 2 : état du webhook, envoi des notifications quand une alerte part, dispatcher Dozzle (au démarrage, en fond), planificateur
/// du rapport quotidien et du résumé du lundi (boucle d'une minute, aucun timer externe).
fn demarrer_services(cfg: &std::sync::Arc<config::Config>, env: &dyn Fn(&str) -> Option<String>) -> Result<std::sync::Arc<webhook::Etat>, String> {
    use std::sync::atomic::Ordering;
    let mut canaux = notify::Canaux::depuis_env(env)?;
    let db = store::open_db(&cfg.db_path)?;
    let zone = tz::Fuseau::charger(&cfg.timezone, &cfg.zoneinfo_dir).unwrap_or_else(|e| {
        journal(&format!("timezone {}: {e} ; UTC utilisé", cfg.timezone));
        tz::Fuseau::utc()
    });
    canaux.fuseau = Some(zone.clone());
    let secret = cfg.webhook_secret.as_ref().map(|s| s.0.clone());
    let public = format!("{}{}", cfg.public_url, cfg.base_path);

    // Interface web (U5) : fuseau d'affichage, authentification (OIDC : U6), logos.
    let porte = match auth::oidc::config_depuis(env, &cfg.public_url, &cfg.base_path) {
        Ok(c) => c.map(auth::Porte::nouvelle),
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    };
    let de_confiance = match auth::parse_cidrs(&env("OIDC_TRUSTED_PROXIES").filter(|v| !v.is_empty()).unwrap_or_else(|| "127.0.0.1/32,::1/128".into())) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    };
    journal(&format!(
        "UI auth: {}",
        match (&porte, env("TRUST_USER_HEADER").filter(|v| !v.is_empty())) {
            (Some(p), _) => format!("OIDC {}{}", p.cfg.issuer, if p.cfg.secours.hash.is_some() { " + break-glass" } else { "" }),
            (None, Some(h)) => format!("proxy header {h}"),
            (None, None) if env("UI_AUTH").as_deref() == Some("none") => "NONE (UI_AUTH=none)".to_string(),
            _ => "disabled".to_string(),
        }
    ));
    let _ = UI.set(Interface {
        porte,
        de_confiance,
        fuseau: zone.clone(),
        logos: pages::charger_logos(&cfg.assets_dir),
        sans_auth: env("UI_AUTH").as_deref() == Some("none"),
        en_tete_confiance: env("TRUST_USER_HEADER").filter(|v| !v.is_empty()).map(|v| v.to_lowercase()),
    });
    journal(&format!("logos: {} file(s) from {}", UI.get().map_or(0, |i| i.logos.len()), cfg.assets_dir));

    // Serveur MCP (unité 3) : mêmes outils que le TS, sur la même base que le webhook.
    {
        let lire = |k: &str| env(k).filter(|v| !v.is_empty());
        let mut dz = source::dozzle::Dozzle::new(&cfg.dozzle_url, source::dozzle::Auth::depuis_env(env), lire("DOZZLE_MCP_TOKEN"), std::time::Duration::from_secs(20));
        dz.undici = true;
        let r = mcp::Rt {
            fuseau: zone.clone(),
            instance: cfg.instance_id.clone(),
            instance_nom: env("DOZZLE_INSTANCE_NAME").unwrap_or_else(|| cfg.dozzle_url.clone()),
            instance_url: cfg.dozzle_url.trim_end_matches('/').to_string(),
            allow_actions: cfg.allow_actions,
            llm: lire("LLM_BASE_URL").is_some(),
            webhook_secret: secret.clone(),
            webhook_base: cfg.webhook_base_url.clone(),
            mcp_token: lire("MCP_TOKEN"),
            base_path: cfg.base_path.clone(),
        };
        let _ = MCP.set(mcp::Mcp::new(r, dz));
    }

    // onSent : résumé LLM de l'alerte (titre court + deux phrases, modèle de résumé), puis mail et hub, sur un fil à part (le TS ne fait pas
    // attendre la réponse au webhook). Sans `LLM_BASE_URL`, ou si le résumé échoue, le corps est l'échantillon brut (écart 22 fermé : unité 4).
    let envoi = {
        let (canaux, chemin, llm) = (canaux.clone(), cfg.db_path.clone(), cfg.llm.clone());
        move |a: &alerts::AlertRow| {
            let (a, canaux, chemin, public, llm) = (a.clone(), canaux.clone(), chemin.clone(), public.clone(), llm.clone());
            std::thread::spawn(move || {
                let mut titre = a.title.clone().unwrap_or_else(|| "alert".into());
                let mut corps = a.sample.clone().unwrap_or_default();
                let d = store::Db::ouvrir(&chemin);
                if let (Some(l), Ok(d)) = (&llm, &d) {
                    match llm::summarize_alert(l, &a) {
                        Ok((t, s)) => match alerts::Alerts::new(d, alerts::Options::default()).set_summary(a.id, Some(t.as_str()).filter(|t| !t.is_empty()), &s) {
                            Ok(()) => {
                                if !t.is_empty() {
                                    titre = t;
                                }
                                if !s.is_empty() {
                                    corps = s;
                                }
                            }
                            Err(e) => journal(&format!("summary of alert #{} failed: {e}", a.id)),
                        },
                        Err(e) => journal(&format!("summary of alert #{} failed: {e}", a.id)),
                    }
                }
                journal(&format!("alert #{} sent: {titre}", a.id));
                match d {
                    Ok(d) => notify::notifier(&d, &canaux, &titre, &format!("{corps}\n\n{public}/alerts"), horloge::maintenant_ms(), &journal),
                    Err(e) => journal(&format!("notify failed: {e}")),
                }
            });
        }
    };

    // Dispatcher : aligné au démarrage ; un échec se journalise et ne bloque pas le service.
    {
        let (c, auth, secret) = (cfg.clone(), source::dozzle::Auth::depuis_env(env), secret.clone());
        std::thread::spawn(move || {
            let Ok(d) = store::Db::ouvrir(&c.db_path) else { return };
            let mut dz = source::dozzle::Dozzle::new(&c.dozzle_url, auth, None, std::time::Duration::from_secs(20));
            dz.undici = true;
            if let Err(m) = notify::dispatcher::ensure(&d, secret.as_deref(), &mut dz, &c.instance_id, &c.webhook_base_url, &journal) {
                journal(&format!("dispatcher {}: {m}", c.instance_id));
            }
        });
    }

    // Planificateur : une fois par minute, à REVIEW_HOUR locale.
    {
        let (c, canaux) = (cfg.clone(), canaux.clone());
        let env_revue = (source::dozzle::Auth::depuis_env(env), env("DOZZLE_MCP_TOKEN").filter(|v| !v.is_empty()));
        std::thread::spawn(move || {
            let Ok(d) = store::Db::ouvrir(&c.db_path) else { return };
            loop {
                for _ in 0..600 {
                    if ARRET.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                let now = horloge::maintenant_ms();
                // La revue LLM part d'abord (comme le TS), en fond : elle dure des minutes, le rapport ne l'attend pas.
                if let Some(l) = &c.llm {
                    match notify::planif::revue_due(&d, &zone, i64::from(c.review_hour), now) {
                        Ok(true) => lancer_revue(&c, l.clone(), &env_revue),
                        Ok(false) => {}
                        Err(m) => journal(&format!("planification: {m}")),
                    }
                }
                match notify::planif::tick_avec(&d, &zone, i64::from(c.review_hour), &c.langue, now, c.digest_nouveau_seulement) {
                    Ok(v) => {
                        for (sujet, texte) in v {
                            notify::notifier(&d, &canaux, &sujet, &texte, horloge::maintenant_ms(), &journal);
                        }
                    }
                    Err(m) => journal(&format!("planification: {m}")),
                }
            }
        });
    }

    Ok(std::sync::Arc::new(webhook::Etat { db: std::sync::Mutex::new(db), secret, instance: cfg.instance_id.clone(), options: alerts::Options::default(), envoi: Box::new(envoi) }))
}

/// Revue quotidienne des journaux (U4) sur un fil à part, avec sa propre connexion à la base et son propre client Dozzle.
fn lancer_revue(c: &std::sync::Arc<config::Config>, llm: llm::Llm, env: &(source::dozzle::Auth, Option<String>)) {
    let (c, auth, jeton) = (c.clone(), env.0.clone(), env.1.clone());
    std::thread::spawn(move || {
        let d = match store::Db::ouvrir(&c.db_path) {
            Ok(d) => d,
            Err(e) => return journal(&format!("review failed: {e}")),
        };
        let mut dz = source::dozzle::Dozzle::new(&c.dozzle_url, auth, jeton, std::time::Duration::from_secs(20));
        if let Err(e) = llm::revue::review_logs(&d, &llm, &c.instance_id, &mut dz, &journal, horloge::maintenant_ms()) {
            journal(&format!("review failed: {e}"));
        }
    });
}

static MCP: std::sync::OnceLock<mcp::Mcp> = std::sync::OnceLock::new();
static UI: std::sync::OnceLock<Interface> = std::sync::OnceLock::new();
static ARRET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Vrai tant que le fil du collecteur n'a pas vidé son bucket de sortie.
static COLLECTEUR_ACTIF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn sur_signal(_: i32) {
    ARRET.store(true, std::sync::atomic::Ordering::SeqCst);
}

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
}

/// SIGTERM/SIGINT : un fil guette le drapeau posé par le gestionnaire (seule opération sûre dans un gestionnaire) puis sort à 0.
fn arret_propre() {
    // SAFETY: `signal` (libc, déjà liée par std) reçoit un gestionnaire `extern "C"` qui ne fait qu'une écriture atomique.
    unsafe {
        let h: extern "C" fn(i32) = sur_signal;
        signal(15, h as usize);
        signal(2, h as usize);
    }
    std::thread::spawn(|| {
        while !ARRET.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // Le collecteur vide son bucket (au plus 2 s) avant la sortie.
        for _ in 0..20 {
            if !COLLECTEUR_ACTIF.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        println!("{} stopping", horloge::iso(horloge::maintenant_ms()));
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> config::Config {
        config::Config::depuis(&|k| if k == "DOZZLE_URL" { Some("http://d".into()) } else { None }).unwrap_or_else(|e| panic!("{e}"))
    }

    fn get(chemin: &str) -> Requete {
        Requete { methode: "GET".into(), chemin: chemin.into(), requete: String::new(), entetes: vec![], corps: vec![] }
    }

    #[test]
    fn healthz_repond_json() {
        let r = traiter(&cfg(), None, &get("/healthz"), 0);
        assert_eq!(r.code, 200);
        assert!(String::from_utf8_lossy(&r.corps).contains("\"ok\":true"));
    }

    #[test]
    fn statique_refuse_la_sortie_du_dossier() {
        assert_eq!(statique("./web", "../Cargo.toml").code, 404);
        assert_eq!(statique("./web", "/etc/passwd").code, 404);
        assert_eq!(statique("./web", "").code, 404);
    }
}
