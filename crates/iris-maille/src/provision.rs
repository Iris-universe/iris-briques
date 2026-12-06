//! Provisionner une carte au moment du flash : ce qu'elle doit savoir pour être un nœud signé du maillage.
//!
//! Pour un ESP32 (Arduino `Preferences`) tout va dans la partition NVS, dans l'espace du firmware (« clavier » pour
//! esp32-clavier / xerchaoxion) :
//! - `ckey` : la clé partagée, 64 hex (la même dans le boxion du compte) ;
//! - `nom`  : le nom du nœud (nom Bluetooth, champ `n` de ses réponses) ; absent = le nom par défaut du firmware ;
//! - `cq`   : le numéro anti-rejeu de départ = l'heure du flash en ms (une commande signée AVANT le flash ne passera jamais) ;
//! - d'autres réglages au besoin (texte ou entier).
//!
//! Attention : écrire la partition NVS EFFACE les réglages déjà dans la carte (wifi, jetons…) : la page doit le dire.

use crate::nvs::{Donnee, Erreur, Nvs};
use crate::signe::{Cle, Genre};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug)]
pub struct Provision {
    /// l'espace NVS du firmware (« clavier »)
    pub espace: String,
    pub genre: Genre,
    pub cle: Option<Cle>,
    pub nom: Option<String>,
    /// l'heure du flash (ms depuis 1970) : le numéro anti-rejeu de départ
    pub maintenant_ms: u64,
    pub autres: Vec<(String, Donnee)>,
}

impl Provision {
    /// Le nœud clavier pilotable / xerchaoxion (firmware esp32-clavier).
    pub fn clavier(cle: Option<Cle>, nom: Option<&str>, maintenant_ms: u64) -> Provision {
        Provision { espace: "clavier".into(), genre: Genre::clavier(), cle, nom: nom.map(|x| x.to_string()), maintenant_ms, autres: Vec::new() }
    }

    /// L'adresse que la carte aura dans le maillage (à retrouver à la vérification).
    pub fn adresse(&self) -> Option<String> { self.cle.as_ref().map(|c| self.genre.adresse(c)) }

    pub fn nvs(&self) -> Nvs {
        let mut n = Nvs::new();
        let e = self.espace.as_str();
        if let Some(c) = &self.cle { n.mettre(e, "ckey", Donnee::Texte(c.en_hex())); }
        if let Some(x) = &self.nom { n.mettre(e, "nom", Donnee::Texte(x.clone())); }
        n.mettre(e, "cq", Donnee::U64(self.maintenant_ms));
        for (k, d) in &self.autres { n.mettre(e, k, d.clone()); }
        n
    }

    /// La partition NVS à écrire (taille lue dans la table des partitions du firmware ; 0x5000 pour le schéma « No OTA »).
    pub fn binaire(&self, taille: usize) -> Result<Vec<u8>, Erreur> { self.nvs().binaire(taille) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clavier() {
        let p = Provision::clavier(Cle::depuis_hex(&"ab".repeat(32)), Some("Clavier-salon"), 1_800_000_000_000);
        let b = p.binaire(0x5000).unwrap();
        assert_eq!(b.len(), 0x5000);
        assert!(b.windows(7).any(|w| w == b"clavier"));
        assert_eq!(p.adresse().unwrap().len(), 16);
    }
}
