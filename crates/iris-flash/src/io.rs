//! Le moteur « sans entrée-sortie » : un protocole de flash s'écrit comme une fonction `async` qui demande ce qu'il lui faut
//! (écrire sur le fil, lire, changer DTR/RTS, un transfert USB…) ; l'appelant (une page avec Web Serial / WebUSB, un programme
//! natif, un banc d'essai) fait la chose et rend la réponse. Aucune dépendance, aucun exécuteur : on fait tourner le futur à la main.
//!
//! ```text
//! let mut t = Tache::new(|port| async move { esp::flasher(port, reglages, parts).await });
//! loop { match t.avancer() { Etape::Requete(r) => t.repondre(faire(r)), Etape::Fini(res) => break } }
//! ```

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// Ce que le protocole demande au transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Requete {
    /// fil série : écrire ces octets
    Ecrire(Vec<u8>),
    /// fil série : rendre ce qui est arrivé (au plus `max`), en attendant au plus `delai_ms` s'il n'y a encore rien
    Lire { max: u32, delai_ms: u32 },
    /// fil série : jeter ce qui attend en entrée
    Vider,
    /// fil série : les lignes DTR et RTS (`true` = active, comme pyserial et Web Serial)
    Signaux { dtr: bool, rts: bool },
    /// fil série : changer de débit
    Debit(u32),
    /// attendre
    Attendre(u32),
    /// l'heure en ms (n'importe quelle origine, qui avance)
    Heure,
    /// USB : un transfert de contrôle « vendor » ; `interface` = destinataire interface (sinon l'appareil) ;
    /// en entrée (`entree`) on lit `longueur` octets, en sortie on envoie `donnees`
    UsbControle { entree: bool, interface: bool, requete: u8, valeur: u16, index: u16, donnees: Vec<u8>, longueur: u16 },
    /// USB : envoyer sur le point de sortie `ep` (numéro sans le bit de direction)
    UsbEnvoyer { ep: u8, donnees: Vec<u8> },
    /// USB : recevoir au plus `longueur` octets du point d'entrée `ep`
    UsbRecevoir { ep: u8, longueur: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reponse {
    Ok,
    Octets(Vec<u8>),
    Nombre(u64),
    Erreur(String),
}

#[derive(Default)]
struct Boite {
    req: Option<Requete>,
    rep: Option<Reponse>,
    journal: Vec<String>,
    fait: u64,
    total: u64,
    etape: String,
}

/// Ce que le protocole tient en main pour parler au transport.
#[derive(Clone, Default)]
pub struct Port(Rc<RefCell<Boite>>);

pub type R<T> = Result<T, String>;

pub struct Attente { port: Port, req: Option<Requete> }

impl Future for Attente {
    type Output = Reponse;
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Reponse> {
        if let Some(r) = self.req.take() {
            let mut b = self.port.0.borrow_mut();
            b.rep = None;
            b.req = Some(r);
            return Poll::Pending;
        }
        match self.port.0.borrow_mut().rep.take() { Some(r) => Poll::Ready(r), None => Poll::Pending }
    }
}

impl Port {
    pub fn faire(&self, r: Requete) -> Attente { Attente { port: self.clone(), req: Some(r) } }

    async fn ok(&self, r: Requete) -> R<()> {
        match self.faire(r).await { Reponse::Erreur(e) => Err(e), _ => Ok(()) }
    }
    pub async fn ecrire(&self, o: &[u8]) -> R<()> { self.ok(Requete::Ecrire(o.to_vec())).await }
    pub async fn lire(&self, max: u32, delai_ms: u32) -> R<Vec<u8>> {
        match self.faire(Requete::Lire { max, delai_ms }).await { Reponse::Octets(o) => Ok(o), Reponse::Erreur(e) => Err(e), _ => Ok(Vec::new()) }
    }
    pub async fn vider(&self) -> R<()> { self.ok(Requete::Vider).await }
    pub async fn signaux(&self, dtr: bool, rts: bool) -> R<()> { self.ok(Requete::Signaux { dtr, rts }).await }
    pub async fn debit(&self, b: u32) -> R<()> { self.ok(Requete::Debit(b)).await }
    pub async fn attendre(&self, ms: u32) -> R<()> { self.ok(Requete::Attendre(ms)).await }
    pub async fn heure(&self) -> R<u64> {
        match self.faire(Requete::Heure).await { Reponse::Nombre(n) => Ok(n), Reponse::Erreur(e) => Err(e), r => Err(alloc::format!("heure : {r:?}")) }
    }
    pub async fn usb_controle_sortie(&self, interface: bool, requete: u8, valeur: u16, index: u16, donnees: &[u8]) -> R<()> {
        self.ok(Requete::UsbControle { entree: false, interface, requete, valeur, index, donnees: donnees.to_vec(), longueur: donnees.len() as u16 }).await
    }
    pub async fn usb_controle_entree(&self, requete: u8, valeur: u16, index: u16, longueur: u16) -> R<Vec<u8>> {
        match self.faire(Requete::UsbControle { entree: true, interface: false, requete, valeur, index, donnees: Vec::new(), longueur }).await {
            Reponse::Octets(o) => Ok(o), Reponse::Erreur(e) => Err(e), _ => Ok(Vec::new()),
        }
    }
    pub async fn usb_envoyer(&self, ep: u8, o: &[u8]) -> R<()> { self.ok(Requete::UsbEnvoyer { ep, donnees: o.to_vec() }).await }
    pub async fn usb_recevoir(&self, ep: u8, n: u32) -> R<Vec<u8>> {
        match self.faire(Requete::UsbRecevoir { ep, longueur: n }).await { Reponse::Octets(o) => Ok(o), Reponse::Erreur(e) => Err(e), _ => Ok(Vec::new()) }
    }

    /// une ligne pour la personne (le journal de la page)
    pub fn dire(&self, s: impl Into<String>) { self.0.borrow_mut().journal.push(s.into()); }
    pub fn etape(&self, s: impl Into<String>) { let s = s.into(); let mut b = self.0.borrow_mut(); b.journal.push(s.clone()); b.etape = s; }
    pub fn progres(&self, fait: u64, total: u64) { let mut b = self.0.borrow_mut(); b.fait = fait; b.total = total; }

    /// le journal depuis la dernière fois, l'étape, la progression
    pub fn nouvelles(&self) -> (Vec<String>, String, u64, u64) {
        let mut b = self.0.borrow_mut();
        (core::mem::take(&mut b.journal), b.etape.clone(), b.fait, b.total)
    }
}

pub enum Etape { Requete(Requete), Fini(R<String>) }

/// Une tâche de flash (ou de vérification) en cours.
pub struct Tache {
    f: Pin<Box<dyn Future<Output = R<String>>>>,
    pub port: Port,
    fini: bool,
}

impl Tache {
    pub fn new<F, Fut>(f: F) -> Tache
    where F: FnOnce(Port) -> Fut, Fut: Future<Output = R<String>> + 'static {
        let port = Port::default();
        Tache { f: Box::pin(f(port.clone())), port, fini: false }
    }

    /// Faire avancer jusqu'à la prochaine demande, ou la fin.
    pub fn avancer(&mut self) -> Etape {
        if self.fini { return Etape::Fini(Err("tâche déjà finie".into())); }
        let mut cx = Context::from_waker(Waker::noop());
        match self.f.as_mut().poll(&mut cx) {
            Poll::Ready(r) => { self.fini = true; Etape::Fini(r) }
            Poll::Pending => match self.port.0.borrow_mut().req.take() {
                Some(r) => Etape::Requete(r),
                None => { self.fini = true; Etape::Fini(Err("tâche bloquée (rien demandé)".into())) }
            },
        }
    }

    pub fn repondre(&mut self, r: Reponse) { self.port.0.borrow_mut().rep = Some(r); }
}

/// Un fil série avec son tampon d'entrée (pour lire des trames, des lignes…).
pub struct Fil { pub port: Port, pub tampon: Vec<u8> }

impl Fil {
    pub fn new(port: Port) -> Fil { Fil { port, tampon: Vec::new() } }

    /// Lire jusqu'à ce que `cherche` trouve quelque chose dans le tampon (il rend (valeur, octets consommés)), ou `delai_ms`.
    pub async fn attendre_que<T>(&mut self, delai_ms: u32, mut cherche: impl FnMut(&[u8]) -> Option<(T, usize)>) -> R<Option<T>> {
        let debut = self.port.heure().await?;
        loop {
            if let Some((v, n)) = cherche(&self.tampon) { self.tampon.drain(..n); return Ok(Some(v)); }
            let ecoule = self.port.heure().await?.saturating_sub(debut);
            if ecoule >= delai_ms as u64 { return Ok(None); }
            let o = self.port.lire(65536, ((delai_ms as u64 - ecoule).min(100)) as u32).await?;
            self.tampon.extend_from_slice(&o);
        }
    }

    /// `n` octets exactement (ou `None` après `delai_ms`).
    pub async fn octets(&mut self, n: usize, delai_ms: u32) -> R<Option<Vec<u8>>> {
        self.attendre_que(delai_ms, |t| if t.len() >= n { Some((t[..n].to_vec(), n)) } else { None }).await
    }

    /// Tout ce qui arrive pendant `ms` (ajouté au tampon puis rendu, tampon vidé).
    pub async fn ecouter(&mut self, ms: u32) -> R<Vec<u8>> {
        let debut = self.port.heure().await?;
        loop {
            let e = self.port.heure().await?.saturating_sub(debut);
            if e >= ms as u64 { break; }
            let o = self.port.lire(65536, ((ms as u64 - e).min(100)) as u32).await?;
            self.tampon.extend_from_slice(&o);
        }
        Ok(core::mem::take(&mut self.tampon))
    }

    pub async fn vider(&mut self) -> R<()> { self.tampon.clear(); self.port.vider().await }
}

#[cfg(test)]
pub mod banc {
    //! Faire tourner une tâche contre un faux appareil, avec une fausse horloge.
    use super::*;
    pub trait Appareil {
        /// une demande du protocole → la réponse ; `heure` = la fausse horloge (ms), que l'appareil peut avancer
        fn traiter(&mut self, r: &Requete, heure: &mut u64) -> Reponse;
    }
    pub fn executer(mut t: Tache, a: &mut dyn Appareil) -> (R<String>, Vec<String>) {
        let mut heure = 0u64;
        let mut journal = Vec::new();
        for _ in 0..5_000_000 {
            match t.avancer() {
                Etape::Fini(r) => { journal.extend(t.port.nouvelles().0); return (r, journal); }
                Etape::Requete(r) => {
                    let rep = match &r {
                        Requete::Heure => Reponse::Nombre(heure),
                        Requete::Attendre(ms) => { heure += *ms as u64; Reponse::Ok }
                        _ => a.traiter(&r, &mut heure),
                    };
                    if let (Requete::Lire { delai_ms, .. }, Reponse::Octets(o)) = (&r, &rep) { if o.is_empty() { heure += *delai_ms as u64; } }
                    heure += 1;
                    t.repondre(rep);
                }
            }
        }
        panic!("la tâche ne finit pas");
    }
}
