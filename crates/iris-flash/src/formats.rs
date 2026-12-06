//! Les fichiers qu'on flashe : Intel HEX (AVR), UF2 (Pico), images et table des partitions ESP32, et le MD5 (vérification ESP).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

// ───────────── MD5 (RFC 1321) ─────────────
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];
    const K: [u32; 64] = [0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391];
    let mut h: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut m = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    m.push(0x80);
    while m.len() % 64 != 56 { m.push(0); }
    m.extend_from_slice(&bits.to_le_bytes());
    for bloc in m.chunks(64) {
        let w: Vec<u32> = bloc.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let t = d;
            d = c;
            c = b;
            b = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(w[g]).rotate_left(S[i]));
            a = t;
        }
        h = [h[0].wrapping_add(a), h[1].wrapping_add(b), h[2].wrapping_add(c), h[3].wrapping_add(d)];
    }
    let mut o = [0u8; 16];
    for (i, x) in h.iter().enumerate() { o[4 * i..4 * i + 4].copy_from_slice(&x.to_le_bytes()); }
    o
}

// ───────────── Intel HEX ─────────────
/// Un programme lu d'un .hex : l'adresse de départ et les octets (les trous remplis de 0xFF).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image { pub debut: u32, pub octets: Vec<u8> }

pub fn ihex(texte: &str) -> Result<Image, String> {
    let mut morceaux: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut base = 0u32;
    for (n, l) in texte.lines().enumerate() {
        let l = l.trim();
        if l.is_empty() { continue; }
        let x = l.strip_prefix(':').ok_or_else(|| format!("ligne {} : pas de « : »", n + 1))?;
        let o = iris_maille::hachage::dehex(x).ok_or_else(|| format!("ligne {} : pas de l'hexadécimal", n + 1))?;
        if o.len() < 5 || o.len() != 5 + o[0] as usize { return Err(format!("ligne {} : longueur fausse", n + 1)); }
        if o.iter().fold(0u8, |s, b| s.wrapping_add(*b)) != 0 { return Err(format!("ligne {} : somme de contrôle fausse", n + 1)); }
        let adr = u16::from_be_bytes([o[1], o[2]]) as u32;
        let d = &o[4..o.len() - 1];
        match o[3] {
            0 => morceaux.push((base + adr, d.to_vec())),
            1 => break,
            2 => base = (u16::from_be_bytes([d[0], d[1]]) as u32) << 4,
            4 => base = (u16::from_be_bytes([d[0], d[1]]) as u32) << 16,
            3 | 5 => {}
            t => return Err(format!("ligne {} : type {t} inconnu", n + 1)),
        }
    }
    if morceaux.is_empty() { return Err("fichier .hex vide".into()); }
    let debut = morceaux.iter().map(|m| m.0).min().unwrap();
    let fin = morceaux.iter().map(|m| m.0 + m.1.len() as u32).max().unwrap();
    if fin - debut > 16 << 20 { return Err("programme de plus de 16 Mo : un .hex éparpillé ?".into()); }
    let mut octets = vec![0xFFu8; (fin - debut) as usize];
    for (a, d) in morceaux { let i = (a - debut) as usize; octets[i..i + d.len()].copy_from_slice(&d); }
    Ok(Image { debut, octets })
}

// ───────────── UF2 ─────────────
pub const UF2_RP2040: u32 = 0xe48b_ff56;
pub const UF2_RP2350_ARM_S: u32 = 0xe48b_ff59;
pub const UF2_RP2350_RISCV: u32 = 0xe48b_ff5a;
pub const UF2_ABSOLU: u32 = 0xe48b_ff57;
pub const UF2_DATA: u32 = 0xe48b_ff58;

pub fn famille_nom(f: u32) -> &'static str {
    match f {
        UF2_RP2040 => "RP2040 (Pico, Pico W)",
        UF2_RP2350_ARM_S => "RP2350 ARM (Pico 2)",
        UF2_RP2350_RISCV => "RP2350 RISC-V (Pico 2)",
        UF2_ABSOLU => "RP2350 absolu",
        UF2_DATA => "données RP2350",
        0xbfdd4eee => "ESP32-S2",
        0xc47e5767 => "ESP32-S3",
        0xd42ba06c => "ESP32-C3",
        0x1c5f21b0 => "ESP32",
        0x16573617 => "ATmega32",
        _ => "inconnue",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uf2 {
    pub famille: Option<u32>,
    /// (adresse, octets) de chaque bloc, dans l'ordre du fichier
    pub blocs: Vec<(u32, Vec<u8>)>,
}

pub fn uf2(o: &[u8]) -> Result<Uf2, String> {
    if o.len() < 512 || o.len() % 512 != 0 { return Err("un .uf2 fait un multiple de 512 octets".into()); }
    let mut blocs = Vec::new();
    let mut famille = None;
    for b in o.chunks(512) {
        let mot = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        if mot(0) != 0x0A32_4655 || mot(4) != 0x9E5D_5157 || mot(508) != 0x0AB1_6F30 { return Err("bloc UF2 sans ses marques".into()); }
        let drapeaux = mot(8);
        if drapeaux & 1 != 0 { continue; } // « pas pour la mémoire flash »
        let (adr, n) = (mot(12), mot(16) as usize);
        if n > 476 { return Err("bloc UF2 de plus de 476 octets".into()); }
        if drapeaux & 0x2000 != 0 {
            let f = mot(28);
            if f == UF2_ABSOLU && famille.is_some() { continue; } // RP2350 : le bloc « absolu » d'en-tête, pas le programme
            if famille.is_none() || famille == Some(UF2_ABSOLU) { famille = Some(f); }
        }
        blocs.push((adr, b[32..32 + n].to_vec()));
    }
    Ok(Uf2 { famille, blocs })
}

impl Uf2 {
    /// Les octets à écrire, regroupés par secteur de `secteur` octets (adresse alignée, trous à 0xFF).
    pub fn secteurs(&self, secteur: u32) -> Vec<(u32, Vec<u8>)> {
        let mut s: Vec<(u32, Vec<u8>)> = Vec::new();
        for (a, d) in &self.blocs {
            let mut a = *a;
            let mut d = &d[..];
            while !d.is_empty() {
                let base = a - a % secteur;
                let i = (a - base) as usize;
                let n = d.len().min(secteur as usize - i);
                let k = match s.iter().position(|x| x.0 == base) {
                    Some(k) => k,
                    None => { s.push((base, vec![0xFF; secteur as usize])); s.len() - 1 }
                };
                s[k].1[i..i + n].copy_from_slice(&d[..n]);
                a += n as u32;
                d = &d[n..];
            }
        }
        s.sort_by_key(|x| x.0);
        s
    }
    pub fn taille(&self) -> usize { self.blocs.iter().map(|b| b.1.len()).sum() }
}

/// Un .uf2 à partir d'octets (pour un fichier binaire du Pico).
pub fn uf2_ecrire(adresse: u32, o: &[u8], famille: u32) -> Vec<u8> {
    let n = o.len().div_ceil(256).max(1);
    let mut f = Vec::with_capacity(n * 512);
    for i in 0..n {
        let mut b = [0u8; 512];
        let d = &o[(i * 256).min(o.len())..((i + 1) * 256).min(o.len())];
        for (k, v) in [(0, 0x0A32_4655u32), (4, 0x9E5D_5157), (8, 0x2000), (12, adresse + (i * 256) as u32), (16, 256), (20, i as u32), (24, n as u32), (28, famille), (508, 0x0AB1_6F30)] {
            b[k..k + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[32..32 + 256].fill(0xFF);
        b[32..32 + d.len()].copy_from_slice(d);
        f.extend_from_slice(&b);
    }
    f
}

// ───────────── ESP32 ─────────────
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition { pub nom: String, pub genre: u8, pub sous_genre: u8, pub debut: u32, pub taille: u32 }

/// La table des partitions d'un ESP32 (le fichier `partitions.bin`, ou lue à 0x8000).
pub fn partitions(o: &[u8]) -> Vec<Partition> {
    let mut p = Vec::new();
    for e in o.chunks(32) {
        if e.len() < 32 || e[0] != 0xAA || e[1] != 0x50 { break; }
        let mot = |i: usize| u32::from_le_bytes([e[i], e[i + 1], e[i + 2], e[i + 3]]);
        let nom = e[12..28].iter().take_while(|c| **c != 0).map(|c| *c as char).collect();
        p.push(Partition { nom, genre: e[2], sous_genre: e[3], debut: mot(4), taille: mot(8) });
    }
    p
}

/// La partition NVS (données, sous-genre 2) d'une table.
pub fn partition_nvs(o: &[u8]) -> Option<Partition> { partitions(o).into_iter().find(|p| p.genre == 1 && p.sous_genre == 2) }

/// La puce visée par une image d'application ou de chargeur ESP (octet 0 = 0xE9, id de puce à l'octet 12).
pub fn esp_image_puce(o: &[u8]) -> Option<&'static str> {
    if o.len() < 24 || o[0] != 0xE9 { return None; }
    Some(match u16::from_le_bytes([o[12], o[13]]) {
        0 => "ESP32", 2 => "ESP32-S2", 9 => "ESP32-S3", 5 => "ESP32-C3", 12 => "ESP32-C2", 13 => "ESP32-C6", 16 => "ESP32-H2", 18 => "ESP32-P4",
        _ => "ESP inconnu",
    })
}

/// Ce qu'est un fichier, pour la page.
pub fn analyser(o: &[u8]) -> (String, String) {
    if o.len() >= 512 && o[..4] == [0x55, 0x46, 0x32, 0x0A] {
        return match uf2(o) {
            Ok(u) => ("uf2".into(), format!("UF2 · {} · {} octets", u.famille.map(famille_nom).unwrap_or("famille ?"), u.taille())),
            Err(e) => ("?".into(), e),
        };
    }
    if o.first() == Some(&b':') {
        if let Ok(t) = core::str::from_utf8(o) {
            return match ihex(t) {
                Ok(i) => ("ihex".into(), format!("Intel HEX · {} octets à partir de 0x{:x}", i.octets.len(), i.debut)),
                Err(e) => ("?".into(), e),
            };
        }
    }
    if o.len() >= 32 && o[0] == 0xAA && o[1] == 0x50 {
        let p = partitions(o);
        let l: Vec<String> = p.iter().map(|p| format!("{} 0x{:x}+0x{:x}", p.nom, p.debut, p.taille)).collect();
        return ("esp-partitions".into(), format!("table des partitions ESP · {}", l.join(", ")));
    }
    if let Some(p) = esp_image_puce(o) { return ("esp-image".into(), format!("image {p} · {} segments · {} octets", o[1], o.len())); }
    ("brut".into(), format!("{} octets", o.len()))
}

pub fn hex(o: &[u8]) -> String { iris_maille::hachage::hex(o) }
pub fn s(x: &str) -> String { x.to_string() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn md5_rfc() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"The quick brown fox jumps over the lazy dog")), "9e107d9d372bb6826bd81d3542a419d6");
        assert_eq!(hex(&md5(&[b'a'; 200])), "887f30b43b2867f4a9accceee7d16e6c");
    }
    #[test]
    fn ihex_simple() {
        let t = ":100000000C9434000C943E000C943E000C943E0082\n:020000040000FA\n:04001000DEADBEEFB4\n:00000001FF\n";
        let i = ihex(t).unwrap();
        assert_eq!(i.debut, 0);
        assert_eq!(&i.octets[..4], &[0x0C, 0x94, 0x34, 0x00]);
        assert_eq!(&i.octets[16..20], &[0xDE, 0xAD, 0xBE, 0xEF]);
        assert!(ihex(":100000000C9434000C943E000C943E000C943E0083\n").is_err());
    }
    #[test]
    fn uf2_aller_retour() {
        let p: Vec<u8> = (0..5000u32).map(|x| x as u8).collect();
        let f = uf2_ecrire(0x1000_0000, &p, UF2_RP2040);
        let u = uf2(&f).unwrap();
        assert_eq!(u.famille, Some(UF2_RP2040));
        let s = u.secteurs(4096);
        assert_eq!(s.len(), 2);
        assert_eq!(&s[0].1[..], &p[..4096]);
        assert_eq!(&s[1].1[..904], &p[4096..]);
        assert_eq!(s[1].1[904], 0xFF);
        assert_eq!(analyser(&f).0, "uf2");
    }
}
