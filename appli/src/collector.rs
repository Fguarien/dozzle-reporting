//! Collecteur (port de `src/collector.ts` + `logs/ingest.ts`) — NON COMMENCÉ.
//! NE se branche PAS sur /api/events/stream de Dozzle (décision de Fred, ticket 4213) :
//! métriques depuis Prometheus/cAdvisor (buckets 30 s avg+pic), événements par diff d'état.
//! Voir docs/plan-de-port.md § Unité 1.
