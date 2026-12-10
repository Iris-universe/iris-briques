//! Le contrat PLC v1 du xerboxion, sans dépendance.
//!
//! Mêmes noms et mêmes formes que `xerboxion-rt` (crates/xerboxion-plc, ploxions/sdk) : un ploxion exporte
//! `alloc`, `plc_manifest`, `plc_init`, `plc_health`, `plc_on_event`, `plc_goodbye` et n'importe que
//! `xerboxion.plc_emit` et `xerboxion.plc_log`. Le même `.wasm` se charge donc dans une page du labo
//! (le petit hôte JS de la page) et dans l'hôte Rust du xerboxion (le bus).
//!
//! Ce fichier ne change pas d'un ploxion à l'autre. Le ploxion écrit dans `lib.rs` :
//! `MANIFESTE` (son manifeste JSON), `init()` et `evenement(sujet, charge)`.
//!
//! Différence voulue avec le SDK d'origine : les zones données à l'hôte par `alloc` sont rendues à la fin de
//! chaque `plc_on_event` (une page reste ouverte des heures, elle ne doit pas grossir à chaque événement).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::prelude::rust_2021::*;
use std::thread_local;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "xerboxion")]
extern "C" {
    fn plc_emit(sujet: i32, sujet_n: i32, charge: i32, charge_n: i32);
    fn plc_log(texte: i32, n: i32);
}

static PRET: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Les zones prêtées à l'hôte par `alloc`, à rendre après l'appel.
    static PRETEES: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    /// Hors WASM (les tests) : ce que le ploxion a émis, dans l'ordre.
    #[cfg(not(target_arch = "wasm32"))]
    static EMIS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// Envoie `charge` (du JSON) sur le sujet `sujet` du bus.
pub fn emettre(sujet: &str, charge: &str) {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        plc_emit(sujet.as_ptr() as i32, sujet.len() as i32, charge.as_ptr() as i32, charge.len() as i32);
    }
    #[cfg(not(target_arch = "wasm32"))]
    EMIS.with(|e| e.borrow_mut().push((sujet.to_string(), charge.to_string())));
}

/// Écrit une ligne dans le journal de l'hôte.
pub fn noter(ligne: &str) {
    #[cfg(target_arch = "wasm32")]
    unsafe {
        plc_log(ligne.as_ptr() as i32, ligne.len() as i32);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = ligne;
}

/// Hors WASM (les tests) : prend ce qui a été émis depuis le dernier appel.
#[cfg(not(target_arch = "wasm32"))]
pub fn emis() -> Vec<(String, String)> {
    EMIS.with(|e| e.borrow_mut().drain(..).collect())
}

/// `alloc(len) -> ptr` : l'hôte demande `len` octets pour y copier un sujet ou une charge.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let mut zone = Vec::<u8>::with_capacity(len as usize);
    let p = zone.as_mut_ptr();
    let cap = zone.capacity();
    std::mem::forget(zone);
    PRETEES.with(|l| l.borrow_mut().push((p as usize, cap)));
    p as i32
}

fn rendre() {
    PRETEES.with(|l| {
        for (p, cap) in l.borrow_mut().drain(..) {
            unsafe { drop(Vec::from_raw_parts(p as *mut u8, 0, cap)) };
        }
    });
}

unsafe fn lire(p: i32, n: i32) -> String {
    if p == 0 || n <= 0 {
        return String::new();
    }
    String::from_utf8_lossy(std::slice::from_raw_parts(p as usize as *const u8, n as usize)).into_owned()
}

/// `plc_manifest() -> i64` : le manifeste JSON, `(ptr << 32) | len`.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn plc_manifest() -> i64 {
    let m: &'static str = crate::MANIFESTE;
    (((m.as_ptr() as usize as u64) << 32) | (m.len() as u64)) as i64
}

/// `plc_init()` : une fois, après la lecture du manifeste.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn plc_init() {
    crate::init();
    PRET.store(true, Ordering::Relaxed);
}

/// `plc_health() -> i32` : 0 = tout va bien.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn plc_health() -> i32 {
    if PRET.load(Ordering::Relaxed) { 0 } else { 1 }
}

/// `plc_on_event(sujet, charge)` : un événement du bus que le manifeste a demandé (`requires`).
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn plc_on_event(sujet: i32, sujet_n: i32, charge: i32, charge_n: i32) {
    let (s, c) = unsafe { (lire(sujet, sujet_n), lire(charge, charge_n)) };
    rendre();
    crate::evenement(&s, &c);
}

/// `plc_goodbye()` : arrêt propre, plus rien n'écoute.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn plc_goodbye() {
    PRET.store(false, Ordering::Relaxed);
    rendre();
}
