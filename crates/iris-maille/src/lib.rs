//! # iris-maille
//!
//! Le protocole **Maille v1** (le maillage Bluetooth du xerboxion, `docs/protocole/MAILLE-v1.md` de ploxi0n) et ce qu'il faut
//! autour pour mettre une carte dans le maillage : la signer, la provisionner et la vérifier.
//!
//! - [`morceaux`] : §3, couper un paquet en morceaux BLE de 180 octets, recoller ;
//! - [`paquet`] : §4-§5, lire/valider un paquet, l'écrire, la décision de relais d'un nœud (comme `ref/c`) ;
//! - [`signe`] : les genres signés par une clé partagée (HMAC-SHA256), comme « clavier » : adresse, commande, verdict, réponse ;
//! - [`provision`] : ce qu'on écrit dans la carte au moment du flash (clé, nom du nœud, numéro anti-rejeu) ;
//! - [`nvs`] : la partition NVS d'un ESP32, octet pour octet comme `esp_idf_nvs_partition_gen` ;
//! - [`qui`] : vérifier une carte après flash par sa console (« qui <défi> » → adresse, nom, version, preuve HMAC) ;
//! - [`abi`] : une seule porte JSON + octets (c'est elle que la page appelle, `mx_appel`) ;
//! - [`hachage`], [`json`] : SHA-256, HMAC, CRC-32, hex, un petit JSON.
//!
//! Sans dépendance, `no_std` + `alloc` (fonction `std`, par défaut, à couper pour un firmware) : la même bibliothèque pour une page (WASM, voir `wasm.rs` : fonctions `mx_*`), un serveur,
//! ou un firmware Rust. La cryptographie des privés (§7 : ECDH, AES-GCM) n'est pas encore là : un relais n'en a pas besoin.
#![no_std]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod abi;
pub mod hachage;
pub mod json;
pub mod morceaux;
pub mod nvs;
pub mod paquet;
pub mod provision;
pub mod qui;
pub mod signe;
#[cfg(all(target_arch = "wasm32", feature = "std"))]
pub mod wasm;

pub use signe::{Cle, Genre};

// ── le contrat PLC v1 du xerboxion (bus.rs, plc.rs) : seulement avec la feature `plc` → public/wasm/plc/ ; sans elle rien ne change
#[cfg(feature = "plc")]
mod bus;
#[cfg(feature = "plc")]
pub mod plc;
#[cfg(feature = "plc")]
pub use bus::MANIFESTE;
#[cfg(feature = "plc")]
pub(crate) use bus::{evenement, init};
