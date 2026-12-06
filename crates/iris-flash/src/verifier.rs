//! Après le flash : demander à la carte qui elle est, par sa console série (protocole « qui ? » d'iris-maille).
//! La carte prouve qu'elle a la clé (HMAC sur un défi) sans jamais l'écrire sur le fil.

use crate::io::{Fil, Port, R};
use alloc::format;
use alloc::string::{String, ToString};
use iris_maille::json::Objet;
use iris_maille::qui;
use iris_maille::signe::{Cle, Genre};

#[derive(Clone, Debug)]
pub struct Demande {
    pub debit: u32,
    /// redémarrer la carte d'abord (EN par RTS) et attendre qu'elle ait démarré
    pub redemarrer: bool,
    pub defi: String,
    pub cle: Option<Cle>,
    pub genre: Genre,
    pub delai_ms: u32,
}

/// Rend un objet JSON : {"ok":…, "adresse":…, "nom":…, "version":…, "adresse_ok":…, "preuve_ok":…, "console":"…"}.
pub async fn qui(port: Port, d: Demande) -> R<String> {
    let mut f = Fil::new(port.clone());
    port.debit(d.debit).await?;
    let mut console = String::new();
    if d.redemarrer {
        port.etape("redémarrer la carte");
        port.signaux(false, true).await?;
        port.attendre(100).await?;
        port.signaux(false, false).await?;
        let o = f.ecouter(2500).await?;
        console.push_str(&String::from_utf8_lossy(&o));
    }
    port.etape("demander « qui ? » à la carte");
    let mut fiche = None;
    for _ in 0..3 {
        port.ecrire(qui::question(&d.defi).as_bytes()).await?;
        let o = f.attendre_que(d.delai_ms, |t| {
            let s = String::from_utf8_lossy(t);
            let i = s.find("qui1 ")?;
            let fin = s[i..].find('\n')?;
            Some((s[..i + fin + 1].to_string(), t.len()))
        }).await?;
        if let Some(o) = o {
            console.push_str(&o);
            fiche = qui::verifier(&console, &d.defi, d.cle.as_ref(), &d.genre);
            if fiche.is_some() { break; }
        }
    }
    console.push_str(&String::from_utf8_lossy(&f.tampon));
    // une console sans « qui » (firmware plus ancien) : on cherche au moins l'adresse qu'elle affiche au démarrage
    let adresse_vue = d.cle.as_ref().map(|c| d.genre.adresse(c)).filter(|a| console.contains(a.as_str()));
    let fin: String = console.chars().rev().take(1500).collect::<String>().chars().rev().collect();
    let o = match &fiche {
        Some(x) => Objet::new()
            .brut("ok", if x.preuve_ok || (d.cle.is_none() && x.adresse.is_none()) { "true" } else { "false" })
            .texte("adresse", x.adresse.as_deref().unwrap_or(""))
            .texte("nom", &x.nom)
            .texte("version", &x.version)
            .brut("adresse_ok", if x.adresse_ok { "true" } else { "false" })
            .brut("preuve_ok", if x.preuve_ok { "true" } else { "false" }),
        None => Objet::new()
            .brut("ok", "false")
            .brut("sans_qui", "true")
            .brut("adresse_vue", if adresse_vue.is_some() { "true" } else { "false" }),
    };
    port.dire(match &fiche {
        Some(x) if x.preuve_ok => format!("{} ({}) : clé juste, adresse {}", x.nom, x.version, x.adresse.as_deref().unwrap_or("")),
        Some(x) if x.adresse.is_none() => format!("{} ({}) : PAS DE CLÉ dans la carte", x.nom, x.version),
        Some(x) => format!("{} ({}) : la carte a une AUTRE clé", x.nom, x.version),
        None if adresse_vue.is_some() => "pas de « qui » (firmware ancien), mais elle affiche la bonne adresse au démarrage".to_string(),
        None => "la carte ne répond pas à « qui »".to_string(),
    });
    Ok(o.texte("console", &fin).finir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::banc::{executer, Appareil};
    use crate::io::{Reponse, Requete, Tache};
    use alloc::vec::Vec;

    struct Carte { cle: Option<Cle>, sortie: Vec<u8>, entree: Vec<u8> }
    impl Appareil for Carte {
        fn traiter(&mut self, r: &Requete, _: &mut u64) -> Reponse {
            match r {
                Requete::Signaux { rts: false, .. } => { self.sortie.extend_from_slice(b"\r\nesp32-clavier 2.1.0\r\nmaille : noeud pret\r\n"); Reponse::Ok }
                Requete::Ecrire(o) => {
                    self.entree.extend_from_slice(o);
                    if let Some(i) = self.entree.iter().position(|b| *b == b'\n') {
                        let l: Vec<u8> = self.entree.drain(..=i).collect();
                        let l = String::from_utf8(l).unwrap();
                        let defi = l.trim().strip_prefix("qui ").unwrap();
                        let x = qui::ligne(self.cle.as_ref(), &Genre::clavier(), defi, "Clavier-salon", "2.1.0");
                        self.sortie.extend_from_slice(format!("{x}\r\n").as_bytes());
                    }
                    Reponse::Ok
                }
                Requete::Lire { max, .. } => { let n = (*max as usize).min(self.sortie.len()); Reponse::Octets(self.sortie.drain(..n).collect()) }
                _ => Reponse::Ok,
            }
        }
    }

    fn demande(cle: Option<Cle>) -> Demande {
        Demande { debit: 115200, redemarrer: true, defi: "0123456789abcdef".into(), cle, genre: Genre::clavier(), delai_ms: 1500 }
    }

    #[test]
    fn bonne_et_mauvaise_cle() {
        let c = Cle([9; 32]);
        let mut carte = Carte { cle: Some(c.clone()), sortie: Vec::new(), entree: Vec::new() };
        let (r, _) = executer(Tache::new({ let c = c.clone(); move |p| async move { qui(p, demande(Some(c))).await } }), &mut carte);
        let v = iris_maille::json::lire(&r.unwrap()).unwrap();
        assert_eq!(v.champ("ok"), Some(&iris_maille::json::Valeur::Bool(true)));
        assert_eq!(v.champ("nom").unwrap().texte(), Some("Clavier-salon"));
        let mut carte = Carte { cle: Some(Cle([8; 32])), sortie: Vec::new(), entree: Vec::new() };
        let (r, j) = executer(Tache::new(move |p| async move { qui(p, demande(Some(c))).await }), &mut carte);
        assert!(r.unwrap().contains("\"preuve_ok\":false"));
        assert!(j.iter().any(|l| l.contains("AUTRE clé")));
    }
}
