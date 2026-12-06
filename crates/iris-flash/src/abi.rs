//! La porte des pages : des appels simples (`appeler`) et des TÂCHES pas à pas (`commencer` → `avancer`/`repondre`).
//!
//! Appels : `analyser` (octets → `{genre, texte}`), `ihex` (texte .hex → octets + `{debut}`), `partitions` (octets → liste),
//! `nvs_de_la_table` (partitions.bin → `{debut, taille}`), `md5`, `uf2_ecrire` (`adresse`, `famille`) ;
//! toute autre fonction va à iris-maille (`adresse`, `provision`, `qui_verifier`…).
//!
//! Tâches (`f`) : `esp` (`parts:[{adresse,debut,longueur,nom}]`, `debit`, `reset`: classique|usb|aucun, `taille_flash`, `verifier`,
//! `redemarrer`, `puce`?) + octets des parties à la suite ; `pico` (`pid`, `interface`, `ep_sortie`, `ep_entree`, `verifier`,
//! `redemarrer`) + le .uf2 ; `stk500` (`debit`, `verifier`) + .hex ; `usbasp` (`verifier`) + .hex ; `micronucleus` (`version`) + .hex ;
//! `qui` (`debit`, `redemarrer`, `defi`, `cle`?, `genre`?, `delai`).
//!
//! Chaque pas rend `{"r": <requête>, "journal": [...], "etape", "fait", "total"}` (+ les octets à écrire), ou
//! `{"fini": true, "ok": …, "resultat"|"erreur": …, "journal": [...]}`.

use crate::io::{Etape, Reponse, Requete, Tache};
use crate::{avr, esp, formats, pico, plan, verifier};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
#[cfg(test)]
use alloc::vec;
use iris_maille::json::{self, chaine, Objet, Valeur};
use iris_maille::signe::{Cle, Genre};

pub type Sortie = Result<(String, Vec<u8>), String>;

fn txt<'a>(v: &'a Valeur, k: &str) -> Option<&'a str> { v.champ(k).and_then(|x| x.texte()) }
fn ent(v: &Valeur, k: &str, d: u64) -> u64 { v.champ(k).and_then(|x| x.entier().or_else(|| x.nombre().map(|n| n as u64))).unwrap_or(d) }
fn oui(v: &Valeur, k: &str, d: bool) -> bool { match v.champ(k) { Some(Valeur::Bool(b)) => *b, _ => d } }
fn b(x: bool) -> &'static str { if x { "true" } else { "false" } }

/// Un programme AVR : un .hex (texte) ou un binaire tel quel.
fn programme(o: &[u8]) -> Result<Vec<u8>, String> {
    if o.first() == Some(&b':') {
        let i = formats::ihex(core::str::from_utf8(o).map_err(|_| "fichier .hex illisible")?)?;
        if i.debut != 0 { return Err(format!("ce .hex commence à 0x{:x}, pas à 0 : est-ce bien un programme AVR ?", i.debut)); }
        Ok(i.octets)
    } else { Ok(o.to_vec()) }
}

pub fn appeler(demande: &str, octets: &[u8]) -> Sortie {
    let v = json::lire(demande).ok_or("demande : JSON illisible")?;
    match txt(&v, "f").unwrap_or("") {
        "analyser" => { let (g, t) = formats::analyser(octets); Ok((Objet::new().texte("genre", &g).texte("texte", &t).finir(), Vec::new())) }
        "ihex" => {
            let i = formats::ihex(core::str::from_utf8(octets).map_err(|_| "texte illisible")?)?;
            Ok((Objet::new().entier("debut", i.debut as i128).finir(), i.octets))
        }
        "partitions" => {
            let l: Vec<String> = formats::partitions(octets).iter().map(|p| Objet::new().texte("nom", &p.nom).entier("genre", p.genre as i128)
                .entier("sous_genre", p.sous_genre as i128).entier("debut", p.debut as i128).entier("taille", p.taille as i128).finir()).collect();
            Ok((format!("[{}]", l.join(",")), Vec::new()))
        }
        "nvs_de_la_table" => {
            let p = formats::partition_nvs(octets).ok_or("pas de partition NVS dans cette table")?;
            Ok((Objet::new().entier("debut", p.debut as i128).entier("taille", p.taille as i128).finir(), Vec::new()))
        }
        "md5" => Ok((Objet::new().texte("hex", &formats::hex(&formats::md5(octets))).finir(), Vec::new())),
        "esp_plan" => esp_plan(&v, octets),
        "uf2_ecrire" => Ok((String::from("{}"), formats::uf2_ecrire(ent(&v, "adresse", 0x1000_0000) as u32, octets, ent(&v, "famille", formats::UF2_RP2040 as u64) as u32))),
        _ => iris_maille::abi::appeler(demande, octets),
    }
}

/// ESP32 : `{fichiers:[{nom, longueur, adresse?}], provision?: {cle?, nom?, maintenant, espace?, genre?, autres?}}` + les octets des
/// fichiers à la suite → `{puce, nvs:{debut, taille, trouvee}, adresse, notes, parts:[{adresse, debut, longueur, nom}]}` + les octets
/// des parties à la suite (prêts pour la tâche `esp`).
fn esp_plan(v: &Valeur, octets: &[u8]) -> Sortie {
    let mut fichiers = Vec::new();
    let mut i = 0usize;
    for f in v.champ("fichiers").and_then(|x| x.liste()).ok_or("il manque « fichiers »")? {
        let l = ent(f, "longueur", 0) as usize;
        if i + l > octets.len() { return Err("fichiers : hors des octets".into()); }
        let adresse = f.champ("adresse").and_then(|x| x.entier()).map(|a| a as u32);
        fichiers.push(plan::Fichier { nom: txt(f, "nom").unwrap_or("fichier").to_string(), octets: octets[i..i + l].to_vec(), adresse });
        i += l;
    }
    let mut p = plan::planifier(fichiers)?;
    let mut adresse = String::new();
    if let Some(pr @ Valeur::Objet(champs)) = v.champ("provision") {
        let _ = pr;
        let mut d = Objet::new().texte("f", "provision").entier("taille", p.nvs.1 as i128);
        for (k, x, _, _) in champs { if k != "f" && k != "taille" { d = d.brut(k, &json::ecrire(x)); } }
        let (j, nvs) = iris_maille::abi::appeler(&d.finir(), &[])?;
        adresse = json::lire(&j).and_then(|x| x.champ("adresse").and_then(|a| a.texte()).map(|a| a.to_string())).unwrap_or_default();
        plan::poser_nvs(&mut p, nvs)?;
    }
    let mut debut = 0usize;
    let mut l = Vec::new();
    let mut tout = Vec::new();
    for x in &p.parts {
        l.push(Objet::new().entier("adresse", x.adresse as i128).entier("debut", debut as i128).entier("longueur", x.octets.len() as i128).texte("nom", &x.nom).finir());
        debut += x.octets.len();
        tout.extend_from_slice(&x.octets);
    }
    let notes: Vec<String> = p.notes.iter().map(|n| chaine(n)).collect();
    let j = Objet::new().texte("puce", p.puce.as_deref().unwrap_or(""))
        .brut("nvs", &Objet::new().entier("debut", p.nvs.0 as i128).entier("taille", p.nvs.1 as i128).brut("trouvee", b(p.nvs_trouvee)).finir())
        .texte("adresse", &adresse).brut("notes", &format!("[{}]", notes.join(","))).brut("parts", &format!("[{}]", l.join(","))).finir();
    Ok((j, tout))
}

/// Une tâche à partir d'une demande.
pub fn commencer(demande: &str, octets: &[u8]) -> Result<Tache, String> {
    let v = json::lire(demande).ok_or("demande : JSON illisible")?;
    Ok(match txt(&v, "f").unwrap_or("") {
        "esp" => {
            let mut parts = Vec::new();
            for p in v.champ("parts").and_then(|x| x.liste()).ok_or("il manque « parts »")? {
                let (d, l) = (ent(p, "debut", 0) as usize, ent(p, "longueur", 0) as usize);
                if d + l > octets.len() { return Err("parts : hors des octets".into()); }
                parts.push(esp::Part { adresse: ent(p, "adresse", 0) as u32, octets: octets[d..d + l].to_vec(), nom: txt(p, "nom").unwrap_or("partie").to_string() });
            }
            let r = esp::Reglages {
                debit: ent(&v, "debit", 460_800) as u32,
                reset: match txt(&v, "reset").unwrap_or("classique") { "usb" => esp::Reset::UsbJtag, "aucun" => esp::Reset::Aucun, _ => esp::Reset::Classique },
                taille_flash: ent(&v, "taille_flash", 0) as u32,
                verifier: oui(&v, "verifier", true),
                redemarrer: oui(&v, "redemarrer", true),
            };
            let puce = txt(&v, "puce").map(|s| s.to_string());
            Tache::new(move |p| async move { esp::flasher(p, r, parts, puce).await })
        }
        "pico" => {
            let mut r = pico::Reglages::depuis_pid(ent(&v, "pid", 3) as u16, ent(&v, "interface", 1) as u8, ent(&v, "ep_sortie", 1) as u8, ent(&v, "ep_entree", 2) as u8)
                .ok_or("ce n'est pas un Pico en mode BOOTSEL (2e8a:0003 ou 2e8a:000f)")?;
            r.verifier = oui(&v, "verifier", true);
            r.redemarrer = oui(&v, "redemarrer", true);
            let u = formats::uf2(octets)?;
            Tache::new(move |p| async move { pico::flasher(p, r, u).await })
        }
        "stk500" => { let o = programme(octets)?; let (d, ver) = (ent(&v, "debit", 115_200) as u32, oui(&v, "verifier", true)); Tache::new(move |p| async move { avr::flasher_stk500(p, d, o, ver).await }) }
        "usbasp" => { let o = programme(octets)?; let ver = oui(&v, "verifier", true); Tache::new(move |p| async move { avr::flasher_usbasp(p, o, ver).await }) }
        "micronucleus" => { let o = programme(octets)?; let m = ent(&v, "version", 2) as u8; Tache::new(move |p| async move { avr::flasher_micronucleus(p, m, o).await }) }
        "qui" => {
            let cle = match txt(&v, "cle") { Some(c) if !c.is_empty() => Some(Cle::depuis_hex(c).ok_or("la clé : 64 hex")?), _ => None };
            let d = verifier::Demande {
                debit: ent(&v, "debit", 115_200) as u32, redemarrer: oui(&v, "redemarrer", true),
                defi: txt(&v, "defi").ok_or("il manque « defi »")?.to_string(), cle,
                genre: Genre::new(txt(&v, "genre").unwrap_or("clavier")), delai_ms: ent(&v, "delai", 1500) as u32,
            };
            Tache::new(move |p| async move { verifier::qui(p, d).await })
        }
        f => return Err(format!("tâche inconnue : {f}")),
    })
}

fn journal(l: &[String]) -> String { format!("[{}]", l.iter().map(|x| chaine(x)).collect::<Vec<_>>().join(",")) }

/// Un pas : la requête suivante (JSON + octets), ou la fin.
pub fn avancer(t: &mut Tache) -> (bool, String, Vec<u8>) {
    let e = t.avancer();
    let (j, etape, fait, total) = t.port.nouvelles();
    match e {
        Etape::Fini(r) => {
            let o = Objet::new().brut("fini", "true").brut("ok", b(r.is_ok()));
            let o = match &r { Ok(x) => o.texte("resultat", x), Err(x) => o.texte("erreur", x) };
            (true, o.brut("journal", &journal(&j)).finir(), Vec::new())
        }
        Etape::Requete(r) => {
            let (rj, oct) = requete(&r);
            (false, Objet::new().brut("r", &rj).brut("journal", &journal(&j)).texte("etape", &etape).entier("fait", fait as i128).entier("total", total as i128).finir(), oct)
        }
    }
}

pub fn requete(r: &Requete) -> (String, Vec<u8>) {
    let o = Objet::new();
    match r {
        Requete::Ecrire(x) => (o.texte("t", "ecrire").finir(), x.clone()),
        Requete::Lire { max, delai_ms } => (o.texte("t", "lire").entier("max", *max as i128).entier("delai", *delai_ms as i128).finir(), Vec::new()),
        Requete::Vider => (o.texte("t", "vider").finir(), Vec::new()),
        Requete::Signaux { dtr, rts } => (o.texte("t", "signaux").brut("dtr", b(*dtr)).brut("rts", b(*rts)).finir(), Vec::new()),
        Requete::Debit(x) => (o.texte("t", "debit").entier("b", *x as i128).finir(), Vec::new()),
        Requete::Attendre(x) => (o.texte("t", "attendre").entier("ms", *x as i128).finir(), Vec::new()),
        Requete::Heure => (o.texte("t", "heure").finir(), Vec::new()),
        Requete::UsbControle { entree, interface, requete, valeur, index, donnees, longueur } => (
            o.texte("t", "usb_controle").brut("entree", b(*entree)).brut("interface", b(*interface)).entier("requete", *requete as i128)
                .entier("valeur", *valeur as i128).entier("index", *index as i128).entier("longueur", *longueur as i128).finir(),
            donnees.clone(),
        ),
        Requete::UsbEnvoyer { ep, donnees } => (o.texte("t", "usb_envoyer").entier("ep", *ep as i128).finir(), donnees.clone()),
        Requete::UsbRecevoir { ep, longueur } => (o.texte("t", "usb_recevoir").entier("ep", *ep as i128).entier("longueur", *longueur as i128).finir(), Vec::new()),
    }
}

/// La réponse de la page : 0 = fait, 1 = des octets, 2 = une erreur (texte), 3 = un nombre.
pub fn reponse(code: u32, octets: &[u8], nombre: f64) -> Reponse {
    match code {
        1 => Reponse::Octets(octets.to_vec()),
        2 => Reponse::Erreur(String::from_utf8_lossy(octets).to_string()),
        3 => Reponse::Nombre(nombre as u64),
        _ => Reponse::Ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tache_par_la_porte() {
        // une tâche « qui » sans carte : elle demande le débit, puis les signaux… jusqu'à la fin
        let mut t = commencer(r#"{"f":"qui","defi":"0011223344556677","redemarrer":false,"delai":300}"#, &[]).unwrap();
        let mut heure = 0u64;
        let mut vus = Vec::new();
        loop {
            let (fini, j, _) = avancer(&mut t);
            if fini { assert!(j.contains("ne répond pas"), "{j}"); break; }
            let v = json::lire(&j).unwrap();
            let r = v.champ("r").unwrap().champ("t").unwrap().texte().unwrap().to_string();
            vus.push(r.clone());
            let rep = match r.as_str() { "heure" => { heure += 50; reponse(3, &[], heure as f64) } "lire" => { heure += 100; reponse(1, &[], 0.0) } _ => reponse(0, &[], 0.0) };
            t.repondre(rep);
        }
        assert_eq!(vus[0], "debit");
        assert!(vus.contains(&"ecrire".to_string()));
        assert!(commencer(r#"{"f":"pico","pid":1234}"#, &[]).is_err());
        let (j, _) = appeler(r#"{"f":"adresse","cle":"4242424242424242424242424242424242424242424242424242424242424242"}"#, &[]).unwrap();
        assert!(j.contains("0b17aa1826f6fa82"));
        // un plan ESP32 avec provision : la NVS s'ajoute à 0x9000
        let mut app = vec![0x11u8; 5000]; app[0] = 0xE9;
        let (j, o) = appeler(r#"{"f":"esp_plan","fichiers":[{"nom":"a.ino.bin","longueur":5000}],"provision":{"cle":"4242424242424242424242424242424242424242424242424242424242424242","nom":"Clavier-salon","maintenant":5}}"#, &app).unwrap();
        assert!(j.contains("\"adresse\":\"0b17aa1826f6fa82\"") && j.contains("\"adresse\":36864"), "{j}");
        assert_eq!(o.len(), 5000 + 0x5000);
    }
}
