//! Une partition NVS d'ESP-IDF (format v2), écrite comme `esp_idf_nvs_partition_gen` (octet pour octet) : c'est là qu'un ESP32
//! lit ses réglages (`Preferences` d'Arduino). Sert à provisionner une carte au moment du flash, sans console.

use crate::hachage::crc32_suite;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const PAGE: usize = 4096;
const ENTREES: usize = 126;
const ACTIVE: u32 = 0xFFFF_FFFE;
const PLEINE: u32 = 0xFFFF_FFFC;

#[derive(Clone, Debug, PartialEq)]
pub enum Donnee {
    U8(u8), I8(i8), U16(u16), I16(i16), U32(u32), I32(i32), U64(u64), I64(i64),
    /// une chaîne (4000 octets au plus)
    Texte(String),
}

/// Ce qu'on écrit : des espaces de noms et leurs clés, dans l'ordre.
#[derive(Clone, Debug, Default)]
pub struct Nvs { pub entrees: Vec<(String, String, Donnee)> }

fn crc(d: &[u8]) -> u32 { crc32_suite(0xFFFF_FFFF, d) }

#[derive(Debug, PartialEq, Eq)]
pub enum Erreur { TropPetite, Cle, TexteTropLong }

impl Nvs {
    pub fn new() -> Self { Self::default() }
    pub fn mettre(&mut self, espace: &str, cle: &str, d: Donnee) -> &mut Self {
        self.entrees.push((espace.into(), cle.into(), d));
        self
    }

    /// La partition entière (`taille` octets, un multiple de 4096, 3 pages au moins : la dernière reste vide, comme le veut ESP-IDF).
    pub fn binaire(&self, taille: usize) -> Result<Vec<u8>, Erreur> {
        if taille < 3 * PAGE || taille % PAGE != 0 { return Err(Erreur::TropPetite); }
        let utiles = taille / PAGE - 1;
        let mut pages: Vec<Vec<u8>> = Vec::new();
        let mut n = 0usize; // entrées écrites dans la page courante
        let nouvelle = |pages: &mut Vec<Vec<u8>>| -> Result<(), Erreur> {
            if let Some(p) = pages.last_mut() { p[0..4].copy_from_slice(&PLEINE.to_le_bytes()); }
            if pages.len() >= utiles { return Err(Erreur::TropPetite); }
            let mut p = vec![0xFFu8; PAGE];
            p[0..4].copy_from_slice(&ACTIVE.to_le_bytes());
            p[4..8].copy_from_slice(&(pages.len() as u32).to_le_bytes());
            p[8] = 0xFE;
            let c = crc(&p[4..28]);
            p[28..32].copy_from_slice(&c.to_le_bytes());
            pages.push(p);
            Ok(())
        };
        nouvelle(&mut pages)?;
        let mut espaces: Vec<String> = Vec::new();
        // une entrée (32 octets + données éventuelles) dans la page courante
        fn poser(p: &mut [u8], n: &mut usize, entete: [u8; 32], suite: &[u8]) {
            let k = suite.len().div_ceil(32);
            for j in 0..=k {
                let e = *n + j;
                p[32 + e * 2 / 8] &= !(1u8 << ((e * 2) % 8));
                let o = 64 + e * 32;
                if j == 0 { p[o..o + 32].copy_from_slice(&entete); } else {
                    let b = &suite[(j - 1) * 32..(j * 32).min(suite.len())];
                    p[o..o + b.len()].copy_from_slice(b);
                }
            }
            *n += k + 1;
        }
        fn entete(ns: u8, ty: u8, span: u8, cle: &str, data: [u8; 8]) -> [u8; 32] {
            let mut e = [0xFFu8; 32];
            e[0] = ns; e[1] = ty; e[2] = span; e[3] = 0xFF;
            e[8..24].fill(0);
            e[8..8 + cle.len()].copy_from_slice(cle.as_bytes());
            e[24..32].copy_from_slice(&data);
            let mut m = [0u8; 28];
            m[..4].copy_from_slice(&e[..4]);
            m[4..].copy_from_slice(&e[8..32]);
            e[4..8].copy_from_slice(&crc(&m).to_le_bytes());
            e
        }
        for (espace, cle, d) in &self.entrees {
            if cle.is_empty() || cle.len() > 15 || espace.is_empty() || espace.len() > 15 { return Err(Erreur::Cle); }
            let ns = match espaces.iter().position(|x| x == espace) {
                Some(i) => (i + 1) as u8,
                None => {
                    espaces.push(espace.clone());
                    let i = espaces.len() as u8;
                    if n >= ENTREES { nouvelle(&mut pages)?; n = 0; }
                    let mut data = [0xFF; 8];
                    data[0] = i;
                    let p = pages.last_mut().unwrap();
                    poser(p, &mut n, entete(0, 0x01, 1, espace, data), &[]);
                    i
                }
            };
            let (ty, data, suite): (u8, [u8; 8], Vec<u8>) = {
                let mut x = [0xFFu8; 8];
                let mut prim = |ty: u8, b: &[u8]| { x[..b.len()].copy_from_slice(b); (ty, x, Vec::new()) };
                match d {
                    Donnee::U8(v) => prim(0x01, &v.to_le_bytes()),
                    Donnee::I8(v) => prim(0x11, &v.to_le_bytes()),
                    Donnee::U16(v) => prim(0x02, &v.to_le_bytes()),
                    Donnee::I16(v) => prim(0x12, &v.to_le_bytes()),
                    Donnee::U32(v) => prim(0x04, &v.to_le_bytes()),
                    Donnee::I32(v) => prim(0x14, &v.to_le_bytes()),
                    Donnee::U64(v) => prim(0x08, &v.to_le_bytes()),
                    Donnee::I64(v) => prim(0x18, &v.to_le_bytes()),
                    Donnee::Texte(s) => {
                        let mut b = s.as_bytes().to_vec();
                        b.push(0);
                        if b.len() > 4000 { return Err(Erreur::TexteTropLong); }
                        let mut x = [0xFFu8; 8];
                        x[0..2].copy_from_slice(&(b.len() as u16).to_le_bytes());
                        x[4..8].copy_from_slice(&crc(&b).to_le_bytes());
                        (0x21, x, b)
                    }
                }
            };
            let span = 1 + suite.len().div_ceil(32);
            let plein = if suite.is_empty() { n >= ENTREES } else { n + span >= ENTREES };
            if plein { nouvelle(&mut pages)?; n = 0; }
            let p = pages.last_mut().unwrap();
            poser(p, &mut n, entete(ns, ty, span as u8, cle, data), &suite);
        }
        let mut o: Vec<u8> = pages.concat();
        o.resize(taille, 0xFF);
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    #[test]
    fn comme_esp_idf() {
        // /tmp/nvs-ref.csv passé à esp_idf_nvs_partition_gen 0.4.0 (generate … 0x5000) : voir tests/nvs-ref.bin
        let mut n = Nvs::new();
        n.mettre("clavier", "ckey", Donnee::Texte("00112233445566778899aabbccddeeff".repeat(2)))
            .mettre("clavier", "nom", Donnee::Texte("Clavier-salon".to_string()))
            .mettre("clavier", "cq", Donnee::U64(1_796_347_775_582))
            .mettre("clavier", "baud", Donnee::U32(115_200))
            .mettre("autre", "x", Donnee::U8(7));
        let b = n.binaire(0x5000).unwrap();
        assert_eq!(b, include_bytes!("../tests/nvs-ref.bin").to_vec());
    }
    #[test]
    fn plusieurs_pages() {
        let mut n = Nvs::new();
        for i in 0..60 { n.mettre("e", &alloc::format!("k{i}"), Donnee::Texte("x".repeat(40))); }
        let b = n.binaire(0x5000).unwrap();
        assert_eq!(&b[0..4], &PLEINE.to_le_bytes());
        assert_eq!(&b[4096..4100], &ACTIVE.to_le_bytes());
        assert_eq!(&b[4100..4104], &1u32.to_le_bytes());
        for i in 60..200 { n.mettre("e", &alloc::format!("k{i}"), Donnee::Texte("x".repeat(40))); }
        assert_eq!(n.binaire(0x5000), Err(Erreur::TropPetite));
        let r = include_bytes!("../tests/nvs-multi.bin"); if let Some(i) = (0..b.len()).find(|&i| b[i] != r[i]) { panic!("octet {i:#x} : {:02x} au lieu de {:02x}", b[i], r[i]); }
    }
}
