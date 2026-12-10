//! `iris-maille` sur le bus du xerboxion (contrat PLC v1, voir plc.rs) : chaque sujet `maille.<fonction>` est une demande à la
//! porte des pages (`mx_appel`, voir abi.rs : `{"f": "<fonction>", …}` + des octets), et la réponse part sur le bus.
//!
//! Compilé seulement avec la feature `plc` (→ public/wasm/plc/maille.wasm, celui que charge l'hôte Rust xerboxion-rt).
//! Sans elle, rien d'ici n'existe : le wasm des pages (public/wasm/maille.wasm) reste le même, sans import.
//!
//! La charge = les champs de la demande (sans `f` : c'est le sujet) ; les octets, s'il en faut, en hexadécimal dans `octets`.
//! Exemple : `maille.adresse` `{"cle":"42…42"}` → `maille.etat` `{"f":"adresse","ok":true,"reponse":{"adresse":"0b17…"},"octets":""}`.
//! Une demande refusée : `{"f":"…","ok":false,"erreur":"…"}`. `reponse` est, à l'octet près, le JSON que la page lit en sortie 0 ;
//! `octets` (hexadécimal) la sortie 1.
//!
//! Plusieurs fonctions prennent la clé du boxion (`cle`) : ces sujets ne doivent circuler que sur un bus local.

use crate::json::{self, chaine, Objet, Valeur};
use crate::{hachage, plc};
use std::prelude::rust_2021::*;

pub const MANIFESTE: &str = r#"{"id":"maille","version":"0.1.0","provides":["maille.etat"],"requires":["maille.adresse","maille.commande","maille.lire_reponse","maille.paquet","maille.relayer","maille.decouper","maille.recoller","maille.provision","maille.nvs","maille.qui_question","maille.qui_verifier","maille.nom_ok","maille.hmac","maille.sha256"],"children_types":[],"parent_types":[]}"#;

/// Les fonctions de la porte (abi.rs), une par sujet.
pub const FONCTIONS: [&str; 14] = ["adresse", "commande", "lire_reponse", "paquet", "relayer", "decouper", "recoller", "provision", "nvs", "qui_question", "qui_verifier", "nom_ok", "hmac", "sha256"];

pub(crate) fn init() {
    plc::noter("maille : prêt");
}

/// La charge du bus → la demande de la porte (`{"f": f, …}`) et ses octets. Commun avec iris-flash.
pub fn demande(f: &str, charge: &str) -> (String, Vec<u8>) {
    let v = json::lire(charge).unwrap_or(Valeur::Nul);
    let mut d = Objet::new().texte("f", f);
    if let Valeur::Objet(champs) = &v {
        for (k, x, _, _) in champs {
            if k != "f" && k != "octets" {
                d = d.brut(&chaine(k)[1..chaine(k).len() - 1], &json::ecrire(x));
            }
        }
    }
    let octets = v.champ("octets").and_then(|x| x.texte()).and_then(hachage::dehex).unwrap_or_default();
    (d.finir(), octets)
}

/// La réponse de la porte → la charge émise. Commun avec iris-flash.
pub fn reponse(f: &str, r: crate::abi::Sortie) -> String {
    match r {
        Ok((j, o)) => Objet::new().texte("f", f).brut("ok", "true").brut("reponse", &j).texte("octets", &hachage::hex(&o)).finir(),
        Err(e) => Objet::new().texte("f", f).brut("ok", "false").texte("erreur", &e).finir(),
    }
}

pub(crate) fn evenement(sujet: &str, charge: &str) {
    let Some(f) = sujet.strip_prefix("maille.") else { return };
    if !FONCTIONS.contains(&f) {
        return;
    }
    let (d, o) = demande(f, charge);
    plc::emettre("maille.etat", &reponse(f, crate::abi::appeler(&d, &o)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{format, vec};

    const K: &str = "4242424242424242424242424242424242424242424242424242424242424242";

    /// Ce que le bus répond à `maille.<f>`, comparé à la porte des pages appelée avec la même demande.
    fn dire(f: &str, charge: &str, demande_page: &str, octets: &[u8]) -> Valeur {
        plc::emis();
        evenement(&format!("maille.{f}"), charge);
        let e = plc::emis();
        assert_eq!(e.len(), 1, "une réponse à {f}");
        assert_eq!(e[0].0, "maille.etat");
        assert_eq!(e[0].1, reponse(f, crate::abi::appeler(demande_page, octets)), "{f} : le bus et la porte disent la même chose");
        let v = json::lire(&e[0].1).expect("réponse JSON");
        assert_eq!(v.champ("f").and_then(|x| x.texte()), Some(f));
        v
    }
    fn ok(v: &Valeur) -> bool { matches!(v.champ("ok"), Some(Valeur::Bool(true))) }
    fn champ<'a>(v: &'a Valeur, k: &str) -> &'a str { v.champ("reponse").and_then(|r| r.champ(k)).and_then(|x| x.texte()).unwrap_or("") }

    #[test]
    fn le_manifeste_est_du_json_et_dit_tout() {
        let m = json::lire(MANIFESTE).expect("manifeste JSON");
        assert_eq!(m.champ("id").and_then(|x| x.texte()), Some("maille"));
        let recus: Vec<String> = m.champ("requires").and_then(|x| x.liste()).unwrap().iter().map(|s| s.texte().unwrap().to_string()).collect();
        assert_eq!(recus, FONCTIONS.map(|f| format!("maille.{f}")));
        // chaque fonction annoncée existe dans la porte
        for f in FONCTIONS {
            let e = crate::abi::appeler(&format!(r#"{{"f":"{f}"}}"#), &[]).err().unwrap_or_default();
            assert!(!e.contains("fonction inconnue"), "{f}");
        }
    }

    #[test]
    fn adresse() {
        let v = dire("adresse", &format!(r#"{{"cle":"{K}"}}"#), &format!(r#"{{"f":"adresse","cle":"{K}"}}"#), &[]);
        assert!(ok(&v));
        assert_eq!(champ(&v, "adresse"), "0b17aa1826f6fa82");
    }

    #[test]
    fn commande_et_lire_reponse() {
        let c = format!(r#"{{"cle":"{K}","o":"0b17aa1826f6fa82","i":"abc","q":7,"t":1796347775,"x":"salut"}}"#);
        let v = dire("commande", &c, &format!(r#"{{"f":"commande",{}"#, &c[1..]), &[]);
        assert!(ok(&v));
        let paquet = champ(&v, "texte").to_string();
        assert!(!paquet.is_empty());
        // une commande n'est pas une réponse de l'appareil : refusée, par le bus comme par la porte
        let c = Objet::new().texte("cle", K).texte("texte", &paquet).finir();
        let v = dire("lire_reponse", &c, &format!(r#"{{"f":"lire_reponse",{}"#, &c[1..]), &[]);
        assert!(!ok(&v));
        assert!(v.champ("erreur").and_then(|x| x.texte()).unwrap().contains("pas une réponse"));
    }

    #[test]
    fn paquet_et_relayer() {
        let texte = r##"{"m":1,"i":"5ac5082e82b789ce","o":"fc9272eb3ee6d5e2","n":"xerion-1","h":255,"t":1790000000000,"k":"pub","s":"#","d":{"x":"bonjour le maillage"}}"##;
        let c = Objet::new().texte("texte", texte).finir();
        let v = dire("paquet", &c, &format!(r#"{{"f":"paquet",{}"#, &c[1..]), &[]);
        assert!(ok(&v));
        assert_eq!(champ(&v, "i"), "5ac5082e82b789ce");
        let v = dire("relayer", &c, &format!(r#"{{"f":"relayer",{}"#, &c[1..]), &[]);
        assert!(ok(&v) && champ(&v, "texte").contains("\"h\":254"), "un saut de moins");
        assert!(!ok(&dire("paquet", r#"{"texte":"pas un paquet"}"#, r#"{"f":"paquet","texte":"pas un paquet"}"#, &[])));
    }

    #[test]
    fn decouper_et_recoller() {
        let o = vec![b'x'; 400];
        let v = dire("decouper", &format!(r#"{{"id":7,"octets":"{}"}}"#, hachage::hex(&o)), r#"{"f":"decouper","id":7}"#, &o);
        assert!(ok(&v));
        assert_eq!(json::ecrire(v.champ("reponse").unwrap()), r#"{"longueurs":[180,180,64]}"#);
        let morceaux = hachage::dehex(v.champ("octets").unwrap().texte().unwrap()).unwrap();
        assert_eq!(morceaux.len(), 424);
        // recoller : le recolleur est par fil, le bus et la porte en ont donc chacun un ici ; on rend les trois morceaux au bus
        let mut fini = String::new();
        let mut p = 0;
        for l in [180usize, 180, 64] {
            plc::emis();
            evenement("maille.recoller", &format!(r#"{{"voisin":1,"maintenant":1000,"octets":"{}"}}"#, hachage::hex(&morceaux[p..p + l])));
            fini = plc::emis().pop().unwrap().1;
            p += l;
        }
        let v = json::lire(&fini).unwrap();
        assert!(ok(&v) && matches!(v.champ("reponse").and_then(|r| r.champ("fini")), Some(Valeur::Bool(true))), "{fini}");
        assert_eq!(champ(&v, "texte"), "x".repeat(400));
    }

    #[test]
    fn provision_et_nvs() {
        let c = format!(r#"{{"cle":"{K}","nom":"Clavier-salon","maintenant":1796347775582,"taille":20480,"autres":[["baud","u32",115200]]}}"#);
        let v = dire("provision", &c, &format!(r#"{{"f":"provision",{}"#, &c[1..]), &[]);
        assert!(ok(&v));
        assert_eq!(champ(&v, "adresse"), "0b17aa1826f6fa82");
        assert_eq!(v.champ("octets").unwrap().texte().unwrap().len(), 2 * 20480);
        assert!(!ok(&dire("provision", r#"{"nom":"a b","maintenant":1,"taille":20480}"#, r#"{"f":"provision","nom":"a b","maintenant":1,"taille":20480}"#, &[])));
        let c = r#"{"taille":12288,"entrees":[["reglages","debit","u32",115200],["reglages","nom","texte","salon"]]}"#;
        let v = dire("nvs", c, &format!(r#"{{"f":"nvs",{}"#, &c[1..]), &[]);
        assert!(ok(&v));
        assert_eq!(v.champ("octets").unwrap().texte().unwrap().len(), 2 * 12288);
    }

    #[test]
    fn qui_question_et_qui_verifier() {
        let v = dire("qui_question", r#"{"defi":"0011223344556677"}"#, r#"{"f":"qui_question","defi":"0011223344556677"}"#, &[]);
        assert!(ok(&v));
        assert!(champ(&v, "ligne").contains("0011223344556677"));
        // une console sans ligne « qui1 » : refusé pareil
        let c = r#"{"sortie":"boot…\n","defi":"0011223344556677"}"#;
        let v = dire("qui_verifier", c, &format!(r#"{{"f":"qui_verifier",{}"#, &c[1..]), &[]);
        assert!(!ok(&v));
    }

    #[test]
    fn nom_ok_hmac_sha256() {
        let v = dire("nom_ok", r#"{"nom":"Clavier-salon"}"#, r#"{"f":"nom_ok","nom":"Clavier-salon"}"#, &[]);
        assert_eq!(json::ecrire(v.champ("reponse").unwrap()), r#"{"ok":true}"#);
        let v = dire("nom_ok", r#"{"nom":"a b"}"#, r#"{"f":"nom_ok","nom":"a b"}"#, &[]);
        assert_eq!(json::ecrire(v.champ("reponse").unwrap()), r#"{"ok":false}"#);
        let v = dire("hmac", r#"{"cle":"0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b","message":"Hi There"}"#, r#"{"f":"hmac","cle":"0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b","message":"Hi There"}"#, &[]);
        assert_eq!(champ(&v, "hex"), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");   // RFC 4231, cas 1
        let v = dire("sha256", r#"{"octets":"616263"}"#, r#"{"f":"sha256"}"#, b"abc");
        assert_eq!(champ(&v, "hex"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn charges_fausses_et_sujets_inconnus() {
        for f in FONCTIONS {
            for c in ["", "{}", "pas du json", "[]", r#"{"cle":3,"octets":"zz","f":"sha256"}"#] {
                plc::emis();
                evenement(&format!("maille.{f}"), c);
                let e = plc::emis();
                assert_eq!(e.len(), 1);
                // un « f » glissé dans la charge ne change pas de fonction
                assert_eq!(json::lire(&e[0].1).unwrap().champ("f").and_then(|x| x.texte()), Some(f));
            }
        }
        plc::emis();
        evenement("maille.inconnue", "{}");
        evenement("maille.etat", "{}");
        evenement("autre.sujet", "{}");
        assert!(plc::emis().is_empty());
    }
}
