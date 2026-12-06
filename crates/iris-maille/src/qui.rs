//! « qui ? » : vérifier une carte après un flash, par son fil série (console à 115200 bauds), sans jamais faire sortir la clé.
//!
//! On envoie `qui <défi>\n` (défi = 16 hex au hasard). L'appareil répond une ligne :
//! `qui1 <adresse> <nom> <version> <preuve>` avec `preuve = HMAC(clé, "qui1|" + défi + "|" + adresse + "|" + nom + "|" + version)`.
//! - l'adresse dit quel genre/clé il porte (elle doit être celle qu'on attend) ;
//! - la preuve dit qu'il a VRAIMENT la clé (et pas seulement l'adresse recopiée) ;
//! - le nom et la version disent ce qu'on a flashé et provisionné.
//! Un appareil sans clé répond `qui1 - <nom> <version> -`.

use crate::signe::{Cle, Genre};
use alloc::format;
use alloc::string::{String, ToString};

/// Un nom de nœud valable : 1 à 24 caractères parmi lettres ASCII, chiffres, `-` et `_` (c'est aussi son nom Bluetooth).
pub fn nom_ok(n: &str) -> bool { (1..=24).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') }

pub fn question(defi: &str) -> String { format!("qui {defi}\n") }

pub fn message(defi: &str, adresse: &str, nom: &str, version: &str) -> String { format!("qui1|{defi}|{adresse}|{nom}|{version}") }

/// Côté appareil : la ligne à répondre.
pub fn ligne(cle: Option<&Cle>, genre: &Genre, defi: &str, nom: &str, version: &str) -> String {
    match cle {
        Some(c) => {
            let a = genre.adresse(c);
            let p = c.signer(&message(defi, &a, nom, version));
            format!("qui1 {a} {nom} {version} {p}")
        }
        None => format!("qui1 - {nom} {version} -"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fiche {
    pub adresse: Option<String>,
    pub nom: String,
    pub version: String,
    /// l'adresse est celle de la clé attendue
    pub adresse_ok: bool,
    /// la preuve est juste : l'appareil a la clé
    pub preuve_ok: bool,
}

/// Côté page : cherche la ligne `qui1 …` dans ce que la console a écrit, et la vérifie avec la clé attendue.
pub fn verifier(sortie_console: &str, defi: &str, cle: Option<&Cle>, genre: &Genre) -> Option<Fiche> {
    let l = sortie_console.lines().map(|l| l.trim()).filter(|l| l.starts_with("qui1 ")).last()?;
    let m: alloc::vec::Vec<&str> = l.split(' ').collect();
    if m.len() != 5 { return None; }
    let adresse = if m[1] == "-" { None } else { Some(m[1].to_string()) };
    let attendue = cle.map(|c| genre.adresse(c));
    let adresse_ok = adresse.is_some() && adresse == attendue;
    let preuve_ok = adresse_ok && cle.is_some_and(|c| c.verifier(&message(defi, m[1], m[2], m[3]), m[4]));
    Some(Fiche { adresse, nom: m[2].to_string(), version: m[3].to_string(), adresse_ok, preuve_ok })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defi() {
        let c = Cle([3; 32]);
        let g = Genre::clavier();
        let l = ligne(Some(&c), &g, "0011223344556677", "Clavier-salon", "2.1.0");
        let sortie = format!("esp32-clavier 2.1.0\r\nbla\r\n{l}\r\n");
        let f = verifier(&sortie, "0011223344556677", Some(&c), &g).unwrap();
        assert!(f.adresse_ok && f.preuve_ok && f.nom == "Clavier-salon");
        assert!(!verifier(&sortie, "ffffffffffffffff", Some(&c), &g).unwrap().preuve_ok);
        assert!(!verifier(&sortie, "0011223344556677", Some(&Cle([4; 32])), &g).unwrap().adresse_ok);
        assert!(nom_ok("Clavier-salon") && !nom_ok("a b") && !nom_ok(""));
    }
}
