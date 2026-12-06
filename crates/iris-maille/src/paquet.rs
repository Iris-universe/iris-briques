//! §4 et §5 de Maille v1 : lire et valider un paquet, l'écrire, et la décision de relais d'un nœud.

use crate::hachage::est_hex16;
use crate::json::{self, Valeur};
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const TTL: u32 = 255;
pub const AGE_MAX_MS: u64 = 72 * 3600 * 1000;
pub const AVANCE_MAX_MS: u64 = 10 * 60 * 1000;

/// Un paquet lu et validé (§4.1). `d` est le texte JSON du contenu, tel quel.
#[derive(Clone, Debug, PartialEq)]
pub struct Paquet {
    pub i: String,
    pub o: String,
    pub n: Option<String>,
    pub h: u32,
    pub t: u64,
    pub k: String,
    pub s: Option<String>,
    pub a: Option<String>,
    pub c: Option<u32>,
    pub d: Option<String>,
    /// le contenu, déjà lu
    pub contenu: Option<Valeur>,
}

fn genre_ok(k: &str) -> bool { (2..=10).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_lowercase()) }
fn salon_ok(s: &str) -> bool {
    s.starts_with('#') && s.chars().count() <= 33 && s[1..].chars().all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Lit et valide un paquet ; `None` = à jeter (ni lu ni relayé).
pub fn lire(texte: &str) -> Option<Paquet> {
    if texte.is_empty() || texte.len() > crate::morceaux::PAQUET_MAX { return None; }
    let v = json::lire(texte)?;
    if !v.est_objet() { return None; }
    if v.champ("m")?.entier()? != 1 { return None; }
    let txt = |k: &str| v.champ(k).and_then(|x| x.texte()).map(|x| x.to_string());
    let opt = |k: &str| -> Option<Option<String>> {
        match v.champ(k) { None | Some(Valeur::Nul) => Some(None), Some(Valeur::Texte(s)) => Some(Some(s.clone())), _ => None }
    };
    let i = txt("i")?;
    let o = txt("o")?;
    let k = txt("k")?;
    let h = v.champ("h")?.entier()?;
    let t = v.champ("t")?.nombre()?;
    let c = match v.champ("c") { None => None, Some(x) => { let c = x.entier()?; if !(1..=16).contains(&c) { return None; } Some(c as u32) } };
    let s = opt("s")?;
    let a = opt("a")?;
    if !est_hex16(&i) || !est_hex16(&o) || !genre_ok(&k) || h > TTL as u64 || t < 0.0 { return None; }
    if let Some(s) = &s { if !salon_ok(s) { return None; } }
    if let Some(a) = &a { if !est_hex16(a) { return None; } }
    let d = v.place("d").map(|(x, y)| texte[x..y].to_string());
    Some(Paquet { n: txt("n"), contenu: v.champ("d").cloned(), i, o, h: h as u32, t: t as u64, k, s, a, c, d })
}

/// Le texte à relayer : le paquet tel quel, `h - 1` et `c : 1` (si `c` est là), tous les autres champs intacts (§4.1, §5).
pub fn pour_relayer(texte: &str) -> Option<String> {
    let v = json::lire(texte)?;
    let h = v.champ("h")?.entier()?;
    if h == 0 { return None; }
    let mut places: Vec<(usize, usize, String)> = Vec::new();
    let (a, b) = v.place("h")?;
    places.push((a, b, (h - 1).to_string()));
    if let Some((a, b)) = v.place("c") { places.push((a, b, "1".to_string())); }
    places.sort_by_key(|x| x.0);
    let mut o = String::with_capacity(texte.len());
    let mut p = 0;
    for (a, b, x) in places { o.push_str(&texte[p..a]); o.push_str(&x); p = b; }
    o.push_str(&texte[p..]);
    Some(o)
}

/// Écrire un paquet compact (h = 255), les champs dans l'ordre de la spec. `d` : le contenu en JSON (déjà écrit).
#[allow(clippy::too_many_arguments)]
pub fn ecrire(i: &str, o: &str, n: Option<&str>, t: u64, k: &str, s: Option<&str>, a: Option<&str>, d: Option<&str>) -> String {
    let mut x = json::Objet::new().entier("m", 1).texte("i", i).texte("o", o);
    if let Some(n) = n { x = x.texte("n", n); }
    x = x.entier("h", TTL as i128).entier("t", t as i128).texte("k", k);
    if let Some(s) = s { x = x.texte("s", s); }
    if let Some(a) = a { x = x.texte("a", a); }
    if let Some(d) = d { x = x.brut("d", d); }
    x.finir()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Jeter,
    PourMoi,
    /// relayer ce texte (h - 1, c : 1) aux autres voisins, après 10 à 150 ms au hasard
    Relayer(String),
    LireEtRelayer(String),
}

/// La décision de relais d'un nœud (§5), comme `ref/c` : dédoublonnage (les 1024 derniers id), âge, anti-déluge (40 en 10 s).
pub struct Noeud {
    pub moi: String,
    vus: VecDeque<String>,
    debits: Vec<(String, u64, u32)>,
}

impl Noeud {
    /// `moi` = mon empreinte (16 hex) ; « 0000000000000000 » pour un relais muet.
    pub fn new(moi: &str) -> Self { Noeud { moi: moi.to_string(), vus: VecDeque::new(), debits: Vec::new() } }

    pub fn vu(&mut self, id: &str) {
        if self.vus.len() >= 1024 { self.vus.pop_front(); }
        self.vus.push_back(id.to_string());
    }

    /// `maintenant_ms` : l'heure (0 si l'appareil ne la connaît pas : l'âge n'est alors pas vérifié).
    pub fn recevoir(&mut self, texte: &str, maintenant_ms: u64) -> Decision {
        let Some(p) = lire(texte) else { return Decision::Jeter };
        if p.k == "sync" { return Decision::PourMoi; }
        if self.vus.iter().any(|x| *x == p.i) { return Decision::Jeter; }
        self.vu(&p.i);
        if maintenant_ms != 0 && (p.t > maintenant_ms + AVANCE_MAX_MS || maintenant_ms.saturating_sub(p.t) > AGE_MAX_MS) { return Decision::Jeter; }
        if p.o == self.moi { return Decision::Jeter; }
        let s = maintenant_ms / 1000;
        let bavard = match self.debits.iter_mut().find(|d| d.0 == p.o) {
            Some(d) => { if s.saturating_sub(d.1) > 10 { d.1 = s; d.2 = 0; } d.2 += 1; d.2 > 40 }
            None => { if self.debits.len() >= 32 { self.debits.remove(0); } self.debits.push((p.o.clone(), s, 1)); false }
        };
        if bavard { return Decision::Jeter; }
        let pour_moi_seul = p.a.as_deref() == Some(self.moi.as_str());
        if pour_moi_seul || p.h == 0 { return Decision::PourMoi; }
        match pour_relayer(texte) {
            Some(r) if p.k == "pub" || p.k == "ann" => Decision::LireEtRelayer(r),
            Some(r) => Decision::Relayer(r),
            None => Decision::PourMoi,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PUB: &str = r##"{"m":1,"i":"5ac5082e82b789ce","o":"fc9272eb3ee6d5e2","n":"xerion-1","h":255,"t":1790000000000,"k":"pub","s":"#","d":{"x":"bonjour le maillage"}}"##;

    #[test]
    fn vecteur_morceaux_ble() {
        // docs/protocole/vecteurs-v1.json de ploxi0n : morceaux_ble (id 01020304, pub_clair)
        let m = crate::morceaux::decouper(PUB.as_bytes(), 0x01020304);
        assert_eq!(m.len(), 1);
        assert_eq!(crate::hachage::hex(&m[0][..8]), "b101020304000100");
        let p = lire(PUB).unwrap();
        assert_eq!((p.k.as_str(), p.h, p.t, p.s.as_deref()), ("pub", 255, 1_790_000_000_000, Some("#")));
        assert_eq!(p.d.as_deref(), Some(r#"{"x":"bonjour le maillage"}"#));
    }

    #[test]
    fn relais_garde_les_inconnus() {
        let t = r#"{ "zz": {"a":[1,2]}, "c": 8, "m":1,"i":"0123456789abcdef","o":"fedcba9876543210","h": 255,"t":1790000000000,"k":"capteur","d":{"v":3}}"#;
        let mut nd = Noeud::new("0000000000000000");
        match nd.recevoir(t, 1_790_000_001_000) {
            Decision::Relayer(r) => assert_eq!(r, t.replace("\"c\": 8", "\"c\": 1").replace("\"h\": 255", "\"h\": 254")),
            d => panic!("{d:?}"),
        }
        assert_eq!(nd.recevoir(t, 1_790_000_001_000), Decision::Jeter); // déjà vu
        assert!(lire(&t.replace("capteur", "Capteur")).is_none());
        assert!(lire(&t.replace("\"m\":1", "\"m\":2")).is_none());
        let p = ecrire("0123456789abcdef", "fedcba9876543210", Some("x"), 5, "pub", Some("#"), None, Some("{\"x\":\"y\"}"));
        assert_eq!(p, r##"{"m":1,"i":"0123456789abcdef","o":"fedcba9876543210","n":"x","h":255,"t":5,"k":"pub","s":"#","d":{"x":"y"}}"##);
    }
}
