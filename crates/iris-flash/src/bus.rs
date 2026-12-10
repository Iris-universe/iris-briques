//! `iris-flash` sur le bus du xerboxion (contrat PLC v1, voir plc.rs) : chaque sujet `flasher.<verbe>` fait ce que fait l'export
//! `fl_*` du même nom pour la page (voir abi.rs et wasm.rs), et la réponse part sur le bus.
//!
//! Compilé seulement avec la feature `plc` (→ public/wasm/plc/flasher.wasm, celui que charge l'hôte Rust xerboxion-rt).
//! Sans elle, rien d'ici n'existe : le wasm des pages (public/wasm/flasher.wasm) reste le même, sans import.
//!
//! Les octets voyagent en hexadécimal dans le champ `octets` de la charge, et reviennent pareil.
//!
//! | sujet | charge | export | réponse |
//! |---|---|---|---|
//! | `flasher.analyser` · `.ihex` · `.partitions` · `.nvs_de_la_table` · `.md5` · `.esp_plan` · `.uf2_ecrire` | les champs de la demande (sans `f`) + `octets` | `fl_appel` | `flasher.reponse` `{"f","ok":true,"reponse":…,"octets":"…"}` ou `{"f","ok":false,"erreur"}` |
//! | `flasher.commencer` | `{"tache":"esp"｜"pico"｜"stk500"｜"usbasp"｜"micronucleus"｜"qui", …}` + `octets` | `fl_commencer` | `flasher.etat` `{"ok":true,"tache":true}` ou `{"ok":false,"tache":false,"erreur"}` |
//! | `flasher.avancer` | `{}` | `fl_avancer` | `flasher.pas` : le pas (`{"r":{"t":"ecrire"…},"journal","etape","fait","total"}` ou `{"fini":true,"ok",…}`) + `"octets"` |
//! | `flasher.repondre` | `{"code":0}` fait · `{"code":1,"octets":"…"}` · `{"code":2,"texte":"l'erreur"}` · `{"code":3,"nombre":123}` | `fl_repondre` | rien (comme l'export) : demander le pas suivant par `flasher.avancer` |
//! | `flasher.arreter` | `{}` | `fl_arreter` | `flasher.etat` `{"ok":true,"tache":false}` |
//!
//! Le transport (le fil série, l'USB) reste à celui qui écoute `flasher.pas` : il fait ce que le pas demande, répond, avance.
//! Les fonctions d'iris-maille (adresse, provision…) sont les sujets `maille.*` du ploxion maille.

use crate::abi;
use crate::io::Tache;
use crate::plc;
use core::cell::RefCell;
use iris_maille::hachage;
use iris_maille::json::{self, chaine, Objet, Valeur};
use std::prelude::rust_2021::*;
use std::thread_local;

pub const MANIFESTE: &str = r#"{"id":"flasher","version":"0.1.0","provides":["flasher.reponse","flasher.etat","flasher.pas"],"requires":["flasher.analyser","flasher.ihex","flasher.partitions","flasher.nvs_de_la_table","flasher.md5","flasher.esp_plan","flasher.uf2_ecrire","flasher.commencer","flasher.avancer","flasher.repondre","flasher.arreter"],"children_types":[],"parent_types":[]}"#;

/// Les appels simples de la porte (abi.rs) qui sont à iris-flash.
pub const FONCTIONS: [&str; 7] = ["analyser", "ihex", "partitions", "nvs_de_la_table", "md5", "esp_plan", "uf2_ecrire"];

thread_local! {
    static TACHE: RefCell<Option<Tache>> = const { RefCell::new(None) };
}

pub(crate) fn init() {
    plc::noter("flasher : prêt");
}

/// La charge du bus → la demande de la porte (`{"f": f, …}`) et ses octets.
pub fn demande(f: &str, v: &Valeur) -> (String, Vec<u8>) {
    let mut d = Objet::new().texte("f", f);
    if let Valeur::Objet(champs) = v {
        for (k, x, _, _) in champs {
            if k != "f" && k != "octets" && k != "tache" {
                let c = chaine(k);
                d = d.brut(&c[1..c.len() - 1], &json::ecrire(x));
            }
        }
    }
    (d.finir(), octets(v))
}

fn octets(v: &Valeur) -> Vec<u8> {
    v.champ("octets").and_then(|x| x.texte()).and_then(hachage::dehex).unwrap_or_default()
}

/// La réponse de la porte → la charge émise.
pub fn reponse(f: &str, r: abi::Sortie) -> String {
    match r {
        Ok((j, o)) => Objet::new().texte("f", f).brut("ok", "true").brut("reponse", &j).texte("octets", &hachage::hex(&o)).finir(),
        Err(e) => Objet::new().texte("f", f).brut("ok", "false").texte("erreur", &e).finir(),
    }
}

/// Un pas (`abi::avancer`) → la charge émise : le JSON du pas, avec ses octets en plus.
pub fn pas(j: &str, o: &[u8]) -> String {
    let mut s = String::from(&j[..j.len() - 1]);
    s.push_str(if j.len() > 2 { "," } else { "" });
    s.push_str("\"octets\":\"");
    s.push_str(&hachage::hex(o));
    s.push_str("\"}");
    s
}

pub(crate) fn evenement(sujet: &str, charge: &str) {
    let Some(verbe) = sujet.strip_prefix("flasher.") else { return };
    let v = json::lire(charge).unwrap_or(Valeur::Nul);
    match verbe {
        "commencer" => {
            let (d, o) = demande(v.champ("tache").and_then(|x| x.texte()).unwrap_or(""), &v);
            let etat = match abi::commencer(&d, &o) {
                Ok(t) => {
                    TACHE.with(|x| *x.borrow_mut() = Some(t));
                    Objet::new().brut("ok", "true").brut("tache", "true").finir()
                }
                // une tâche refusée ne touche pas à celle qui est en cours, comme fl_commencer
                Err(e) => Objet::new().brut("ok", "false").brut("tache", if TACHE.with(|x| x.borrow().is_some()) { "true" } else { "false" }).texte("erreur", &e).finir(),
            };
            plc::emettre("flasher.etat", &etat);
        }
        "avancer" => {
            let (j, o) = TACHE.with(|x| {
                let mut x = x.borrow_mut();
                match x.as_mut() {
                    None => (String::from("{\"fini\":true,\"ok\":false,\"erreur\":\"pas de tâche\",\"journal\":[]}"), Vec::new()),
                    Some(t) => {
                        let r = abi::avancer(t);
                        if r.0 { *x = None; }
                        (r.1, r.2)
                    }
                }
            });
            plc::emettre("flasher.pas", &pas(&j, &o));
        }
        "repondre" => {
            let code = v.champ("code").and_then(|x| x.entier()).unwrap_or(0) as u32;
            let o = if code == 2 { v.champ("texte").and_then(|x| x.texte()).unwrap_or("").as_bytes().to_vec() } else { octets(&v) };
            let nombre = v.champ("nombre").and_then(|x| x.nombre()).unwrap_or(0.0);
            let rep = abi::reponse(code, &o, nombre);
            TACHE.with(|x| if let Some(t) = x.borrow_mut().as_mut() { t.repondre(rep) });
        }
        "arreter" => {
            TACHE.with(|x| *x.borrow_mut() = None);
            plc::emettre("flasher.etat", &Objet::new().brut("ok", "true").brut("tache", "false").finir());
        }
        f if FONCTIONS.contains(&f) => {
            let (d, o) = demande(f, &v);
            plc::emettre("flasher.reponse", &reponse(f, abi::appeler(&d, &o)));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{format, vec};

    fn dire(verbe: &str, charge: &str) -> Vec<(String, String)> {
        plc::emis();
        evenement(&format!("flasher.{verbe}"), charge);
        plc::emis()
    }
    /// Un appel simple : ce que le bus répond, comparé à la porte des pages appelée avec la même demande.
    fn appel(f: &str, charge: &str, demande_page: &str, o: &[u8]) -> Valeur {
        let e = dire(f, charge);
        assert_eq!(e.len(), 1, "une réponse à {f}");
        assert_eq!(e[0].0, "flasher.reponse");
        assert_eq!(e[0].1, reponse(f, abi::appeler(demande_page, o)), "{f} : le bus et la porte disent la même chose");
        json::lire(&e[0].1).expect("réponse JSON")
    }
    fn ok(v: &Valeur) -> bool { matches!(v.champ("ok"), Some(Valeur::Bool(true))) }
    fn hex(o: &[u8]) -> String { hachage::hex(o) }
    fn un(e: Vec<(String, String)>, sujet: &str) -> Valeur {
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].0, sujet);
        json::lire(&e[0].1).expect("réponse JSON")
    }

    #[test]
    fn le_manifeste_est_du_json_et_dit_tout() {
        let m = json::lire(MANIFESTE).expect("manifeste JSON");
        assert_eq!(m.champ("id").and_then(|x| x.texte()), Some("flasher"));
        let recus: Vec<String> = m.champ("requires").and_then(|x| x.liste()).unwrap().iter().map(|s| s.texte().unwrap().to_string()).collect();
        let mut attendus: Vec<String> = FONCTIONS.iter().map(|f| format!("flasher.{f}")).collect();
        attendus.extend(["commencer", "avancer", "repondre", "arreter"].map(|v| format!("flasher.{v}")));
        assert_eq!(recus, attendus);
        for s in m.champ("provides").and_then(|x| x.liste()).unwrap() {
            assert!(!recus.contains(&s.texte().unwrap().to_string()), "il ne s'écoute pas lui-même");
        }
        // chaque fonction annoncée est à iris-flash (pas renvoyée à iris-maille, qui dirait « fonction inconnue »)
        for f in FONCTIONS {
            let e = abi::appeler(&format!(r#"{{"f":"{f}"}}"#), &[]).err().unwrap_or_default();
            assert!(!e.contains("fonction inconnue"), "{f}");
        }
    }

    #[test]
    fn analyser() {
        let mut app = vec![0x11u8; 64];
        app[0] = 0xE9;
        let v = appel("analyser", &format!(r#"{{"octets":"{}"}}"#, hex(&app)), r#"{"f":"analyser"}"#, &app);
        assert!(ok(&v));
        assert!(v.champ("reponse").and_then(|r| r.champ("genre")).and_then(|x| x.texte()).is_some());
    }

    #[test]
    fn ihex() {
        let h = b":0400000001020304F2\n:00000001FF\n";
        let v = appel("ihex", &format!(r#"{{"octets":"{}"}}"#, hex(h)), r#"{"f":"ihex"}"#, h);
        assert!(ok(&v));
        assert_eq!(v.champ("octets").and_then(|x| x.texte()), Some("01020304"));
        assert!(!ok(&appel("ihex", r#"{"octets":"3a7a7a"}"#, r#"{"f":"ihex"}"#, b":zz")));
    }

    #[test]
    fn partitions_et_nvs_de_la_table() {
        // une entrée de table de partitions ESP : AA 50, genre 1 (données), sous-genre 2 (nvs), début 0x9000, taille 0x5000, nom
        let mut t = vec![0xAA, 0x50, 1, 2, 0x00, 0x90, 0, 0, 0x00, 0x50, 0, 0];
        t.extend_from_slice(b"nvs\0\0\0\0\0\0\0\0\0\0\0\0\0");
        t.extend_from_slice(&[0, 0, 0, 0]);
        t.resize(0xC00, 0xFF);
        let c = format!(r#"{{"octets":"{}"}}"#, hex(&t));
        let v = appel("partitions", &c, r#"{"f":"partitions"}"#, &t);
        assert!(ok(&v));
        let l = v.champ("reponse").and_then(|x| x.liste()).unwrap();
        assert_eq!(l[0].champ("nom").and_then(|x| x.texte()), Some("nvs"));
        let v = appel("nvs_de_la_table", &c, r#"{"f":"nvs_de_la_table"}"#, &t);
        assert_eq!(json::ecrire(v.champ("reponse").unwrap()), r#"{"debut":36864,"taille":20480}"#);
        assert!(!ok(&appel("nvs_de_la_table", "{}", r#"{"f":"nvs_de_la_table"}"#, &[])));
    }

    #[test]
    fn md5() {
        let v = appel("md5", r#"{"octets":"616263"}"#, r#"{"f":"md5"}"#, b"abc");
        assert_eq!(v.champ("reponse").and_then(|r| r.champ("hex")).and_then(|x| x.texte()), Some("900150983cd24fb0d6963f7d28e17f72"));
    }

    #[test]
    fn esp_plan() {
        let mut app = vec![0x11u8; 5000];
        app[0] = 0xE9;
        let champs = r#""fichiers":[{"nom":"a.ino.bin","longueur":5000}],"provision":{"cle":"4242424242424242424242424242424242424242424242424242424242424242","nom":"Clavier-salon","maintenant":5}"#;
        let v = appel("esp_plan", &format!(r#"{{{champs},"octets":"{}"}}"#, hex(&app)), &format!(r#"{{"f":"esp_plan",{champs}}}"#), &app);
        assert!(ok(&v));
        assert_eq!(v.champ("reponse").and_then(|r| r.champ("adresse")).and_then(|x| x.texte()), Some("0b17aa1826f6fa82"));
        assert_eq!(v.champ("octets").and_then(|x| x.texte()).unwrap().len(), 2 * (5000 + 0x5000));
    }

    #[test]
    fn uf2_ecrire() {
        let v = appel("uf2_ecrire", r#"{"adresse":268435456,"octets":"01020304"}"#, r#"{"f":"uf2_ecrire","adresse":268435456}"#, &[1, 2, 3, 4]);
        assert!(ok(&v));
        assert_eq!(v.champ("octets").and_then(|x| x.texte()).unwrap().len(), 2 * 512);
    }

    #[test]
    fn commencer_avancer_repondre() {
        // la tâche « qui » sans carte, pas à pas par le bus, et la même par la porte des pages : mêmes pas, même fin
        let page = r#"{"f":"qui","defi":"0011223344556677","redemarrer":false,"delai":300}"#;
        let mut t = abi::commencer(page, &[]).unwrap();
        let v = un(dire("commencer", r#"{"tache":"qui","defi":"0011223344556677","redemarrer":false,"delai":300}"#), "flasher.etat");
        assert!(ok(&v) && matches!(v.champ("tache"), Some(Valeur::Bool(true))));
        let (mut heure, mut vus) = (0u64, Vec::new());
        loop {
            let (fini, j, o) = abi::avancer(&mut t);
            let e = dire("avancer", "{}");
            assert_eq!(e.len(), 1);
            assert_eq!(e[0], ("flasher.pas".to_string(), pas(&j, &o)));
            let v = json::lire(&e[0].1).expect("un pas est du JSON");
            assert_eq!(v.champ("octets").and_then(|x| x.texte()), Some(hex(&o).as_str()));
            if fini {
                assert!(matches!(v.champ("fini"), Some(Valeur::Bool(true))));
                assert!(e[0].1.contains("ne répond pas"), "{}", e[0].1);
                break;
            }
            let r = v.champ("r").unwrap().champ("t").unwrap().texte().unwrap().to_string();
            vus.push(r.clone());
            let (charge, rep) = match r.as_str() {
                "heure" => { heure += 50; (format!(r#"{{"code":3,"nombre":{heure}}}"#), abi::reponse(3, &[], heure as f64)) }
                "lire" => { heure += 100; (String::from(r#"{"code":1,"octets":""}"#), abi::reponse(1, &[], 0.0)) }
                _ => (String::from(r#"{"code":0}"#), abi::reponse(0, &[], 0.0)),
            };
            t.repondre(rep);
            assert!(dire("repondre", &charge).is_empty(), "repondre ne dit rien, comme l'export");
        }
        assert_eq!(vus[0], "debit");
        assert!(vus.contains(&"ecrire".to_string()));
        // la tâche finie est rangée : avancer encore dit « pas de tâche », comme fl_avancer
        let v = un(dire("avancer", ""), "flasher.pas");
        assert_eq!(v.champ("erreur").and_then(|x| x.texte()), Some("pas de tâche"));
        // une erreur du transport (code 2) finit la tâche avec ce texte
        dire("commencer", r#"{"tache":"qui","defi":"0011223344556677","redemarrer":false}"#);
        dire("avancer", "{}");
        dire("repondre", r#"{"code":2,"texte":"port fermé"}"#);
        let v = un(dire("avancer", "{}"), "flasher.pas");
        assert!(matches!(v.champ("fini"), Some(Valeur::Bool(true))), "{}", json::ecrire(&v));
        assert!(v.champ("erreur").and_then(|x| x.texte()).unwrap().contains("port fermé"));
    }

    #[test]
    fn commencer_refuse_et_arreter() {
        let v = un(dire("commencer", r#"{"tache":"pico","pid":1234}"#), "flasher.etat");
        assert!(!ok(&v) && matches!(v.champ("tache"), Some(Valeur::Bool(false))));
        assert_eq!(v.champ("erreur").and_then(|x| x.texte()), abi::commencer(r#"{"f":"pico","pid":1234}"#, &[]).err().as_deref());
        assert!(!ok(&un(dire("commencer", "{}"), "flasher.etat")));
        dire("commencer", r#"{"tache":"qui","defi":"0011223344556677"}"#);
        // refusée pendant qu'une autre tourne : celle-ci reste
        let v = un(dire("commencer", r#"{"tache":"rien"}"#), "flasher.etat");
        assert!(!ok(&v) && matches!(v.champ("tache"), Some(Valeur::Bool(true))));
        let v = un(dire("arreter", "{}"), "flasher.etat");
        assert!(ok(&v) && matches!(v.champ("tache"), Some(Valeur::Bool(false))));
        assert_eq!(un(dire("avancer", "{}"), "flasher.pas").champ("erreur").and_then(|x| x.texte()), Some("pas de tâche"));
    }

    #[test]
    fn charges_fausses_et_sujets_inconnus() {
        for f in FONCTIONS {
            for c in ["", "{}", "pas du json", "[]", r#"{"octets":"zz","f":"md5","tache":3}"#] {
                let e = dire(f, c);
                assert_eq!(e.len(), 1);
                assert_eq!(json::lire(&e[0].1).unwrap().champ("f").and_then(|x| x.texte()), Some(f));
            }
        }
        for c in ["", "pas du json", "[]", r#"{"code":"x","nombre":"y","octets":3}"#] {
            dire("commencer", c);
            dire("repondre", c);
            dire("avancer", c);
            dire("arreter", c);
        }
        // les fonctions d'iris-maille ne sont pas des sujets du flasher
        assert!(dire("adresse", "{}").is_empty());
        assert!(dire("inconnu", "{}").is_empty());
        assert!(dire("pas", "{}").is_empty());
        plc::emis();
        evenement("autre.sujet", "{}");
        assert!(plc::emis().is_empty());
    }
}
