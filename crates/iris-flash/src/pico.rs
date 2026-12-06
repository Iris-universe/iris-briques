//! Raspberry Pi Pico (RP2040) et Pico 2 (RP2350) en mode BOOTSEL : l'interface PICOBOOT (WebUSB), comme picotool.
//! Chaque commande = 32 octets sur le point de sortie, puis les données éventuelles, puis un accusé vide dans l'autre sens.
//! (L'autre voie, sans WebUSB : déposer le .uf2 sur le lecteur RPI-RP2, se fait dans la page avec l'accès aux fichiers.)

use crate::formats::{famille_nom, Uf2, UF2_ABSOLU, UF2_RP2040, UF2_RP2350_ARM_S, UF2_RP2350_RISCV};
use crate::io::{Port, R};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const MAGIC: u32 = 0x431f_d10b;
pub const EXCLUSIVE_ACCESS: u8 = 0x01;
pub const REBOOT: u8 = 0x02;
pub const FLASH_ERASE: u8 = 0x03;
pub const READ: u8 = 0x84;
pub const WRITE: u8 = 0x05;
pub const EXIT_XIP: u8 = 0x06;
pub const ENTER_CMD_XIP: u8 = 0x07;
pub const REBOOT2: u8 = 0x0a;
pub const IF_RESET: u8 = 0x41;
pub const FLASH: u32 = 0x1000_0000;
pub const SECTEUR: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Puce { Rp2040, Rp2350 }

#[derive(Clone, Debug)]
pub struct Reglages { pub puce: Puce, pub interface: u8, pub ep_sortie: u8, pub ep_entree: u8, pub verifier: bool, pub redemarrer: bool }

impl Reglages {
    /// d'après l'identifiant USB du mode BOOTSEL : 2e8a:0003 = RP2040, 2e8a:000f = RP2350
    pub fn depuis_pid(pid: u16, interface: u8, ep_sortie: u8, ep_entree: u8) -> Option<Reglages> {
        let puce = match pid { 0x0003 => Puce::Rp2040, 0x000f => Puce::Rp2350, _ => return None };
        Some(Reglages { puce, interface, ep_sortie, ep_entree, verifier: true, redemarrer: true })
    }
}

/// Les 32 octets d'une commande.
pub fn commande(jeton: u32, id: u8, args: &[u8], longueur: u32) -> [u8; 32] {
    let mut c = [0u8; 32];
    c[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    c[4..8].copy_from_slice(&jeton.to_le_bytes());
    c[8] = id;
    c[9] = args.len() as u8;
    c[12..16].copy_from_slice(&longueur.to_le_bytes());
    c[16..16 + args.len()].copy_from_slice(args);
    c
}

fn mots(m: &[u32]) -> Vec<u8> { m.iter().flat_map(|x| x.to_le_bytes()).collect() }

pub struct Picoboot { pub port: Port, pub r: Reglages, jeton: u32 }

impl Picoboot {
    pub fn new(port: Port, r: Reglages) -> Self { Picoboot { port, r, jeton: 1 } }

    /// Une commande ; `sortie` = les données à envoyer (commandes en sortie), `entree` = combien en lire (commandes en entrée).
    pub async fn cmd(&mut self, id: u8, args: &[u8], sortie: &[u8], entree: u32) -> R<Vec<u8>> {
        let lg = if id & 0x80 != 0 { entree } else { sortie.len() as u32 };
        let c = commande(self.jeton, id, args, lg);
        self.jeton = self.jeton.wrapping_add(1);
        let (o, i) = (self.r.ep_sortie, self.r.ep_entree);
        self.port.usb_envoyer(o, &c).await?;
        let mut recu = Vec::new();
        if lg > 0 {
            if id & 0x80 != 0 {
                while recu.len() < lg as usize {
                    let x = self.port.usb_recevoir(i, lg - recu.len() as u32).await?;
                    if x.is_empty() { return Err(format!("commande {id:#x} : données incomplètes")); }
                    recu.extend_from_slice(&x);
                }
            } else {
                self.port.usb_envoyer(o, sortie).await?;
            }
        }
        if id & 0x80 != 0 { self.port.usb_envoyer(o, &[]).await?; } else { self.port.usb_recevoir(i, 64).await?; }
        Ok(recu)
    }

    pub async fn preparer(&mut self) -> R<()> {
        self.port.usb_controle_sortie(true, IF_RESET, 0, self.r.interface as u16, &[]).await?;
        self.cmd(EXCLUSIVE_ACCESS, &[1], &[], 0).await?;
        self.cmd(EXIT_XIP, &[], &[], 0).await?;
        Ok(())
    }

    pub async fn effacer(&mut self, adr: u32, n: u32) -> R<()> { self.cmd(FLASH_ERASE, &mots(&[adr, n]), &[], 0).await.map(|_| ()) }
    pub async fn ecrire(&mut self, adr: u32, o: &[u8]) -> R<()> { self.cmd(WRITE, &mots(&[adr, o.len() as u32]), o, 0).await.map(|_| ()) }
    pub async fn lire(&mut self, adr: u32, n: u32) -> R<Vec<u8>> { self.cmd(READ, &mots(&[adr, n]), &[], n).await }

    pub async fn redemarrer(&mut self) -> R<()> {
        match self.r.puce {
            Puce::Rp2040 => self.cmd(REBOOT, &mots(&[0, 0x2004_2000, 500]), &[], 0).await?,
            Puce::Rp2350 => self.cmd(REBOOT2, &mots(&[0, 500, 0, 0]), &[], 0).await?,
        };
        Ok(())
    }
}

pub fn famille_ok(puce: Puce, f: Option<u32>) -> Result<(), String> {
    match (puce, f) {
        (_, None) => Ok(()),
        (Puce::Rp2040, Some(UF2_RP2040)) => Ok(()),
        (Puce::Rp2350, Some(UF2_RP2350_ARM_S | UF2_RP2350_RISCV | UF2_ABSOLU)) => Ok(()),
        (p, Some(f)) => Err(format!("ce .uf2 est pour {}, la carte est un {:?} : rien écrit", famille_nom(f), p)),
    }
}

pub async fn flasher(port: Port, r: Reglages, u: Uf2) -> R<String> {
    famille_ok(r.puce, u.famille)?;
    let secteurs: Vec<(u32, Vec<u8>)> = u.secteurs(SECTEUR).into_iter().filter(|s| (FLASH..FLASH + (16 << 20)).contains(&s.0)).collect();
    if secteurs.is_empty() { return Err("ce .uf2 n'a rien pour la mémoire flash".into()); }
    let mut p = Picoboot::new(port.clone(), r.clone());
    port.etape("prendre la main sur le Pico (BOOTSEL)");
    p.preparer().await?;
    let total = (secteurs.len() as u64) * SECTEUR as u64 * if r.verifier { 2 } else { 1 };
    let mut fait = 0;
    port.etape(format!("écrire {} Ko", secteurs.len() * 4));
    for (a, o) in &secteurs {
        p.effacer(*a, SECTEUR).await?;
        p.ecrire(*a, o).await?;
        fait += SECTEUR as u64;
        port.progres(fait, total);
    }
    if r.verifier {
        port.etape("relire et comparer");
        if r.puce == Puce::Rp2040 { p.cmd(ENTER_CMD_XIP, &[], &[], 0).await?; }
        for (a, o) in &secteurs {
            let l = p.lire(*a, SECTEUR).await?;
            if l != *o { return Err(format!("relu différent à 0x{a:08x} : écriture abîmée")); }
            fait += SECTEUR as u64;
            port.progres(fait, total);
        }
        port.dire("tout relu : identique");
    }
    if r.redemarrer { port.etape("redémarrer le Pico"); p.redemarrer().await?; }
    Ok(format!("{:?} : {} Ko écrits{}", r.puce, secteurs.len() * 4, if r.verifier { ", relus" } else { "" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::{uf2, uf2_ecrire};
    use crate::io::banc::{executer, Appareil};
    use crate::io::{Reponse, Requete, Tache};
    use alloc::vec;

    /// Un faux bootrom RP2040 (d'après picoboot.h) : exige la marque, le jeton, l'effacement avant écriture, l'accusé.
    struct FauxPico { flash: Vec<u8>, attente: Option<[u8; 32]>, accuse: Option<bool>, sortie: Vec<u8>, efface: Vec<bool>, pub reboot: bool, exclusif: bool }
    impl Appareil for FauxPico {
        fn traiter(&mut self, r: &Requete, _: &mut u64) -> Reponse {
            let mot = |c: &[u8], i: usize| u32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
            match r {
                Requete::UsbControle { requete: IF_RESET, interface: true, .. } => { self.attente = None; Reponse::Ok }
                Requete::UsbEnvoyer { ep: 1, donnees } => {
                    if let Some(c) = self.attente.take() {
                        // les données d'une écriture
                        let (a, n) = (mot(&c, 16), mot(&c, 20));
                        if donnees.len() != n as usize { return Reponse::Erreur("longueur".into()); }
                        let i = (a - FLASH) as usize;
                        for k in 0..n as usize { if !self.efface[(i + k) / 4096] { return Reponse::Erreur("écrit sans effacer".into()); } }
                        self.flash[i..i + n as usize].copy_from_slice(donnees);
                        self.accuse = Some(false);
                        return Reponse::Ok;
                    }
                    if donnees.is_empty() { return if self.accuse.take() == Some(true) { Reponse::Ok } else { Reponse::Erreur("accusé inattendu".into()) }; }
                    let c: [u8; 32] = donnees[..].try_into().unwrap();
                    assert_eq!(mot(&c, 0), MAGIC);
                    let id = c[8];
                    match id {
                        EXCLUSIVE_ACCESS => { self.exclusif = c[16] == 1; self.accuse = Some(false); }
                        EXIT_XIP | ENTER_CMD_XIP => self.accuse = Some(false),
                        FLASH_ERASE => {
                            assert!(self.exclusif);
                            let (a, n) = (mot(&c, 16), mot(&c, 20));
                            assert!(a % 4096 == 0 && n % 4096 == 0);
                            let i = (a - FLASH) as usize;
                            self.flash[i..i + n as usize].fill(0xFF);
                            for s in i / 4096..(i + n as usize) / 4096 { self.efface[s] = true; }
                            self.accuse = Some(false);
                        }
                        WRITE => { self.attente = Some(c); }
                        READ => { let (a, n) = (mot(&c, 16), mot(&c, 20)); let i = (a - FLASH) as usize; self.sortie = self.flash[i..i + n as usize].to_vec(); self.accuse = Some(true); }
                        REBOOT => { assert_eq!(mot(&c, 20), 0x2004_2000); self.reboot = true; self.accuse = Some(false); }
                        _ => return Reponse::Erreur("commande inconnue".into()),
                    }
                    Reponse::Ok
                }
                Requete::UsbRecevoir { ep: 2, longueur } => {
                    if !self.sortie.is_empty() { let n = (*longueur as usize).min(self.sortie.len()).min(64 * 64); return Reponse::Octets(self.sortie.drain(..n).collect()); }
                    if self.accuse.take() == Some(false) { Reponse::Octets(vec![]) } else { Reponse::Erreur("rien à recevoir".into()) }
                }
                _ => Reponse::Erreur(format!("{r:?}")),
            }
        }
    }

    #[test]
    fn flasher_un_pico() {
        let prog: Vec<u8> = (0..10_000u32).map(|x| (x ^ (x >> 7)) as u8).collect();
        let f = uf2_ecrire(FLASH + 0x1000, &prog, UF2_RP2040);
        let mut d = FauxPico { flash: vec![0; 64 * 1024], attente: None, accuse: None, sortie: vec![], efface: vec![false; 16], reboot: false, exclusif: false };
        let r = Reglages::depuis_pid(0x0003, 1, 1, 2).unwrap();
        let (res, j) = executer(Tache::new(move |port| async move { flasher(port, r, uf2(&f).unwrap()).await }), &mut d);
        assert!(res.is_ok(), "{res:?} {j:?}");
        assert_eq!(&d.flash[0x1000..0x1000 + 10_000], &prog[..]);
        assert!(d.reboot);
        let r = Reglages::depuis_pid(0x000f, 1, 1, 2).unwrap();
        assert!(famille_ok(r.puce, Some(UF2_RP2040)).is_err());
    }
}
