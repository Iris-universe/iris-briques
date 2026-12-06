//! Les fonctions exportées du WASM (`flasher.wasm`), même forme que `mx_*` d'iris-maille (qui sont aussi là) :
//! `fl_tampon(quel, n)` → adresse ; `fl_appel()` ; `fl_commencer()` ; `fl_avancer()` (0 = une requête, 1 = fini) ;
//! `fl_repondre(code, nombre)` (les octets de la réponse dans le tampon 1, le texte d'une erreur aussi) ; `fl_sortie(q)`, `fl_sortie_len(q)`.
use crate::io::Tache;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

std::thread_local! {
    static ENTREE: RefCell<[Vec<u8>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) };
    static SORTIE: RefCell<[Vec<u8>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) };
    static TACHE: RefCell<Option<Tache>> = const { RefCell::new(None) };
}

fn poser(r: Result<(String, Vec<u8>), String>) -> u32 {
    SORTIE.with(|s| {
        let mut s = s.borrow_mut();
        match r {
            Ok((j, o)) => { s[0] = j.into_bytes(); s[1] = o; 0 }
            Err(e) => { s[0] = iris_maille::json::Objet::new().texte("erreur", &e).finir().into_bytes(); s[1].clear(); 1 }
        }
    })
}

#[no_mangle]
pub extern "C" fn fl_tampon(quel: u32, n: u32) -> *mut u8 {
    ENTREE.with(|e| { let t = &mut e.borrow_mut()[(quel & 1) as usize]; t.clear(); t.resize(n as usize, 0); t.as_mut_ptr() })
}
#[no_mangle]
pub extern "C" fn fl_appel() -> u32 {
    poser(ENTREE.with(|e| { let e = e.borrow(); crate::abi::appeler(&String::from_utf8_lossy(&e[0]), &e[1]) }))
}
/// 0 = tâche prête (appeler fl_avancer), 1 = refusée (sortie 0 = {erreur})
#[no_mangle]
pub extern "C" fn fl_commencer() -> u32 {
    let t = ENTREE.with(|e| { let e = e.borrow(); crate::abi::commencer(&String::from_utf8_lossy(&e[0]), &e[1]) });
    match t {
        Ok(t) => { TACHE.with(|x| *x.borrow_mut() = Some(t)); poser(Ok(("{}".into(), Vec::new()))) }
        Err(e) => poser(Err(e)),
    }
}
#[no_mangle]
pub extern "C" fn fl_avancer() -> u32 {
    let r = TACHE.with(|x| {
        let mut x = x.borrow_mut();
        match x.as_mut() {
            None => (true, String::from("{\"fini\":true,\"ok\":false,\"erreur\":\"pas de tâche\",\"journal\":[]}"), Vec::new()),
            Some(t) => { let r = crate::abi::avancer(t); if r.0 { *x = None; } r }
        }
    });
    poser(Ok((r.1, r.2)));
    r.0 as u32
}
#[no_mangle]
pub extern "C" fn fl_repondre(code: u32, nombre: f64) {
    let rep = ENTREE.with(|e| crate::abi::reponse(code, &e.borrow()[1], nombre));
    TACHE.with(|x| if let Some(t) = x.borrow_mut().as_mut() { t.repondre(rep) });
}
/// arrêter la tâche en cours (bouton « annuler »)
#[no_mangle]
pub extern "C" fn fl_arreter() { TACHE.with(|x| *x.borrow_mut() = None); }
#[no_mangle]
pub extern "C" fn fl_sortie(quel: u32) -> *const u8 { SORTIE.with(|s| s.borrow()[(quel & 1) as usize].as_ptr()) }
#[no_mangle]
pub extern "C" fn fl_sortie_len(quel: u32) -> u32 { SORTIE.with(|s| s.borrow()[(quel & 1) as usize].len() as u32) }
