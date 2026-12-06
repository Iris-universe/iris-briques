//! AVR : trois façons de flasher un .hex.
//! - **STK500 v1** (fil série) : le chargeur optiboot d'un Arduino Uno/Nano/Pro Mini, comme `avrdude -c arduino` ;
//! - **USBasp** (WebUSB, 16c0:05dc) : un programmateur ISP sur les broches SPI (ATtiny, ATmega nus), comme `avrdude -c usbasp` ;
//! - **micronucleus** (WebUSB, 16d0:0753) : le chargeur USB du Digispark ATtiny85, comme `micronucleus --run`.

use crate::io::{Fil, Port, R};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Une puce AVR connue : (signature, nom, taille de page, taille de la flash).
pub const PUCES: &[([u8; 3], &str, u32, u32)] = &[
    ([0x1e, 0x95, 0x0f], "ATmega328P", 128, 32768),
    ([0x1e, 0x95, 0x14], "ATmega328", 128, 32768),
    ([0x1e, 0x95, 0x16], "ATmega328PB", 128, 32768),
    ([0x1e, 0x95, 0x87], "ATmega32U4", 128, 32768),
    ([0x1e, 0x94, 0x06], "ATmega168", 128, 16384),
    ([0x1e, 0x94, 0x0b], "ATmega168P", 128, 16384),
    ([0x1e, 0x93, 0x07], "ATmega8", 64, 8192),
    ([0x1e, 0x98, 0x01], "ATmega2560", 256, 262144),
    ([0x1e, 0x93, 0x0b], "ATtiny85", 64, 8192),
    ([0x1e, 0x92, 0x06], "ATtiny45", 64, 4096),
    ([0x1e, 0x91, 0x08], "ATtiny25", 32, 2048),
    ([0x1e, 0x93, 0x0c], "ATtiny84", 64, 8192),
    ([0x1e, 0x92, 0x07], "ATtiny44", 64, 4096),
    ([0x1e, 0x93, 0x0a], "ATmega88P", 64, 8192),
];

pub fn puce(sig: &[u8]) -> Option<(&'static str, u32, u32)> { PUCES.iter().find(|p| p.0 == sig).map(|p| (p.1, p.2, p.3)) }
fn sig_hex(s: &[u8]) -> String { s.iter().map(|b| format!("{b:02x}")).collect() }

// ───────────── STK500 v1 (optiboot) ─────────────
pub mod stk {
    pub const OK: u8 = 0x10;
    pub const INSYNC: u8 = 0x14;
    pub const EOP: u8 = 0x20;
    pub const GET_SYNC: u8 = 0x30;
    pub const ENTER_PROGMODE: u8 = 0x50;
    pub const LEAVE_PROGMODE: u8 = 0x51;
    pub const LOAD_ADDRESS: u8 = 0x55;
    pub const PROG_PAGE: u8 = 0x64;
    pub const READ_PAGE: u8 = 0x74;
    pub const READ_SIGN: u8 = 0x75;
}

pub struct Stk500 { pub fil: Fil }

impl Stk500 {
    /// envoie `c` et attend INSYNC, `n` octets, OK
    pub async fn echange(&mut self, c: &[u8], n: usize, delai: u32) -> R<Option<Vec<u8>>> {
        self.fil.port.ecrire(c).await?;
        let r = self.fil.attendre_que(delai, |t| {
            let i = t.iter().position(|b| *b == stk::INSYNC)?;
            if t.len() < i + n + 2 { return None; }
            Some((if t[i + n + 1] == stk::OK { Some(t[i + 1..i + 1 + n].to_vec()) } else { None }, i + n + 2))
        }).await?;
        Ok(r.flatten())
    }
    async fn ok(&mut self, c: &[u8], n: usize, quoi: &str) -> R<Vec<u8>> {
        self.echange(c, n, 1000).await?.ok_or_else(|| format!("{quoi} : le chargeur ne répond pas comme prévu"))
    }
    pub async fn adresse(&mut self, octet: u32) -> R<()> {
        let mot = octet / 2;
        self.ok(&[stk::LOAD_ADDRESS, mot as u8, (mot >> 8) as u8, stk::EOP], 0, "adresse").await.map(|_| ())
    }
}

pub async fn flasher_stk500(port: Port, debit: u32, image: Vec<u8>, verifier: bool) -> R<String> {
    let mut s = Stk500 { fil: Fil::new(port.clone()) };
    port.debit(debit).await?;
    port.etape("redémarrer l'Arduino dans son chargeur");
    let mut sync = false;
    for _ in 0..4 {
        port.signaux(false, false).await?;
        port.attendre(250).await?;
        port.signaux(true, true).await?;
        port.attendre(50).await?;
        s.fil.vider().await?;
        for _ in 0..8 {
            if s.echange(&[stk::GET_SYNC, stk::EOP], 0, 200).await?.is_some() { sync = true; break; }
        }
        if sync { break; }
    }
    if !sync { return Err(format!("pas de réponse du chargeur à {debit} bauds (Uno : 115200 ; vieux Nano : 57600)")); }
    let sig = s.ok(&[stk::READ_SIGN, stk::EOP], 3, "signature").await?;
    let (nom, page, taille) = puce(&sig).ok_or_else(|| format!("puce inconnue (signature {})", sig_hex(&sig)))?;
    port.dire(format!("puce : {nom}"));
    if image.len() as u32 > taille { return Err(format!("programme de {} octets : trop gros pour {nom} ({taille})", image.len())); }
    s.ok(&[stk::ENTER_PROGMODE, stk::EOP], 0, "mode programmation").await?;
    let pages: Vec<&[u8]> = image.chunks(page as usize).collect();
    let total = image.len() as u64 * if verifier { 2 } else { 1 };
    let mut fait = 0;
    port.etape(format!("écrire {} octets", image.len()));
    for (k, p) in pages.iter().enumerate() {
        let mut b = p.to_vec();
        b.resize(page as usize, 0xFF);
        s.adresse(k as u32 * page).await?;
        let mut c = vec![stk::PROG_PAGE, (page >> 8) as u8, page as u8, b'F'];
        c.extend_from_slice(&b);
        c.push(stk::EOP);
        s.ok(&c, 0, "écrire une page").await?;
        fait += p.len() as u64;
        port.progres(fait, total);
    }
    if verifier {
        port.etape("relire et comparer");
        for (k, p) in pages.iter().enumerate() {
            s.adresse(k as u32 * page).await?;
            let l = s.ok(&[stk::READ_PAGE, 0, p.len() as u8, b'F', stk::EOP], p.len(), "relire").await?;
            if l != *p { return Err(format!("relu différent à 0x{:x}", k as u32 * page)); }
            fait += p.len() as u64;
            port.progres(fait, total);
        }
        port.dire("tout relu : identique");
    }
    s.ok(&[stk::LEAVE_PROGMODE, stk::EOP], 0, "fin").await?;
    Ok(format!("{nom} : {} octets écrits{}", image.len(), if verifier { ", relus" } else { "" }))
}

// ───────────── USBasp ─────────────
pub mod usbasp {
    pub const CONNECT: u8 = 1;
    pub const DISCONNECT: u8 = 2;
    pub const TRANSMIT: u8 = 3;
    pub const READFLASH: u8 = 4;
    pub const ENABLEPROG: u8 = 5;
    pub const WRITEFLASH: u8 = 6;
    pub const SETLONGADDRESS: u8 = 9;
    pub const SETISPSCK: u8 = 10;
    pub const BLOC: usize = 200;
}

fn v_i(c: [u8; 4]) -> (u16, u16) { (u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([c[2], c[3]])) }

async fn usbasp_isp(port: &Port, c: [u8; 4]) -> R<Vec<u8>> {
    let (v, i) = v_i(c);
    port.usb_controle_entree(usbasp::TRANSMIT, v, i, 4).await
}

async fn usbasp_connecter(port: &Port) -> R<()> {
    // horloge ISP automatique (une puce neuve à 1 MHz demande une horloge lente : l'USBasp choisit)
    port.usb_controle_entree(usbasp::SETISPSCK, 0, 0, 4).await?;
    port.usb_controle_entree(usbasp::CONNECT, 0, 0, 4).await?;
    port.attendre(100).await?;
    let r = port.usb_controle_entree(usbasp::ENABLEPROG, 0, 0, 4).await?;
    if r.len() != 1 || r[0] != 0 { return Err("la puce ne répond pas sur l'ISP (câble, alimentation, cavalier « slow SCK » ?)".into()); }
    Ok(())
}

pub async fn flasher_usbasp(port: Port, image: Vec<u8>, verifier: bool) -> R<String> {
    port.etape("relier l'USBasp à la puce");
    usbasp_connecter(&port).await?;
    let mut sig = Vec::new();
    for k in 0..3u8 { sig.push(*usbasp_isp(&port, [0x30, 0, k, 0]).await?.get(3).unwrap_or(&0)); }
    let (nom, page, taille) = puce(&sig).ok_or_else(|| format!("puce inconnue (signature {})", sig_hex(&sig)))?;
    port.dire(format!("puce : {nom}"));
    if image.len() as u32 > taille { return Err(format!("programme de {} octets : trop gros pour {nom} ({taille})", image.len())); }
    port.etape("effacer la puce");
    usbasp_isp(&port, [0xAC, 0x80, 0, 0]).await?;
    port.attendre(30).await?;
    usbasp_connecter(&port).await?;
    let total = image.len() as u64 * if verifier { 2 } else { 1 };
    let mut fait = 0;
    port.etape(format!("écrire {} octets", image.len()));
    for (k, p) in image.chunks(page as usize).enumerate() {
        let adr = k as u32 * page;
        let mut b = p.to_vec();
        b.resize(page as usize, 0xFF);
        let mut premier = true;
        for (j, bloc) in b.chunks(usbasp::BLOC).enumerate() {
            let a = adr + (j * usbasp::BLOC) as u32;
            let (v, i) = v_i(a.to_le_bytes());
            port.usb_controle_entree(usbasp::SETLONGADDRESS, v, i, 4).await?;
            let c = [a as u8, (a >> 8) as u8, page as u8, (if premier { 1 } else { 0 }) + ((page & 0xF00) >> 4) as u8];
            premier = false;
            let (v, i) = v_i(c);
            port.usb_controle_sortie(false, usbasp::WRITEFLASH, v, i, bloc).await?;
        }
        fait += p.len() as u64;
        port.progres(fait, total);
    }
    if verifier {
        port.etape("relire et comparer");
        for (k, p) in image.chunks(usbasp::BLOC).enumerate() {
            let a = (k * usbasp::BLOC) as u32;
            let (v, i) = v_i(a.to_le_bytes());
            port.usb_controle_entree(usbasp::SETLONGADDRESS, v, i, 4).await?;
            let (v, i) = v_i([a as u8, (a >> 8) as u8, 0, 0]);
            let l = port.usb_controle_entree(usbasp::READFLASH, v, i, p.len() as u16).await?;
            if l != p { return Err(format!("relu différent à 0x{a:x}")); }
            fait += p.len() as u64;
            port.progres(fait, total);
        }
        port.dire("tout relu : identique");
    }
    port.usb_controle_entree(usbasp::DISCONNECT, 0, 0, 4).await?;
    Ok(format!("{nom} : {} octets écrits par ISP{}", image.len(), if verifier { ", relus" } else { "" }))
}

// ───────────── micronucleus (Digispark) ─────────────
/// Ce que dit un chargeur micronucleus v2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nucleus { pub taille: u32, pub page: u32, pub pages: u32, pub debut_chargeur: u32, pub ecriture_ms: u32, pub effacement_ms: u32 }

pub fn nucleus(info: &[u8]) -> R<Nucleus> {
    if info.len() < 6 { return Err("le Digispark ne répond pas : débranche-le puis rebranche-le (il n'écoute que 5 secondes)".into()); }
    let taille = ((info[0] as u32) << 8) + info[1] as u32;
    let page = info[2] as u32;
    if page == 0 { return Err("réponse du chargeur illisible".into()); }
    let pages = taille.div_ceil(page);
    let ecriture_ms = (info[3] & 127) as u32 + 2;
    let effacement_ms = if info[3] & 128 != 0 { ecriture_ms * pages / 4 } else { ecriture_ms * pages };
    Ok(Nucleus { taille, page, pages, debut_chargeur: pages * page, ecriture_ms, effacement_ms })
}

/// Les pages à écrire (adresse, octets), avec le vecteur de reset déplacé comme le fait micronucleus ≥ 2 côté hôte.
pub fn nucleus_pages(n: &Nucleus, prog: &[u8]) -> R<Vec<(u32, Vec<u8>)>> {
    if prog.len() as u32 > n.debut_chargeur.saturating_sub(4) { return Err(format!("programme de {} octets : la place est de {}", prog.len(), n.debut_chargeur - 4)); }
    if prog.len() < 4 { return Err("programme vide".into()); }
    let w0 = u16::from_le_bytes([prog[0], prog[1]]) as u32;
    let w1 = u16::from_le_bytes([prog[2], prog[3]]) as u32;
    let reset_utilisateur = if w0 == 0x940c { w1 } else if w0 & 0xf000 == 0xc000 { (w0 & 0x0fff) + 1 } else {
        return Err("le vecteur de reset du programme n'est pas un saut : le chargeur ne peut pas s'insérer".into());
    };
    let mut o = Vec::new();
    let mut a = 0;
    while a < n.taille {
        let mut b: Vec<u8> = (0..n.page).map(|k| *prog.get((a + k) as usize).unwrap_or(&0xFF)).collect();
        let mut donnees = (a as usize) < prog.len();
        if a == 0 {
            if n.debut_chargeur > 0x2000 {
                b[0..2].copy_from_slice(&0x940cu16.to_le_bytes());
                b[2..4].copy_from_slice(&(n.debut_chargeur as u16).to_le_bytes());
            } else {
                b[0..2].copy_from_slice(&((0xc000 | ((n.debut_chargeur / 2 - 1) & 0x0fff)) as u16).to_le_bytes());
            }
        }
        if a >= n.debut_chargeur - n.page {
            let r = n.pages * n.page - 4;
            let i = (r - a) as usize;
            if r > 0x2000 {
                b[i..i + 2].copy_from_slice(&0x940cu16.to_le_bytes());
                b[i + 2..i + 4].copy_from_slice(&(reset_utilisateur as u16).to_le_bytes());
            } else {
                b[i..i + 2].copy_from_slice(&((0xc000 | (reset_utilisateur.wrapping_sub(r / 2).wrapping_sub(1) & 0x0fff)) as u16).to_le_bytes());
            }
            donnees = true;
        }
        if donnees { o.push((a, b)); }
        a += n.page;
    }
    Ok(o)
}

pub async fn flasher_micronucleus(port: Port, version_majeure: u8, prog: Vec<u8>) -> R<String> {
    if version_majeure < 2 { return Err(format!("micronucleus v{version_majeure} : seule la v2 est prise en charge (mets à jour le chargeur)")); }
    port.etape("lire le Digispark");
    let n = nucleus(&port.usb_controle_entree(0, 0, 0, 8).await?)?;
    let pages = nucleus_pages(&n, &prog)?;
    port.dire(format!("micronucleus : {} octets libres, pages de {}", n.debut_chargeur - 4, n.page));
    port.etape("effacer");
    let _ = port.usb_controle_sortie(false, 2, 0, 0, &[]).await; // la puce décroche parfois pendant l'effacement : normal
    port.attendre(n.effacement_ms + 50).await?;
    port.etape(format!("écrire {} octets", prog.len()));
    let total = pages.len() as u64;
    for (k, (a, b)) in pages.iter().enumerate() {
        port.usb_controle_sortie(false, 1, n.page as u16, *a as u16, &[]).await?;
        for q in b.chunks(4) {
            port.usb_controle_sortie(false, 3, u16::from_le_bytes([q[0], q[1]]), u16::from_le_bytes([q[2], q[3]]), &[]).await?;
        }
        port.attendre(n.ecriture_ms).await?;
        port.progres(k as u64 + 1, total);
    }
    port.etape("lancer le programme");
    let _ = port.usb_controle_sortie(false, 4, 0, 0, &[]).await;
    Ok(format!("Digispark : {} octets écrits, programme lancé", prog.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::banc::{executer, Appareil};
    use crate::io::{Reponse, Requete, Tache};

    /// Un faux optiboot (ATmega328P).
    struct FauxOptiboot { flash: Vec<u8>, entree: Vec<u8>, sortie: Vec<u8>, adr: usize, pret: bool, debit: u32 }
    impl Appareil for FauxOptiboot {
        fn traiter(&mut self, r: &Requete, _: &mut u64) -> Reponse {
            match r {
                Requete::Signaux { dtr: true, .. } => { self.pret = true; Reponse::Ok }
                Requete::Signaux { .. } | Requete::Vider => { if matches!(r, Requete::Vider) { self.sortie.clear(); } Reponse::Ok }
                Requete::Debit(b) => { self.debit = *b; Reponse::Ok }
                Requete::Lire { max, .. } => { let n = (*max as usize).min(self.sortie.len()); Reponse::Octets(self.sortie.drain(..n).collect()) }
                Requete::Ecrire(o) => {
                    if !self.pret || self.debit != 115200 { return Reponse::Ok; }
                    self.entree.extend_from_slice(o);
                    loop {
                        let e = &self.entree;
                        let need = match e.first() { None => break, Some(&stk::PROG_PAGE) => if e.len() >= 3 { 5 + (((e[1] as usize) << 8) | e[2] as usize) } else { break }, Some(&stk::LOAD_ADDRESS) => 4, Some(&stk::READ_PAGE) => 5, _ => 2 };
                        if e.len() < need { break; }
                        let c: Vec<u8> = self.entree.drain(..need).collect();
                        assert_eq!(*c.last().unwrap(), stk::EOP);
                        self.sortie.push(stk::INSYNC);
                        match c[0] {
                            stk::READ_SIGN => self.sortie.extend_from_slice(&[0x1e, 0x95, 0x0f]),
                            stk::LOAD_ADDRESS => self.adr = (c[1] as usize | (c[2] as usize) << 8) * 2,
                            stk::PROG_PAGE => { let n = c.len() - 5; self.flash[self.adr..self.adr + n].copy_from_slice(&c[4..4 + n]); }
                            stk::READ_PAGE => { let n = c[2] as usize; let x = self.flash[self.adr..self.adr + n].to_vec(); self.sortie.extend_from_slice(&x); }
                            _ => {}
                        }
                        self.sortie.push(stk::OK);
                    }
                    Reponse::Ok
                }
                _ => Reponse::Erreur("?".into()),
            }
        }
    }

    #[test]
    fn arduino_uno() {
        let prog: Vec<u8> = (0..1000u32).map(|x| (x * 13) as u8).collect();
        let mut d = FauxOptiboot { flash: vec![0xFF; 32768], entree: vec![], sortie: vec![0x55, 0x00], adr: 0, pret: false, debit: 0 };
        let p = prog.clone();
        let (r, j) = executer(Tache::new(move |port| async move { flasher_stk500(port, 115200, p, true).await }), &mut d);
        assert!(r.is_ok(), "{r:?} {j:?}");
        assert_eq!(&d.flash[..1000], &prog[..]);
        let mut d = FauxOptiboot { flash: vec![0xFF; 32768], entree: vec![], sortie: vec![], adr: 0, pret: false, debit: 0 };
        let (r, _) = executer(Tache::new(move |port| async move { flasher_stk500(port, 57600, vec![1, 2], true).await }), &mut d);
        assert!(r.unwrap_err().contains("57600"));
    }

    /// Un faux USBasp avec un ATtiny85.
    struct FauxUsbasp { flash: Vec<u8>, adr: usize, prog: bool }
    impl Appareil for FauxUsbasp {
        fn traiter(&mut self, r: &Requete, _: &mut u64) -> Reponse {
            let Requete::UsbControle { requete, valeur, index, donnees, longueur, .. } = r else { return Reponse::Erreur("?".into()) };
            let c = [*valeur as u8, (*valeur >> 8) as u8, *index as u8, (*index >> 8) as u8];
            match *requete {
                usbasp::ENABLEPROG => { self.prog = true; Reponse::Octets(vec![0]) }
                usbasp::TRANSMIT => {
                    assert!(self.prog);
                    match c { [0x30, 0, k, 0] => Reponse::Octets(vec![0, 0x30, 0, [0x1e, 0x93, 0x0b][k as usize]]), [0xAC, 0x80, ..] => { self.flash.fill(0xFF); self.prog = false; Reponse::Octets(vec![0; 4]) } _ => Reponse::Octets(vec![0; 4]) }
                }
                usbasp::SETLONGADDRESS => { self.adr = u32::from_le_bytes(c) as usize; Reponse::Octets(vec![0; 4]) }
                usbasp::WRITEFLASH => { assert_eq!(c[2], 64); self.flash[self.adr..self.adr + donnees.len()].copy_from_slice(donnees); Reponse::Ok }
                usbasp::READFLASH => Reponse::Octets(self.flash[self.adr..self.adr + *longueur as usize].to_vec()),
                _ => Reponse::Octets(vec![0; 4]),
            }
        }
    }

    #[test]
    fn usbasp_attiny85() {
        let prog: Vec<u8> = (0..3000u32).map(|x| (x * 7) as u8).collect();
        let mut d = FauxUsbasp { flash: vec![0; 8192], adr: 0, prog: false };
        let p = prog.clone();
        let (r, j) = executer(Tache::new(move |port| async move { flasher_usbasp(port, p, true).await }), &mut d);
        assert!(r.is_ok(), "{r:?} {j:?}");
        assert!(r.unwrap().contains("ATtiny85"));
        assert_eq!(&d.flash[..3000], &prog[..]);
    }

    #[test]
    fn micronucleus_digispark() {
        // Digispark : 6012 octets libres, pages de 64, écriture 5 ms (comme `micronucleus --info`)
        let n = nucleus(&[0x17, 0x7c, 64, 5, 0, 0]).unwrap();
        assert_eq!((n.taille, n.pages, n.debut_chargeur), (6012, 94, 6016));
        let mut prog = vec![0x0e, 0xc0]; // rjmp .+28 → reset utilisateur au mot 15
        prog.extend((0..500u32).map(|x| x as u8));
        let pages = nucleus_pages(&n, &prog).unwrap();
        // page 0 : rjmp vers le chargeur (6016/2 - 1 = 3007 = 0xbbf)
        assert_eq!(&pages[0].1[..2], &[0xbf, 0xcb]);
        // dernière page (5952) : le reset utilisateur à 6012 = rjmp de (15 - 3006 - 1) & 0xfff
        let der = pages.last().unwrap();
        assert_eq!(der.0, 5952);
        let w = u16::from_le_bytes([der.1[60], der.1[61]]);
        assert_eq!(w, 0xc000 | ((15u32.wrapping_sub(3006).wrapping_sub(1)) & 0xfff) as u16);
        assert_eq!(pages.len(), 9); // 8 pages de programme + la dernière
    }
}
