//! ESP32 : à partir des fichiers qu'on a donnés (sortie d'Arduino / ESP-IDF, image complète « merged », manifeste ESP Web Tools),
//! décider ce qui va où, trouver la partition NVS et y poser la provision (clé, nom…).

use crate::formats::{analyser, esp_image_puce, partition_nvs};
use crate::esp::Part;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug)]
pub struct Fichier { pub nom: String, pub octets: Vec<u8>, /// adresse imposée (manifeste, ou la personne l'a changée)
    pub adresse: Option<u32> }

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub parts: Vec<Part>,
    pub puce: Option<String>,
    /// (début, taille) de la partition NVS
    pub nvs: (u32, u32),
    pub nvs_trouvee: bool,
    pub notes: Vec<String>,
}

fn contient(n: &str, m: &str) -> bool { n.to_lowercase().contains(m) }

/// L'adresse d'un fichier d'après son nom et son contenu.
pub fn adresse_devinee(f: &Fichier, puce: Option<&str>) -> u32 {
    if let Some(a) = f.adresse { return a; }
    let n = &f.nom;
    let (genre, _) = analyser(&f.octets);
    if contient(n, "merged") || contient(n, "factory") || (f.octets.len() >= 0x10000 && f.octets.first() == Some(&0xE9) && f.octets.get(0x8000..0x8002) == Some(&[0xAA, 0x50])) { return 0; }
    let chargeur = if puce.unwrap_or("ESP32") == "ESP32" || puce == Some("ESP32-S2") { 0x1000 } else { 0 };
    // le CONTENU d'abord : une image ESP est un chargeur ou une appli, quel que soit son nom (« nvslire.ino.bin » est une appli)
    if genre == "esp-image" { return if contient(n, "bootloader") { chargeur } else { 0x10000 }; }
    if genre == "esp-partitions" { return 0x8000; }
    if contient(n, "boot_app0") || contient(n, "otadata") { return 0xe000; }
    if contient(n, "bootloader") { return chargeur; }
    if contient(n, "partitions") { return 0x8000; }
    if contient(n, "nvs") { return 0x9000; }
    0x10000
}

/// `nvs` : la provision (déjà écrite à la bonne taille plus tard) ; on rend le plan, la NVS est posée par [`poser_nvs`].
pub fn planifier(fichiers: Vec<Fichier>) -> Result<Plan, String> {
    if fichiers.is_empty() { return Err("aucun fichier".into()); }
    let mut p = Plan { nvs: (0x9000, 0x5000), ..Default::default() };
    // la puce : d'après une image (chargeur ou appli)
    for f in &fichiers { if let Some(c) = esp_image_puce(&f.octets) { p.puce = Some(c.to_string()); break; } }
    if let Some(c) = &p.puce { if c == "ESP inconnu" { p.puce = None; } }
    for f in fichiers {
        let a = adresse_devinee(&f, p.puce.as_deref());
        let mut o = f.octets;
        if a == 0 && o.len() > 0x10000 {
            // image complète : la table est à 0x8000, et on enlève les 0xFF de la fin (la mémoire après garde son contenu)
            if let Some(n) = partition_nvs(&o[0x8000..(0x8000 + 0xC00).min(o.len())]) { p.nvs = (n.debut, n.taille); p.nvs_trouvee = true; }
            let fin = o.iter().rposition(|b| *b != 0xFF).map(|i| i + 1).unwrap_or(0);
            let fin = fin.div_ceil(4096) * 4096;
            if fin < o.len() { p.notes.push(format!("{} : {} Ko utiles sur {} (la fin, vide, n'est pas réécrite)", f.nom, fin / 1024, o.len() / 1024)); o.truncate(fin); }
        }
        if analyser(&o).0 == "esp-partitions" {
            if let Some(n) = partition_nvs(&o) { p.nvs = (n.debut, n.taille); p.nvs_trouvee = true; }
        }
        p.parts.push(Part { adresse: a, octets: o, nom: f.nom });
    }
    p.parts.sort_by_key(|x| x.adresse);
    for w in p.parts.windows(2) {
        if w[0].adresse + w[0].octets.len() as u32 > w[1].adresse {
            return Err(format!("{} (0x{:x}) déborde sur {} (0x{:x}) : vérifie les adresses", w[0].nom, w[0].adresse, w[1].nom, w[1].adresse));
        }
    }
    if !p.parts.iter().any(|x| x.adresse < 0x8000) { p.notes.push("pas de chargeur (bootloader) : la carte garde le sien".into()); }
    if !p.parts.iter().any(|x| x.adresse <= 0x8000 && x.adresse + x.octets.len() as u32 > 0x8000) { p.notes.push("pas de table des partitions : la carte garde la sienne (NVS supposée à 0x9000, 20 Ko)".into()); }
    Ok(p)
}

/// Pose la partition NVS (la provision) : dans l'image complète si elle la couvre, sinon comme une partie de plus.
pub fn poser_nvs(p: &mut Plan, nvs: Vec<u8>) -> Result<(), String> {
    let (d, t) = p.nvs;
    if nvs.len() as u32 != t { return Err(format!("la NVS fait {} octets, la partition {}", nvs.len(), t)); }
    for x in &mut p.parts {
        let fin = x.adresse + x.octets.len() as u32;
        if x.adresse == 0 && fin >= d + t {   // une image complète (merged) : la NVS est dedans
            let i = (d - x.adresse) as usize;
            x.octets[i..i + t as usize].copy_from_slice(&nvs);
            p.notes.push(format!("provision posée dans {} à 0x{d:x}", x.nom));
            return Ok(());
        }
        if x.adresse < d + t && fin > d { return Err(format!("{} (0x{:x}) recouvre la NVS (0x{d:x}) : la provision l'écraserait, vérifie les adresses", x.nom, x.adresse)); }
    }
    p.parts.push(Part { adresse: d, octets: nvs, nom: "nvs (provision)".into() });
    p.parts.sort_by_key(|x| x.adresse);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    fn table() -> Vec<u8> {
        let mut t = vec![0xFFu8; 3072];
        for (i, (nom, g, s, d, l)) in [("nvs", 1u8, 2u8, 0x9000u32, 0x5000u32), ("otadata", 1, 0, 0xe000, 0x2000), ("app0", 0, 0x10, 0x10000, 0x200000)].iter().enumerate() {
            let e = &mut t[i * 32..i * 32 + 32];
            e[0] = 0xAA; e[1] = 0x50; e[2] = *g; e[3] = *s;
            e[4..8].copy_from_slice(&d.to_le_bytes()); e[8..12].copy_from_slice(&l.to_le_bytes());
            e[12..28].fill(0); e[12..12 + nom.len()].copy_from_slice(nom.as_bytes()); e[28..32].fill(0);
        }
        t
    }
    fn image(puce: u8, n: usize) -> Vec<u8> { let mut o = vec![0x11u8; n]; o[0] = 0xE9; o[1] = 3; o[12] = puce; o[13] = 0; o }

    #[test]
    fn fichiers_arduino() {
        let f = vec![
            Fichier { nom: "x.ino.bin".into(), octets: image(0, 100_000), adresse: None },
            Fichier { nom: "x.ino.bootloader.bin".into(), octets: image(0, 25_000), adresse: None },
            Fichier { nom: "x.ino.partitions.bin".into(), octets: table(), adresse: None },
        ];
        let mut p = planifier(f).unwrap();
        assert_eq!(p.puce.as_deref(), Some("ESP32"));
        assert_eq!(p.parts.iter().map(|x| x.adresse).collect::<Vec<_>>(), vec![0x1000, 0x8000, 0x10000]);
        assert!(p.nvs_trouvee);
        poser_nvs(&mut p, vec![0xAB; 0x5000]).unwrap();
        assert_eq!(p.parts[2].adresse, 0x9000);
        // une appli dont le nom contient « nvs » reste une appli ; une partie posée sur la NVS est refusée, jamais écrasée
        let mut p = planifier(vec![Fichier { nom: "nvslire.ino.bin".into(), octets: image(0, 300_000), adresse: None }]).unwrap();
        assert_eq!(p.parts[0].adresse, 0x10000);
        poser_nvs(&mut p, vec![0xAB; 0x5000]).unwrap();
        let mut p = planifier(vec![Fichier { nom: "a.bin".into(), octets: image(0, 300_000), adresse: Some(0x9000) }]).unwrap();
        assert!(poser_nvs(&mut p, vec![0xAB; 0x5000]).is_err());
    }

    #[test]
    fn image_complete_s3() {
        let mut m = vec![0xFFu8; 4 << 20];
        m[..25_000].copy_from_slice(&image(9, 25_000));
        m[0x8000..0x8000 + 3072].copy_from_slice(&table());
        m[0x10000..0x10000 + 50_000].fill(0x22);
        let mut p = planifier(vec![Fichier { nom: "x.ino.merged.bin".into(), octets: m, adresse: None }]).unwrap();
        assert_eq!(p.puce.as_deref(), Some("ESP32-S3"));
        assert_eq!(p.parts[0].octets.len(), 0x10000 + 53_248);
        poser_nvs(&mut p, vec![0xAB; 0x5000]).unwrap();
        assert_eq!(p.parts.len(), 1);
        assert_eq!(p.parts[0].octets[0x9000], 0xAB);
        assert!(planifier(vec![Fichier { nom: "a.bin".into(), octets: vec![1; 0x20000], adresse: Some(0x1000) }, Fichier { nom: "b.bin".into(), octets: vec![1; 10], adresse: Some(0x8000) }]).is_err());
    }
}
