//! Une seule porte pour les pages (WASM, `mx_appel`) : une demande JSON `{"f": "<fonction>", …}` + des octets → une réponse
//! JSON + des octets. Les fonctions :
//!
//! | f | entrée | sortie |
//! |---|---|---|
//! | `adresse` | `cle`, `genre`? | `{adresse}` |
//! | `commande` | `cle`, `o`, `i`, `q`, `t`, `x`, `genre`?, `nom`? | `{texte}` (paquet signé) |
//! | `lire_reponse` | `cle`, `texte`, `genre`? | `{r, e, m}` (vérifiée) |
//! | `paquet` | `texte` | `{i, o, n, h, t, k, s, a, c, d}` (validé) |
//! | `relayer` | `texte` | `{texte}` (h - 1, c : 1) |
//! | `decouper` | `id` + octets du paquet | octets des morceaux à la suite + `{longueurs}` |
//! | `recoller` | `voisin`, `maintenant` + un morceau | `{fini, texte?}` |
//! | `provision` | `maintenant`, `taille`, `cle`?, `nom`?, `espace`?, `genre`?, `autres`? `[[cle, type, valeur]]` | octets NVS + `{adresse}` |
//! | `nvs` | `taille`, `entrees` `[[espace, cle, type, valeur]]` | octets NVS |
//! | `qui_question` | `defi` | `{ligne}` |
//! | `qui_verifier` | `sortie`, `defi`, `cle`?, `genre`? | `{adresse, nom, version, adresse_ok, preuve_ok}` |
//! | `nom_ok` | `nom` | `{ok}` |
//! | `hmac` | `cle` (hex), `message` | `{hex}` |
//! | `sha256` | octets | `{hex}` |
//!
//! Types NVS : `u8 i8 u16 i16 u32 i32 u64 i64 texte`.

use crate::json::{self, Objet, Valeur};
use crate::morceaux::{self, Recolleur};
use crate::nvs::{Donnee, Nvs};
use crate::provision::Provision;
use crate::signe::{Cle, Genre};
use crate::{hachage, paquet, qui};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub type Sortie = Result<(String, Vec<u8>), String>;

fn texte<'a>(v: &'a Valeur, k: &str) -> Result<&'a str, String> { v.champ(k).and_then(|x| x.texte()).ok_or_else(|| format!("il manque « {k} »")) }
fn entier(v: &Valeur, k: &str) -> Result<u64, String> {
    v.champ(k).and_then(|x| x.entier().or_else(|| x.nombre().filter(|n| *n >= 0.0).map(|n| n as u64))).ok_or_else(|| format!("il manque « {k} » (entier)"))
}
fn cle(v: &Valeur) -> Result<Cle, String> { Cle::depuis_hex(texte(v, "cle")?).ok_or_else(|| "la clé : 64 caractères hexadécimaux".to_string()) }
fn cle_opt(v: &Valeur) -> Result<Option<Cle>, String> { match v.champ("cle") { None | Some(Valeur::Nul) => Ok(None), _ => cle(v).map(Some) } }
fn genre(v: &Valeur) -> Genre { Genre::new(v.champ("genre").and_then(|x| x.texte()).unwrap_or("clavier")) }
fn b(x: bool) -> &'static str { if x { "true" } else { "false" } }

pub fn donnee(ty: &str, v: &Valeur) -> Result<Donnee, String> {
    let n = || v.entier_signe().ok_or_else(|| format!("valeur {ty} : un entier"));
    Ok(match ty {
        "texte" | "string" => Donnee::Texte(v.texte().map(|s| s.to_string()).or_else(|| match v { Valeur::Nombre(_, t) => Some(t.clone()), _ => None }).ok_or("valeur texte")?),
        "u8" => Donnee::U8(n()? as u8), "i8" => Donnee::I8(n()? as i8), "u16" => Donnee::U16(n()? as u16), "i16" => Donnee::I16(n()? as i16),
        "u32" => Donnee::U32(n()? as u32), "i32" => Donnee::I32(n()? as i32),
        "u64" => Donnee::U64(v.entier().ok_or("valeur u64")?), "i64" => Donnee::I64(n()?),
        t => return Err(format!("type NVS inconnu : {t}")),
    })
}

// Le recolleur des pages (un par module).
#[cfg(feature = "std")]
std::thread_local! { static RECOLLEUR: core::cell::RefCell<Recolleur> = core::cell::RefCell::new(Recolleur::new()); }

pub fn appeler(demande: &str, octets: &[u8]) -> Sortie {
    let v = json::lire(demande).ok_or("demande : JSON illisible")?;
    let f = texte(&v, "f")?;
    let o = |j: String| Ok((j, Vec::new()));
    match f {
        "adresse" => o(Objet::new().texte("adresse", &genre(&v).adresse(&cle(&v)?)).finir()),
        "commande" => {
            let t = v.champ("t").and_then(|x| x.entier_signe()).ok_or("il manque « t »")?;
            let p = genre(&v).commande(&cle(&v)?, texte(&v, "o")?, texte(&v, "i")?, entier(&v, "q")?, t, texte(&v, "x")?, v.champ("nom").and_then(|x| x.texte()));
            o(Objet::new().texte("texte", &p).finir())
        }
        "lire_reponse" => {
            let r = genre(&v).lire_reponse(&cle(&v)?, texte(&v, "texte")?).ok_or("pas une réponse de cet appareil (ou signature fausse)")?;
            o(Objet::new().texte("r", &r.r).texte("e", &r.e).texte("m", &r.m).finir())
        }
        "paquet" => {
            let p = paquet::lire(texte(&v, "texte")?).ok_or("paquet invalide (à jeter)")?;
            let mut x = Objet::new().texte("i", &p.i).texte("o", &p.o).entier("h", p.h as i128).entier("t", p.t as i128).texte("k", &p.k);
            if let Some(n) = &p.n { x = x.texte("n", n); }
            if let Some(s) = &p.s { x = x.texte("s", s); }
            if let Some(a) = &p.a { x = x.texte("a", a); }
            if let Some(c) = p.c { x = x.entier("c", c as i128); }
            if let Some(d) = &p.d { x = x.brut("d", d); }
            o(x.finir())
        }
        "relayer" => o(Objet::new().texte("texte", &paquet::pour_relayer(texte(&v, "texte")?).ok_or("rien à relayer (h = 0 ?)")?).finir()),
        "decouper" => {
            let m = morceaux::decouper(octets, entier(&v, "id")? as u32);
            if m.is_empty() { return Err("paquet trop gros (plus de 100 morceaux)".into()); }
            let l: Vec<String> = m.iter().map(|x| x.len().to_string()).collect();
            Ok((Objet::new().brut("longueurs", &format!("[{}]", l.join(","))).finir(), m.concat()))
        }
        #[cfg(feature = "std")]
        "recoller" => {
            let (voisin, maintenant) = (entier(&v, "voisin")? as u32, entier(&v, "maintenant")?);
            let r = RECOLLEUR.with(|r| r.borrow_mut().ajouter(voisin, octets, maintenant));
            match r {
                Some(p) => o(Objet::new().brut("fini", "true").texte("texte", &String::from_utf8_lossy(&p)).finir()),
                None => o(Objet::new().brut("fini", "false").finir()),
            }
        }
        "provision" => {
            let mut p = Provision::clavier(cle_opt(&v)?, None, entier(&v, "maintenant")?);
            if let Some(n) = v.champ("nom").and_then(|x| x.texte()).filter(|n| !n.is_empty()) {
                if !qui::nom_ok(n) { return Err("nom du nœud : 1 à 24 lettres, chiffres, - ou _".into()); }
                p.nom = Some(n.to_string());
            }
            if let Some(e) = v.champ("espace").and_then(|x| x.texte()) { p.espace = e.to_string(); }
            p.genre = genre(&v);
            for a in v.champ("autres").and_then(|x| x.liste()).unwrap_or(&[]) {
                let a = a.liste().filter(|a| a.len() == 3).ok_or("autres : [[cle, type, valeur]]")?;
                p.autres.push((a[0].texte().ok_or("autres : cle")?.to_string(), donnee(a[1].texte().ok_or("autres : type")?, &a[2])?));
            }
            let bin = p.binaire(entier(&v, "taille")? as usize).map_err(|e| format!("NVS : {e:?}"))?;
            Ok((Objet::new().texte("adresse", &p.adresse().unwrap_or_default()).finir(), bin))
        }
        "nvs" => {
            let mut n = Nvs::new();
            for e in v.champ("entrees").and_then(|x| x.liste()).ok_or("il manque « entrees »")? {
                let e = e.liste().filter(|e| e.len() == 4).ok_or("entrees : [[espace, cle, type, valeur]]")?;
                n.mettre(e[0].texte().ok_or("espace")?, e[1].texte().ok_or("cle")?, donnee(e[2].texte().ok_or("type")?, &e[3])?);
            }
            Ok((String::from("{}"), n.binaire(entier(&v, "taille")? as usize).map_err(|e| format!("NVS : {e:?}"))?))
        }
        "qui_question" => o(Objet::new().texte("ligne", &qui::question(texte(&v, "defi")?)).finir()),
        "qui_verifier" => {
            let c = cle_opt(&v)?;
            let x = qui::verifier(texte(&v, "sortie")?, texte(&v, "defi")?, c.as_ref(), &genre(&v)).ok_or("pas de ligne « qui1 » dans la console")?;
            o(Objet::new().texte("adresse", x.adresse.as_deref().unwrap_or("")).texte("nom", &x.nom).texte("version", &x.version)
                .brut("adresse_ok", b(x.adresse_ok)).brut("preuve_ok", b(x.preuve_ok)).finir())
        }
        "nom_ok" => o(Objet::new().brut("ok", b(qui::nom_ok(texte(&v, "nom")?))).finir()),
        "hmac" => {
            let k = hachage::dehex(texte(&v, "cle")?).ok_or("clé en hex")?;
            o(Objet::new().texte("hex", &hachage::hex(&hachage::hmac_sha256(&k, texte(&v, "message")?.as_bytes()))).finir())
        }
        "sha256" => o(Objet::new().texte("hex", &hachage::hex(&hachage::sha256(octets))).finir()),
        f => Err(format!("fonction inconnue : {f}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn porte() {
        let k = "42".repeat(32);
        let (j, _) = appeler(&format!(r#"{{"f":"adresse","cle":"{k}"}}"#), &[]).unwrap();
        assert_eq!(j, r#"{"adresse":"0b17aa1826f6fa82"}"#);
        let (j, bin) = appeler(&format!(r#"{{"f":"provision","cle":"{k}","nom":"Clavier-salon","maintenant":1796347775582,"taille":20480,"autres":[["baud","u32",115200]]}}"#), &[]).unwrap();
        assert!(j.contains("0b17aa1826f6fa82") && bin.len() == 20480);
        assert!(appeler(r#"{"f":"provision","nom":"a b","maintenant":1,"taille":20480}"#, &[]).is_err());
        let (j, m) = appeler(r#"{"f":"decouper","id":7}"#, &[b'x'; 400]).unwrap();
        assert_eq!(j, r#"{"longueurs":[180,180,64]}"#);
        assert_eq!(m.len(), 424);
        assert!(appeler(r#"{"f":"rien"}"#, &[]).is_err());
    }
}
