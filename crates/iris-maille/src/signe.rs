//! Les genres SIGNÉS du maillage : un paquet Maille v1 dont le contenu est signé par une clé partagée (HMAC-SHA256).
//!
//! C'est la forme du genre « clavier » (clavier pilotable, xerchaoxion), généralisée à n'importe quel genre `g` :
//! - **adresse** de l'appareil = les 8 premiers octets de `HMAC(clé, "<g>-adresse")`, en hex (seul cet appareil lit le paquet) ;
//! - **commande** : `d = {"v":1,"q":<numéro>,"x":"<charge, texte>","s":HMAC(clé, "<g>1|a|o|i|q|t|x")}` ;
//! - **réponse** (de l'appareil, `o` = son adresse) : `d = {"v":1,"r":<i de la commande>,"e":<état>,"m"?:…,"s":HMAC(clé, "<g>1r|r|e")}`.
//!
//! Anti-rejeu : `q` doit dépasser le dernier accepté ; fenêtre : `t` à ±2 min de l'heure de l'appareil (apprise des seules commandes signées).

use crate::hachage::{dehex, egaux, est_hex16, hex, hmac_sha256};
use crate::json::{self, Valeur};
use crate::paquet;
use alloc::format;
use alloc::string::{String, ToString};

pub const FENETRE_MS: i64 = 120_000;

/// Une clé partagée de 32 octets.
#[derive(Clone, PartialEq, Eq)]
pub struct Cle(pub [u8; 32]);

impl core::fmt::Debug for Cle {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { f.write_str("Cle(…)") }
}

impl Cle {
    /// 64 caractères hexadécimaux.
    pub fn depuis_hex(s: &str) -> Option<Cle> {
        let v = dehex(s.trim())?;
        if v.len() != 32 { return None; }
        let mut c = [0u8; 32];
        c.copy_from_slice(&v);
        Some(Cle(c))
    }
    pub fn en_hex(&self) -> String { hex(&self.0) }
    pub fn hmac(&self, m: &str) -> [u8; 32] { hmac_sha256(&self.0, m.as_bytes()) }
    pub fn signer(&self, m: &str) -> String { hex(&self.hmac(m)) }
    pub fn verifier(&self, m: &str, signature_hex: &str) -> bool {
        match dehex(signature_hex) { Some(s) => egaux(&self.hmac(m), &s), None => false }
    }
}

/// Un genre signé (« clavier », ou un autre : 2 à 10 lettres minuscules).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Genre(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// acceptée : la charge `x`, l'id, l'auteur, le numéro, l'heure
    Ok { x: String, id: String, auteur: String, q: u64, t: i64 },
    PasCeGenre,
    PasPourMoi,
    Reponse,
    Illisible,
    Signature,
    Rejeu,
    Vieux,
    Avance,
}

impl Verdict {
    pub fn nom(&self) -> &'static str {
        match self {
            Verdict::Ok { .. } => "ok",
            Verdict::PasCeGenre => "pas ce genre",
            Verdict::PasPourMoi => "pour un autre appareil",
            Verdict::Reponse => "une réponse",
            Verdict::Illisible => "illisible",
            Verdict::Signature => "signature fausse",
            Verdict::Rejeu => "déjà vu (numéro trop petit : rejeu ?)",
            Verdict::Vieux => "trop vieux (> 2 min)",
            Verdict::Avance => "venu du futur (> 2 min)",
        }
    }
}

/// Ce qu'un appareil retient : le dernier numéro accepté (à garder en mémoire non volatile) et l'heure apprise.
#[derive(Clone, Debug, Default)]
pub struct EtatAppareil {
    pub dernier_q: u64,
    /// (heure d'une commande acceptée en ms, l'horloge locale à ce moment-là en ms)
    pub horloge: Option<(i64, u64)>,
}

impl EtatAppareil {
    pub fn maintenant(&self, local_ms: u64) -> Option<i64> { self.horloge.map(|(t, l)| t + local_ms.wrapping_sub(l) as i64) }
}

/// Une réponse vérifiée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reponse { pub r: String, pub e: String, pub m: String }

impl Genre {
    pub fn new(g: &str) -> Genre { Genre(g.to_string()) }
    pub fn clavier() -> Genre { Genre::new("clavier") }

    pub fn adresse(&self, cle: &Cle) -> String { hex(&cle.hmac(&format!("{}-adresse", self.0))[..8]) }

    pub fn message(&self, a: &str, o: &str, i: &str, q: u64, t: i64, x: &str) -> String { format!("{}1|{a}|{o}|{i}|{q}|{t}|{x}", self.0) }

    /// Le texte d'une commande signée, prêt à couper en morceaux. `o` = l'auteur (16 hex), `i` = l'id (16 hex au hasard),
    /// `q` = un numéro croissant (prendre max(t, dernier + 1)), `t` = l'heure en ms, `x` = la charge (texte, souvent du JSON).
    #[allow(clippy::too_many_arguments)]
    pub fn commande(&self, cle: &Cle, o: &str, i: &str, q: u64, t: i64, x: &str, nom: Option<&str>) -> String {
        let a = self.adresse(cle);
        let s = cle.signer(&self.message(&a, o, i, q, t, x));
        let d = json::Objet::new().entier("v", 1).entier("q", q as i128).texte("x", x).texte("s", &s).finir();
        paquet::ecrire(i, o, Some(nom.unwrap_or(&self.0)), t as u64, &self.0, None, Some(&a), Some(&d))
    }

    /// Côté appareil : examiner un paquet. `local_ms` = l'horloge locale (millis). N'écrit dans `etat` que si la commande est acceptée.
    pub fn examiner(&self, cle: &Cle, texte: &str, etat: &mut EtatAppareil, local_ms: u64) -> Verdict {
        let Some(v) = json::lire(texte) else { return Verdict::Illisible };
        let ch = |k: &str| v.champ(k).and_then(|x| x.texte()).unwrap_or("");
        if ch("k") != self.0 { return Verdict::PasCeGenre; }
        let a = self.adresse(cle);
        if ch("a") != a { return Verdict::PasPourMoi; }
        let Some(d) = v.champ("d").filter(|d| d.est_objet()) else { return Verdict::Illisible };
        if d.champ("r").is_some_and(|r| *r != Valeur::Nul) { return Verdict::Reponse; }
        let (Some(q), Some(t), Some(x), Some(s)) = (
            d.champ("q").and_then(|x| x.entier()),
            v.champ("t").and_then(|x| x.entier_signe()),
            d.champ("x").and_then(|x| x.texte()),
            d.champ("s").and_then(|x| x.texte()),
        ) else { return Verdict::Illisible };
        let (o, i) = (ch("o"), ch("i"));
        if !cle.verifier(&self.message(&a, o, i, q, t, x), s) { return Verdict::Signature; }
        if q <= etat.dernier_q { return Verdict::Rejeu; }
        if let Some(now) = etat.maintenant(local_ms) {
            if t < now - FENETRE_MS { return Verdict::Vieux; }
            if t > now + FENETRE_MS { return Verdict::Avance; }
        }
        etat.dernier_q = q;
        if etat.maintenant(local_ms).is_none_or(|now| t > now) { etat.horloge = Some((t, local_ms)); }
        Verdict::Ok { x: x.to_string(), id: i.to_string(), auteur: o.to_string(), q, t }
    }

    /// Côté appareil : le texte de la réponse à la commande `r` (de l'auteur `auteur`).
    #[allow(clippy::too_many_arguments)]
    pub fn reponse(&self, cle: &Cle, nom: &str, auteur: &str, r: &str, e: &str, m: &str, t: u64, nouvel_id: &str) -> String {
        let a = self.adresse(cle);
        let mut d = json::Objet::new().entier("v", 1).texte("r", r).texte("e", e);
        if !m.is_empty() { d = d.texte("m", m); }
        let d = d.texte("s", &cle.signer(&format!("{}1r|{r}|{e}", self.0))).finir();
        let pour = if est_hex16(auteur) { Some(auteur) } else { None };
        paquet::ecrire(nouvel_id, &a, Some(nom), t, &self.0, None, pour, Some(&d))
    }

    /// Côté page : une réponse de l'appareil, vérifiée (elle vient bien de lui).
    pub fn lire_reponse(&self, cle: &Cle, texte: &str) -> Option<Reponse> {
        let v = json::lire(texte)?;
        if v.champ("k")?.texte()? != self.0 || v.champ("o")?.texte()? != self.adresse(cle) { return None; }
        let d = v.champ("d")?;
        let (r, e) = (d.champ("r")?.texte()?, d.champ("e")?.texte()?);
        if !cle.verifier(&format!("{}1r|{r}|{e}", self.0), d.champ("s")?.texte()?) { return None; }
        Some(Reponse { r: r.to_string(), e: e.to_string(), m: d.champ("m").and_then(|x| x.texte()).unwrap_or("").to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commande_reponse() {
        let cle = Cle::depuis_hex(&"00112233445566778899aabbccddeeff".repeat(2)).unwrap();
        let g = Genre::clavier();
        let a = g.adresse(&cle);
        let p = g.commande(&cle, "aaaaaaaaaaaaaaaa", "0123456789abcdef", 1_800_000_000_000, 1_800_000_000_000, r#"[["t","é\"x"]]"#, None);
        assert!(crate::paquet::lire(&p).is_some());
        let mut e = EtatAppareil::default();
        assert!(matches!(g.examiner(&cle, &p, &mut e, 5), Verdict::Ok { .. }));
        assert_eq!(g.examiner(&cle, &p, &mut e, 6), Verdict::Rejeu);
        let autre = Cle([7; 32]);
        assert_eq!(g.examiner(&autre, &p, &mut EtatAppareil::default(), 0), Verdict::PasPourMoi);
        let faux = p.replace("é", "e");
        assert_eq!(g.examiner(&cle, &faux, &mut EtatAppareil::default(), 0), Verdict::Signature);
        let r = g.reponse(&cle, "Clavier-ab12", "aaaaaaaaaaaaaaaa", "0123456789abcdef", "tape", "", 1, "1111111111111111");
        assert!(r.contains(&a));
        assert_eq!(g.lire_reponse(&cle, &r).unwrap().e, "tape");
        assert!(g.lire_reponse(&autre, &r).is_none());
    }

    #[test]
    fn signe_par_le_ploxion_clavier() {
        // tests/clavier-js.txt : signé par le VRAI code du ploxion clavier (outils/signer.mjs de clavier-pilotable), clé 42…42
        let cle = Cle([0x42; 32]);
        let t = include_str!("../tests/clavier-js.txt").trim();
        let g = Genre::clavier();
        assert_eq!(g.adresse(&cle), "0b17aa1826f6fa82");
        match g.examiner(&cle, t, &mut EtatAppareil::default(), 0) {
            Verdict::Ok { x, .. } => assert_eq!(x, "[[\"t\",\"Grüße \\\"x\\\" \\\\ \\n\"],[\"k\",\"ctrl+s\"]]"),
            v => panic!("{v:?}"),
        }
        // et le même paquet réécrit par Rust est identique
        let p = crate::paquet::lire(t).unwrap();
        let x = crate::json::lire(p.d.as_deref().unwrap()).unwrap().champ("x").unwrap().texte().unwrap().to_string();
        let q = crate::json::lire(p.d.as_deref().unwrap()).unwrap().champ("q").unwrap().entier().unwrap();
        assert_eq!(g.commande(&cle, &p.o, &p.i, q, p.t as i64, &x, None), t);
    }
}
