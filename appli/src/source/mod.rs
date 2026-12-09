//! Sources du collecteur (U1) : ce qui produit les messages `handle(événement, données)` du cœur, sans jamais ouvrir le flux
//! d'événements de Dozzle (décision de Fred, ticket 4213).

pub mod boucle;
pub mod client;
pub mod cycle;
pub mod dozzle;
pub mod logs;
pub mod prometheus;
