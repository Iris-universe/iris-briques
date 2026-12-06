//! Les fonctions exportées du WASM (`maille.wasm`). Sans wasm-bindgen : la page écrit sa demande dans deux tampons,
//! appelle `mx_appel`, puis lit les deux tampons de sortie.
//!
//! ```js
//! const ecrire = (quel, u8) => { const p = x.mx_tampon(quel, u8.length); new Uint8Array(x.memory.buffer, p, u8.length).set(u8); };
//! ecrire(0, new TextEncoder().encode(JSON.stringify({ f: 'adresse', cle })));  ecrire(1, new Uint8Array(0));
//! const ok = x.mx_appel() === 0;
//! const lire = q => new Uint8Array(x.memory.buffer, x.mx_sortie(q), x.mx_sortie_len(q)).slice();
//! const reponse = JSON.parse(new TextDecoder().decode(lire(0)));   // ou { erreur } si !ok ; lire(1) = les octets
//! ```
use alloc::vec::Vec;
use core::cell::RefCell;

std::thread_local! {
    static ENTREE: RefCell<[Vec<u8>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) };
    static SORTIE: RefCell<[Vec<u8>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) };
}

/// Prépare le tampon d'entrée `quel` (0 = la demande JSON, 1 = les octets) de `n` octets ; rend son adresse.
#[no_mangle]
pub extern "C" fn mx_tampon(quel: u32, n: u32) -> *mut u8 {
    ENTREE.with(|e| { let t = &mut e.borrow_mut()[(quel & 1) as usize]; t.clear(); t.resize(n as usize, 0); t.as_mut_ptr() })
}

/// 0 = bon, 1 = erreur (la sortie 0 est alors `{"erreur": "…"}`).
#[no_mangle]
pub extern "C" fn mx_appel() -> u32 {
    let r = ENTREE.with(|e| { let e = e.borrow(); crate::abi::appeler(&alloc::string::String::from_utf8_lossy(&e[0]), &e[1]) });
    poser(r)
}

pub fn poser(r: crate::abi::Sortie) -> u32 {
    SORTIE.with(|s| {
        let mut s = s.borrow_mut();
        match r {
            Ok((j, o)) => { s[0] = j.into_bytes(); s[1] = o; 0 }
            Err(e) => { s[0] = crate::json::Objet::new().texte("erreur", &e).finir().into_bytes(); s[1].clear(); 1 }
        }
    })
}

#[no_mangle]
pub extern "C" fn mx_sortie(quel: u32) -> *const u8 { SORTIE.with(|s| s.borrow()[(quel & 1) as usize].as_ptr()) }
#[no_mangle]
pub extern "C" fn mx_sortie_len(quel: u32) -> u32 { SORTIE.with(|s| s.borrow()[(quel & 1) as usize].len() as u32) }
