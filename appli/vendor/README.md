# Amalgame SQLite 3.54.1 (voie C de D1, docs/plan-de-port.md)

Source : https://www.sqlite.org/2026/sqlite-amalgamation-3540100.zip (publiée le 2026-10-16, soit plus de 7 jours de
quarantaine ; la 3.55.0 du 2026-12-07 est refusée pour cette raison). SHA-256 du zip : 0a9c8e34352dad46006aa82836d5383bff9dc6bc9ce5a60553c05aa30e6ad1f9.
Empreintes des deux fichiers : `SHA256SUMS`, contrôlées par la CI (`sha256sum -c`). Domaine public.
Compilé par `appli/build.rs` avec le compilateur C du système, sans crate (écart au plan : pas de `cc`, donc aucune ligne de plus au Cargo.lock).
