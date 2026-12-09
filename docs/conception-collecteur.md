# U1 — conception du collecteur (mesure D3 du 2026-12-09, lecture seule)

## Mesures

| Mesure | Résultat | Méthode |
|---|---|---|
| CPU de `dockerd` sur vm-docker, TS en service (flux `/api/events/stream` ouvert) | **57,9 % d'un cœur** sur 60 s (3 471 ticks) | `/proc/<pid dockerd>/stat` champs 14+15, deux relevés à 60 s |
| Rappel ticket 4213 (A/B, Dozzle arrêté) | 52 % puis 64 % avec ; 19 % puis 23 % sans | note du 2026-12-07 |
| Prometheus (cAdvisor) : conteneurs vus | 384 `container_last_seen{name!=""}` ; `container_cpu_usage_seconds_total`, `container_memory_working_set_bytes`, `container_spec_memory_limit_bytes` présents pour `dozzle-reporting` | requêtes instantanées, `prometheus:9090` depuis vm-docker |
| Étiquettes des séries cAdvisor | `name`, `image`, `instance`, `job`, `id`, `env` seulement : **aucune étiquette `container_label_*`** | même requête |

**Ce qui n'a PAS pu être mesuré en lecture seule** : le A/B « source de remplacement branchée, StatsCollector de Dozzle éteint ». Il faut déconnecter le TS (flux ouvert), attendre 6 h (le StatsCollector survit 6 h après la dernière déconnexion, note 4213 du 2026-12-07 17:34) puis mesurer `dockerd` avec le port seul. C'est donc la mesure de bascule (U8), pas d'avant-code : le plan le disait (« Ne se rejoue pas »). Ce qui est établi : le baseline à battre est **58 %**, la cible est **−0,4 cœur** (≈ 19-23 %).

## Décisions de conception (recos, à valider par la mesure de bascule)

1. **Métriques** : Prometheus `query_range`, pas 30 s, `avg_over_time` + `max_over_time` pour cpu/mémoire, `rate` pour réseau/disque, limite par `container_spec_memory_limit_bytes`. Même schéma `metrics`/`metric_roll`/`live_metrics` (U0). Aucune connexion à Dozzle.
2. **Cycle de vie** : diff d'états de la liste des conteneurs, clé `(hôte, nom)`, comme le TS (fantômes 3456, niveaux d'exit). Source de la liste : **à trancher en spike**, deux candidats : (a) séries cAdvisor `container_last_seen` / `container_start_time_seconds` (aucun appel à Dozzle ; ni le code de sortie ni les étiquettes), (b) outil MCP `list_containers` de Dozzle **si** son appel n'ouvre pas `/api/events/stream` (à vérifier : Dozzle v11.5.0, `store.go SubscribeEvents → startStats`). Le code de sortie et l'OOM : `container_oom_events_total` (cAdvisor) ou `inspect` à la demande sur un conteneur qui vient de mourir.
3. **Filtre par label (4317, ligne 25)** : le label (`dozzle.reporting.niveau=warn|error|off`, nom à confirmer par Fred) n'existe PAS dans les séries cAdvisor. Deux voies pour l'amener à la source : (A) cAdvisor lancé avec `--whitelisted_container_labels=dozzle.reporting.niveau` sur les six hôtes (changement d'infra : recréer cAdvisor partout, étiquette `container_label_dozzle_reporting_niveau` dans Prometheus) ; (B) lire `labels` dans la liste de conteneurs de Dozzle (le TS les reçoit déjà : `DzContainer.labels`), si la source de liste (2b) les rend. Reco : **(B) si le spike 2b le permet, sinon (A)** ; dans les deux cas le filtre s'applique **avant l'écriture** (ni événement, ni alerte, ni log indexé sous le niveau minimum), en plus des règles Dozzle #9-#15.
4. **Logs (D3)** : l'ingestion par relecture toutes les 2 s (20 conteneurs par passe) est l'autre moitié du coût `dockerd`. Reco : cadence réduite et niveaux warn/error seuls en premier ; l'index Elasticsearch alimenté par `journald-tirage-es`, si couvert, ensuite. À mesurer à la bascule avec le reste.
5. **Entrée du cœur** : le cœur du collecteur est une fonction pure `appliquer(état, message)` ; le TS expose `handle(event, data)` (public, utilisé par ses 12 tests) : c'est l'**oracle** de la logique (messages SSE de `ghosts.test.ts` et `collector.test.ts` rejoués dans le TS, tables vidées en JSON, comparées au cœur Rust alimenté par les mêmes états traduits). Les sources neuves (Prometheus, liste) n'ont pas d'oracle TS : tests de spécification.

## État
Mesure faite, conception écrite. **Aucune ligne de collecteur n'est encore portée** : 333 lignes de `collector.ts` + `ghosts` + leurs 12 tests restent à porter avec leur oracle (unité U1 suivante). Décisions qui reviennent à Fred : le nom du label (point 3) ; le choix A/B s'il impose de recréer cAdvisor sur six hôtes.
