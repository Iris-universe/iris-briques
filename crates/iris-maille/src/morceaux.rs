//! §3 de Maille v1 : un paquet coupé en morceaux de 180 octets (BLE), et recollé à l'arrivée.

use alloc::vec::Vec;

pub const MORCEAU: usize = 180;
pub const ENTETE: usize = 8;
pub const UTILE: usize = MORCEAU - ENTETE;
pub const MAGIQUE: u8 = 0xB1;
pub const MAX_MORCEAUX: usize = 100;
pub const PAQUET_MAX: usize = 16_000;

/// Combien de morceaux pour `len` octets ; 0 si c'est trop gros (plus de 100 morceaux).
pub fn nombre(len: usize) -> usize {
    let n = if len == 0 { 1 } else { len.div_ceil(UTILE) };
    if n > MAX_MORCEAUX { 0 } else { n }
}

/// Coupe un paquet ; `id` = le numéro du paquet (au hasard au départ, +1 par paquet). Vide si le paquet est trop gros.
pub fn decouper(paquet: &[u8], id: u32) -> Vec<Vec<u8>> {
    let n = nombre(paquet.len());
    let mut o = Vec::with_capacity(n);
    for r in 0..n {
        let bout = &paquet[r * UTILE..((r + 1) * UTILE).min(paquet.len())];
        let mut m = Vec::with_capacity(ENTETE + bout.len());
        m.push(MAGIQUE);
        m.extend_from_slice(&id.to_be_bytes());
        m.push(r as u8);
        m.push(n as u8);
        m.push(0);
        m.extend_from_slice(bout);
        o.push(m);
    }
    o
}

struct EnCours { voisin: u32, id: u32, n: usize, t: u64, bouts: Vec<Option<Vec<u8>>> }

/// Recolle les morceaux reçus (dans n'importe quel ordre), par (voisin, id) ; un paquet incomplet est oublié au bout de 30 s.
#[derive(Default)]
pub struct Recolleur { en_cours: Vec<EnCours> }

impl Recolleur {
    pub fn new() -> Self { Self::default() }

    /// Un morceau reçu de `voisin` (un numéro par connexion), `maintenant_s` en secondes. Rend le paquet entier au dernier morceau.
    pub fn ajouter(&mut self, voisin: u32, m: &[u8], maintenant_s: u64) -> Option<Vec<u8>> {
        if m.len() < ENTETE || m.len() > MORCEAU || m[0] != MAGIQUE { return None; }
        let id = u32::from_be_bytes([m[1], m[2], m[3], m[4]]);
        let (r, n) = (m[5] as usize, m[6] as usize);
        if n == 0 || n > MAX_MORCEAUX || r >= n { return None; }
        if n == 1 { return Some(m[ENTETE..].to_vec()); }
        self.en_cours.retain(|x| maintenant_s.saturating_sub(x.t) <= 30);
        let k = match self.en_cours.iter().position(|x| x.voisin == voisin && x.id == id && x.n == n) {
            Some(k) => k,
            None => {
                self.en_cours.retain(|x| !(x.voisin == voisin && x.id == id));
                if self.en_cours.len() >= 8 { self.en_cours.remove(0); }
                self.en_cours.push(EnCours { voisin, id, n, t: maintenant_s, bouts: (0..n).map(|_| None).collect() });
                self.en_cours.len() - 1
            }
        };
        let x = &mut self.en_cours[k];
        if x.bouts[r].is_none() { x.bouts[r] = Some(m[ENTETE..].to_vec()); }
        if x.bouts.iter().any(|b| b.is_none()) { return None; }
        let x = self.en_cours.remove(k);
        let tout: Vec<u8> = x.bouts.into_iter().flatten().flatten().collect();
        if tout.len() > PAQUET_MAX { None } else { Some(tout) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn couper_recoller() {
        let p: Vec<u8> = (0..1000u32).map(|x| (x % 251) as u8).collect();
        let mut ms = decouper(&p, 0xDEADBEEF);
        assert_eq!(ms.len(), 6);
        assert_eq!(&ms[0][..8], &[0xB1, 0xDE, 0xAD, 0xBE, 0xEF, 0, 6, 0]);
        ms.reverse();
        let mut rc = Recolleur::new();
        let mut fin = None;
        for m in &ms { fin = rc.ajouter(1, m, 0).or(fin); }
        assert_eq!(fin.unwrap(), p);
        assert!(decouper(&[0; 17_201], 1).is_empty());
    }
}
