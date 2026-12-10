//! # iris-flash
//!
//! Flasher des cartes, sans dépendance et sans entrée-sortie : le protocole est en Rust, le transport (Web Serial, WebUSB, un
//! port série natif, un banc d'essai) est fourni par l'appelant (voir [`io`]). Le même code tourne dans une page (WASM,
//! fonctions `fl_*` de `wasm.rs`), un programme ou un test.
//!
//! - [`esp`] : ESP32, S2, S3, C3… par le chargeur de la ROM (comme esptool sans stub), vérification MD5 ;
//! - [`pico`] : Raspberry Pi Pico (RP2040) et Pico 2 (RP2350) par PICOBOOT en WebUSB (comme picotool), relecture ;
//! - [`avr`] : Arduino (STK500 d'optiboot, fil série), USBasp (WebUSB), Digispark ATtiny85 (micronucleus, WebUSB) ;
//! - [`plan`] : ESP32, quel fichier va où (Arduino, image complète), où est la NVS, y poser la provision d'iris-maille ;
//! - [`formats`] : Intel HEX, UF2, table des partitions et images ESP, MD5 ;
//! - [`verifier`] : après le flash, demander « qui ? » à la carte (bibliothèque `iris-maille`) : adresse, nom, version, preuve.
#![no_std]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod abi;
pub mod avr;
pub mod esp;
pub mod formats;
pub mod io;
pub mod pico;
pub mod plan;
pub mod verifier;
#[cfg(all(target_arch = "wasm32", feature = "std"))]
pub mod wasm;

// ── le contrat PLC v1 du xerboxion (bus.rs, plc.rs) : seulement avec la feature `plc` → public/wasm/plc/ ; sans elle rien ne change
#[cfg(feature = "plc")]
mod bus;
#[cfg(feature = "plc")]
pub mod plc;
#[cfg(feature = "plc")]
pub use bus::MANIFESTE;
#[cfg(feature = "plc")]
pub(crate) use bus::{evenement, init};
