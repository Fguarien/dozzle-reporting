//! Sources du collecteur (U1) : ce qui produit les messages `handle(événement, données)` du cœur, sans jamais ouvrir le flux
//! d'événements de Dozzle (décision de Fred, ticket 4213).

pub mod client;
pub mod dozzle;
pub mod prometheus;
