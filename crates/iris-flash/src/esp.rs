//! ESP32 (et S2, S3, C3…) : le chargeur de la ROM par le fil série, comme esptool en mode ROM (sans « stub ») :
//! reset en mode téléchargement par DTR/RTS, SYNC, puce, débit, SPI_ATTACH, FLASH_BEGIN/DATA par blocs de 1 Ko, MD5, reset.

use crate::formats::{hex, md5};
use crate::io::{Fil, Port, R};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub const SYNC: u8 = 0x08;
pub const LIRE_REG: u8 = 0x0A;
pub const FLASH_BEGIN: u8 = 0x02;
pub const FLASH_DATA: u8 = 0x03;
pub const FLASH_END: u8 = 0x04;
pub const SPI_SET_PARAMS: u8 = 0x0B;
pub const SPI_ATTACH: u8 = 0x0D;
pub const CHANGE_BAUDRATE: u8 = 0x0F;
pub const SPI_FLASH_MD5: u8 = 0x13;
pub const GET_SECURITY_INFO: u8 = 0x14;
pub const BLOC: usize = 0x400;
pub const MAGIC_REG: u32 = 0x4000_1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reset {
    /// un pont USB-série (CP210x, CH340…) câblé comme sur les cartes de développement : DTR → IO0, RTS → EN
    Classique,
    /// l'USB intégré des ESP32-S3/C3 (USB-Serial-JTAG, 303a:1001)
    UsbJtag,
    /// rien : la carte est déjà en mode téléchargement (BOOT tenu en appuyant sur RESET)
    Aucun,
}

#[derive(Clone, Debug)]
pub struct Reglages {
    /// débit pendant l'écriture (115200 = pas de changement) ; ignoré en USB-Serial-JTAG
    pub debit: u32,
    pub reset: Reset,
    /// taille de la mémoire flash annoncée à la ROM (0 = 4 Mo)
    pub taille_flash: u32,
    pub verifier: bool,
    pub redemarrer: bool,
}

impl Default for Reglages {
    fn default() -> Self { Reglages { debit: 460_800, reset: Reset::Classique, taille_flash: 0, verifier: true, redemarrer: true } }
}

#[derive(Clone, Debug)]
pub struct Part { pub adresse: u32, pub octets: Vec<u8>, pub nom: String }

// ─── SLIP ───
pub fn slip(o: &[u8]) -> Vec<u8> {
    let mut s = Vec::with_capacity(o.len() + 8);
    s.push(0xC0);
    for &b in o {
        match b { 0xC0 => s.extend_from_slice(&[0xDB, 0xDC]), 0xDB => s.extend_from_slice(&[0xDB, 0xDD]), b => s.push(b) }
    }
    s.push(0xC0);
    s
}

/// La première trame SLIP complète du tampon : (trame décodée, octets consommés). Ce qui précède le premier 0xC0 est jeté.
pub fn trame(t: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut i = t.iter().position(|b| *b == 0xC0)?;
    loop {
        let fin = i + 1 + t[i + 1..].iter().position(|b| *b == 0xC0)?;
        if fin == i + 1 { i = fin; continue; } // deux 0xC0 de suite : le second ouvre la trame
        let mut o = Vec::with_capacity(fin - i);
        let mut k = i + 1;
        while k < fin {
            if t[k] == 0xDB && k + 1 < fin {
                o.push(match t[k + 1] { 0xDC => 0xC0, 0xDD => 0xDB, x => x });
                k += 2;
            } else { o.push(t[k]); k += 1; }
        }
        return Some((o, fin + 1));
    }
}

pub fn somme(o: &[u8]) -> u32 { o.iter().fold(0xEFu8, |s, b| s ^ b) as u32 }

pub fn paquet(op: u8, data: &[u8], chk: u32) -> Vec<u8> {
    let mut p = vec![0u8, op];
    p.extend_from_slice(&(data.len() as u16).to_le_bytes());
    p.extend_from_slice(&chk.to_le_bytes());
    p.extend_from_slice(data);
    p
}

fn mots(m: &[u32]) -> Vec<u8> { m.iter().flat_map(|x| x.to_le_bytes()).collect() }

pub struct Esp { pub fil: Fil, pub puce: String }

impl Esp {
    pub fn new(port: Port) -> Esp { Esp { fil: Fil::new(port), puce: String::new() } }
    fn port(&self) -> &Port { &self.fil.port }

    /// Envoie une commande et attend SA réponse : (valeur, données).
    pub async fn commande(&mut self, op: u8, data: &[u8], chk: u32, delai_ms: u32) -> R<Option<(u32, Vec<u8>)>> {
        self.port().ecrire(&slip(&paquet(op, data, chk))).await?;
        let debut = self.port().heure().await?;
        loop {
            let reste = (delai_ms as u64).saturating_sub(self.port().heure().await? - debut);
            if reste == 0 { return Ok(None); }
            let Some(t) = self.fil.attendre_que(reste as u32, trame).await? else { return Ok(None) };
            if t.len() >= 8 && t[0] == 1 && t[1] == op {
                let val = u32::from_le_bytes([t[4], t[5], t[6], t[7]]);
                return Ok(Some((val, t[8..].to_vec())));
            }
        }
    }

    /// Une commande dont l'état doit être bon ; `n` = octets de données attendus avant l'état.
    pub async fn verifiee(&mut self, quoi: &str, op: u8, data: &[u8], chk: u32, n: usize, delai_ms: u32) -> R<(u32, Vec<u8>)> {
        let (v, d) = self.commande(op, data, chk, delai_ms).await?.ok_or_else(|| format!("{quoi} : pas de réponse de la carte"))?;
        if d.len() < n + 2 {
            if d.len() >= 2 && d[0] != 0 { return Err(format!("{quoi} : refusé ({:02x} {:02x})", d[0], d[1])); }
            return Err(format!("{quoi} : réponse trop courte"));
        }
        if d[n] != 0 { return Err(format!("{quoi} : refusé ({:02x} {:02x})", d[n], d[n + 1])); }
        Ok((v, d[..n].to_vec()))
    }

    pub async fn reset_telechargement(&mut self, r: Reset, long: bool) -> R<()> {
        let p = self.port().clone();
        match r {
            Reset::Aucun => {}
            Reset::Classique => {
                p.signaux(false, true).await?;       // IO0 haut, EN bas : en reset
                p.attendre(100).await?;
                p.signaux(true, false).await?;       // IO0 bas, EN haut : démarre en téléchargement
                p.attendre(if long { 550 } else { 50 }).await?;
                p.signaux(false, false).await?;      // IO0 relâché
            }
            Reset::UsbJtag => {
                p.signaux(false, false).await?;
                p.attendre(100).await?;
                p.signaux(true, false).await?;
                p.attendre(100).await?;
                p.signaux(false, true).await?;
                p.attendre(100).await?;
                p.signaux(false, false).await?;
            }
        }
        Ok(())
    }

    pub async fn reset_normal(&mut self, r: Reset) -> R<()> {
        let p = self.port().clone();
        p.signaux(false, true).await?;
        p.attendre(if r == Reset::UsbJtag { 200 } else { 100 }).await?;
        p.signaux(false, false).await?;
        if r == Reset::UsbJtag { p.attendre(200).await?; }
        Ok(())
    }

    pub async fn connecter(&mut self, r: Reset) -> R<()> {
        let mut data = vec![0x07, 0x07, 0x12, 0x20];
        data.extend_from_slice(&[0x55; 32]);
        for essai in 0..6 {
            self.reset_telechargement(r, essai % 2 == 1).await?;
            self.fil.vider().await?;
            for _ in 0..5 {
                if self.commande(SYNC, &data, 0, 100).await?.is_some() {
                    self.fil.ecouter(100).await?; // la ROM répond 8 fois à un SYNC
                    return Ok(());
                }
            }
            if r == Reset::Aucun && essai >= 1 { break; }
        }
        Err("la carte ne répond pas : est-elle en mode téléchargement ? (tenir BOOT, appuyer sur RESET, relâcher BOOT)".into())
    }

    pub async fn lire_reg(&mut self, adr: u32) -> R<u32> { Ok(self.verifiee("lire un registre", LIRE_REG, &adr.to_le_bytes(), 0, 0, 1000).await?.0) }

    pub async fn quelle_puce(&mut self) -> R<String> {
        let m = self.lire_reg(MAGIC_REG).await?;
        let p = match m {
            0x00F0_1D83 => "ESP32".to_string(),
            0x0000_07C6 => "ESP32-S2".to_string(),
            _ => match self.verifiee("lire la puce", GET_SECURITY_INFO, &[], 0, 20, 1000).await {
                Ok((_, d)) => match u32::from_le_bytes([d[12], d[13], d[14], d[15]]) {
                    9 => "ESP32-S3".into(), 5 => "ESP32-C3".into(), 12 => "ESP32-C2".into(), 13 => "ESP32-C6".into(),
                    16 => "ESP32-H2".into(), 18 => "ESP32-P4".into(), x => format!("ESP (puce n° {x})"),
                },
                Err(_) => format!("ESP inconnu (0x{m:08x})"),
            },
        };
        self.puce = p.clone();
        Ok(p)
    }

    /// L'adresse MAC (ESP32 classique seulement : les efuses de la ROM).
    pub async fn mac(&mut self) -> R<Option<String>> {
        if self.puce != "ESP32" { return Ok(None); }
        let (m0, m1) = (self.lire_reg(0x3FF5_A004).await?, self.lire_reg(0x3FF5_A008).await?);
        let mut o = m1.to_be_bytes().to_vec();
        o.extend_from_slice(&m0.to_be_bytes());
        Ok(Some(o[2..].iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")))
    }

    pub async fn ecrire_part(&mut self, p: &Part, verifier: bool, fait: &mut u64, total: u64) -> R<()> {
        let mut o = p.octets.clone();
        while o.len() % 4 != 0 { o.push(0xFF); }
        let n = o.len().div_ceil(BLOC);
        let mut debut = vec![o.len() as u32, n as u32, BLOC as u32, p.adresse];
        if self.puce != "ESP32" { debut.push(0); }
        let delai = 3_000u64.max(30_000 * o.len() as u64 / 1_000_000 + 1_000) as u32;
        self.port().etape(format!("effacer {} (0x{:x}, {} Ko)", p.nom, p.adresse, o.len() / 1024));
        self.verifiee("commencer l'écriture", FLASH_BEGIN, &mots(&debut), 0, 0, delai).await?;
        self.port().etape(format!("écrire {}", p.nom));
        for (seq, b) in o.chunks(BLOC).enumerate() {
            let mut bloc = b.to_vec();
            bloc.resize(BLOC, 0xFF);
            let mut data = mots(&[BLOC as u32, seq as u32, 0, 0]);
            data.extend_from_slice(&bloc);
            let mut essais = 3;
            loop {
                match self.verifiee(&format!("écrire le bloc {seq}"), FLASH_DATA, &data, somme(&bloc), 0, 3_000).await {
                    Ok(_) => break,
                    Err(e) if essais > 1 => { essais -= 1; self.port().dire(format!("{e}, j'essaie encore")); }
                    Err(e) => return Err(e),
                }
            }
            *fait += b.len() as u64;
            self.port().progres(*fait, total);
        }
        if verifier {
            let delai = 3_000u64.max(8_000 * o.len() as u64 / 1_000_000 + 1_000) as u32;
            let (_, d) = self.verifiee("vérifier (MD5)", SPI_FLASH_MD5, &mots(&[p.adresse, o.len() as u32, 0, 0]), 0, 32, delai).await?;
            let lu = String::from_utf8_lossy(&d).to_lowercase();
            let attendu = hex(&md5(&o));
            if lu != attendu { return Err(format!("{} : la carte a {lu}, j'attendais {attendu} (écriture abîmée)", p.nom)); }
            self.port().dire(format!("{} vérifié (MD5 {attendu})", p.nom));
        }
        Ok(())
    }
}

/// Tout : se relier, reconnaître la puce, écrire les parties, vérifier, redémarrer. Rend un résumé.
pub async fn flasher(port: Port, r: Reglages, parts: Vec<Part>, puce_attendue: Option<String>) -> R<String> {
    let mut e = Esp::new(port.clone());
    port.etape("se relier à la ROM de l'ESP");
    e.connecter(r.reset).await?;
    let puce = e.quelle_puce().await?;
    let mac = e.mac().await?;
    port.dire(format!("puce : {puce}{}", mac.as_ref().map(|m| format!(" · MAC {m}")).unwrap_or_default()));
    if let Some(a) = &puce_attendue {
        if !a.is_empty() && *a != puce { return Err(format!("ce firmware est pour {a}, la carte est un {puce} : rien écrit")); }
    }
    if r.reset != Reset::UsbJtag && r.debit != 115_200 {
        port.etape(format!("passer à {} bauds", r.debit));
        if e.commande(CHANGE_BAUDRATE, &mots(&[r.debit, 0]), 0, 1000).await?.is_some() {
            port.debit(r.debit).await?;
            port.attendre(50).await?;
            e.fil.vider().await?;
        } else { port.dire("la carte garde 115200 bauds"); }
    }
    e.verifiee("relier la mémoire flash", SPI_ATTACH, &[0; 8], 0, 0, 3000).await?;
    let taille = if r.taille_flash == 0 { 4 << 20 } else { r.taille_flash };
    e.verifiee("régler la mémoire flash", SPI_SET_PARAMS, &mots(&[0, taille, 64 * 1024, 4096, 256, 0xFFFF]), 0, 0, 3000).await?;
    let total: u64 = parts.iter().map(|p| p.octets.len() as u64).sum();
    let mut fait = 0;
    for p in &parts { e.ecrire_part(p, r.verifier, &mut fait, total).await?; }
    if r.redemarrer { port.etape("redémarrer la carte"); e.reset_normal(r.reset).await?; }
    Ok(format!("{puce} : {} partie(s), {} Ko écrits{}", parts.len(), total / 1024, if r.verifier { ", vérifiés" } else { "" }))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::io::banc::{executer, Appareil};
    use crate::io::{Reponse, Requete, Tache};

    /// Une fausse ROM d'ESP32 (d'après esptool) : SLIP, SYNC, registres, FLASH_*, MD5, débit.
    pub struct FausseRom { pub puce: &'static str, pub flash: Vec<u8>, entree: Vec<u8>, sortie: Vec<u8>, en_boot: bool, signaux: Vec<(bool, bool)>, pub debit: u32, debit_rom: u32, ecrit: (u32, u32, u32), pub blocs_abimes: u32 }
    impl FausseRom {
        pub fn new(puce: &'static str) -> Self { FausseRom { puce, flash: vec![0xFF; 4 << 20], entree: vec![], sortie: vec![], en_boot: false, signaux: vec![], debit: 115200, debit_rom: 115200, ecrit: (0, 0, 0), blocs_abimes: 0 } }
        fn repondre(&mut self, op: u8, val: u32, data: &[u8], ok: bool) {
            let mut d = data.to_vec();
            d.extend_from_slice(if ok { &[0, 0, 0, 0] } else { &[1, 0x07, 0, 0] });
            let mut p = vec![1, op];
            p.extend_from_slice(&(d.len() as u16).to_le_bytes());
            p.extend_from_slice(&val.to_le_bytes());
            p.extend_from_slice(&d);
            self.sortie.extend_from_slice(&slip(&p));
        }
        fn commande(&mut self, t: &[u8]) {
            let (op, n, chk) = (t[1], u16::from_le_bytes([t[2], t[3]]) as usize, u32::from_le_bytes([t[4], t[5], t[6], t[7]]));
            let d = &t[8..8 + n];
            let mot = |i: usize| u32::from_le_bytes([d[4 * i], d[4 * i + 1], d[4 * i + 2], d[4 * i + 3]]);
            match op {
                SYNC => { for _ in 0..8 { self.repondre(op, 0x20120707, &[], true); } }
                LIRE_REG => {
                    let v = match (mot(0), self.puce) { (MAGIC_REG, "ESP32") => 0x00F01D83, (MAGIC_REG, _) => 0x12345678, (0x3FF5_A004, _) => 0xAABBCCDD, (0x3FF5_A008, _) => 0x0000_1122, _ => 0 };
                    self.repondre(op, v, &[], true);
                }
                GET_SECURITY_INFO => { if self.puce == "ESP32" { self.repondre(op, 0, &[], false) } else { let mut x = vec![0u8; 20]; x[12] = 9; self.repondre(op, 0, &x, true) } }
                SPI_ATTACH | SPI_SET_PARAMS => self.repondre(op, 0, &[], true),
                CHANGE_BAUDRATE => { self.repondre(op, 0, &[], true); self.debit_rom = mot(0); }
                FLASH_BEGIN => {
                    let attendu = if self.puce == "ESP32" { 16 } else { 20 };
                    if n != attendu { self.repondre(op, 0, &[], false); return; }
                    let (taille, adr) = (mot(0), mot(3));
                    for x in &mut self.flash[adr as usize..(adr + taille) as usize] { *x = 0xFF; }
                    self.ecrit = (adr, 0, mot(1));
                    self.repondre(op, 0, &[], true);
                }
                FLASH_DATA => {
                    let (l, seq) = (mot(0) as usize, mot(1));
                    let bloc = &d[16..16 + l];
                    let mut ok = somme(bloc) == chk && seq == self.ecrit.1;
                    if ok && self.blocs_abimes > 0 { self.blocs_abimes -= 1; ok = false; }
                    if ok {
                        let a = self.ecrit.0 as usize + seq as usize * BLOC;
                        self.flash[a..a + l].copy_from_slice(bloc);
                        self.ecrit.1 += 1;
                    }
                    self.repondre(op, 0, &[], ok);
                }
                SPI_FLASH_MD5 => { let (a, l) = (mot(0) as usize, mot(1) as usize); let h = hex(&md5(&self.flash[a..a + l])); self.repondre(op, 0, h.as_bytes(), true); }
                _ => self.repondre(op, 0, &[], false),
            }
        }
    }
    impl Appareil for FausseRom {
        fn traiter(&mut self, r: &Requete, _h: &mut u64) -> Reponse {
            match r {
                Requete::Signaux { dtr, rts } => {
                    self.signaux.push((*dtr, *rts));
                    // EN qui remonte pendant que IO0 est bas = démarrage en téléchargement ; EN qui remonte avec IO0 haut = le programme
                    let n = self.signaux.len();
                    if n >= 2 && self.signaux[n - 2].1 && !rts { self.en_boot = *dtr; self.debit_rom = 115200; }
                    Reponse::Ok
                }
                Requete::Ecrire(o) => {
                    if !self.en_boot || self.debit != self.debit_rom { return Reponse::Ok; } // un programme ou un mauvais débit : rien compris
                    self.entree.extend_from_slice(o);
                    while let Some((t, k)) = trame(&self.entree) { self.entree.drain(..k); if t.len() >= 8 && t[0] == 0 { self.commande(&t); } }
                    Reponse::Ok
                }
                Requete::Lire { max, .. } => { let n = (*max as usize).min(self.sortie.len()); Reponse::Octets(self.sortie.drain(..n).collect()) }
                Requete::Vider => { self.sortie.clear(); Reponse::Ok }
                Requete::Debit(b) => { self.debit = *b; Reponse::Ok }
                _ => Reponse::Erreur("pas un fil série".into()),
            }
        }
    }

    fn parts() -> Vec<Part> {
        let app: Vec<u8> = (0..70_001u32).map(|x| (x * 7 + x / 300) as u8).collect();
        vec![Part { adresse: 0x1000, octets: vec![0xE9; 3000], nom: "chargeur".into() }, Part { adresse: 0x10000, octets: app, nom: "appli".into() }]
    }

    #[test]
    fn flasher_un_esp32() {
        let mut rom = FausseRom::new("ESP32");
        rom.blocs_abimes = 2;
        let p = parts();
        let (r, j) = executer(Tache::new({ let p = p.clone(); move |port| async move { flasher(port, Reglages::default(), p, Some("ESP32".into())).await } }), &mut rom);
        assert!(r.is_ok(), "{r:?} {j:?}");
        assert_eq!(&rom.flash[0x10000..0x10000 + 70_001], &p[1].octets[..]);
        assert_eq!(&rom.flash[0x1000..0x1000 + 3000], &p[0].octets[..]);
        assert_eq!(rom.debit, 460_800);
        assert!(j.iter().any(|l| l.contains("MAC 11:22:aa:bb:cc:dd")), "{j:?}");
    }

    #[test]
    fn mauvaise_puce_et_s3() {
        let mut rom = FausseRom::new("ESP32-S3");
        let (r, _) = executer(Tache::new(|port| async move { flasher(port, Reglages::default(), parts(), Some("ESP32".into())).await }), &mut rom);
        assert!(r.unwrap_err().contains("ESP32-S3"));
        let mut rom = FausseRom::new("ESP32-S3");
        let (r, _) = executer(Tache::new(|port| async move { flasher(port, Reglages::default(), parts(), None).await }), &mut rom);
        assert!(r.is_ok(), "{r:?}");
    }

    #[test]
    fn slip_echappe() {
        let o = [1, 0xC0, 2, 0xDB, 3];
        let s = slip(&o);
        assert_eq!(s, vec![0xC0, 1, 0xDB, 0xDC, 2, 0xDB, 0xDD, 3, 0xC0]);
        let mut t = vec![0x55, 0xC0];
        t.extend_from_slice(&s);
        assert_eq!(trame(&t).unwrap(), (o.to_vec(), t.len()));
    }
}
