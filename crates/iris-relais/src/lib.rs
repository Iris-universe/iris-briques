//! iris-relais : UN relais pour les cartes Wi-Fi.
//!
//! Une carte (ESP32, Pico W…) derrière une box ne peut pas être appelée : elle sort vers le relais, la page aussi,
//! et les deux se retrouvent par une clé de 64 hex que seuls eux connaissent. Le relais ne garde rien sur disque et
//! ne connaît que l'empreinte sha256 des clés.
//!
//! Deux sortes de genres, autant qu'on veut dans le même processus :
//!
//! - **fil** (WebSocket, lignes préfixées, ex. `IR ` ou `HID `) :
//!   `…/carte` la carte (une par clé, la nouvelle remplace l'ancienne), `…/client` les pages et les commandes,
//!   `…/ping` répond `ok`. Premier message de chacun : `CLE <64 hex>`. Le relais dit aux clients `<P> LIEN 1` /
//!   `<P> LIEN 0` quand la carte arrive ou part, et `<P> ERREUR carte hors ligne` si on lui écrit sans carte.
//!   Ce qu'écrit un client part à la carte (une ligne), les lignes `<P> …` de la carte arrivent à tous les clients.
//! - **boîte** (HTTP, pour ce qui ne tient pas une connexion, ex. un raccourci de téléphone) :
//!   `POST …/lecture?cle=<64 hex>` dépose (JSON, texte ou formulaire, 16 ko max), `GET …/lectures?cle=…&depuis=N`
//!   relit ce qui est arrivé après le numéro N (les 100 dernières sont gardées), `GET …/ping` répond `ok`.
//!
//! Chemins acceptés pour un genre `g` : `/relais/g/<rôle>` et l'ancien `/g-relais/<rôle>` (un préfixe devant est ignoré).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{to_bytes, Body};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

/// Ce que fait un genre.
#[derive(Clone, Debug, PartialEq)]
pub enum Sorte {
    /// WebSocket carte ↔ clients ; `prefixe` sans l'espace (ex. `"IR"`).
    Fil { prefixe: String },
    /// Boîte HTTP : on dépose, la page relit.
    Boite,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Genre {
    pub nom: String,
    pub sorte: Sorte,
}

impl Genre {
    pub fn fil(nom: &str, prefixe: &str) -> Self {
        Genre { nom: nom.into(), sorte: Sorte::Fil { prefixe: prefixe.into() } }
    }
    pub fn boite(nom: &str) -> Self {
        Genre { nom: nom.into(), sorte: Sorte::Boite }
    }
}

/// Les réglages du relais. `Reglages::new(genres)` donne les valeurs des relais d'origine.
#[derive(Clone, Debug)]
pub struct Reglages {
    pub genres: Vec<Genre>,
    /// Délai pour le premier message `CLE …`.
    pub delai_cle: Duration,
    /// Un ping WebSocket à ce rythme ; sans pong avant le suivant, la connexion est fermée.
    pub battement: Duration,
    /// Taille maximale d'un message WebSocket.
    pub taille_message: usize,
    /// Connexions WebSocket en même temps, tous genres confondus.
    pub connexions_max: usize,
    /// Clients en même temps sur une même clé.
    pub clients_par_cle: usize,
    /// Lectures gardées par boîte, taille maximale d'un dépôt, nombre de boîtes (la plus ancienne part).
    pub lectures_gardees: usize,
    pub taille_depot: usize,
    pub boites_max: usize,
    /// Écrire les arrivées et départs sur la sortie standard.
    pub journal: bool,
}

impl Reglages {
    pub fn new(genres: Vec<Genre>) -> Self {
        Reglages {
            genres,
            delai_cle: Duration::from_secs(10),
            battement: Duration::from_secs(20),
            taille_message: 64 * 1024,
            connexions_max: 2048,
            clients_par_cle: 256,
            lectures_gardees: 100,
            taille_depot: 16384,
            boites_max: 512,
            journal: true,
        }
    }
}

/// L'empreinte d'une clé : les 16 premiers hex de sha256(clé en hex), comme les relais d'origine.
pub fn empreinte(cle: &str) -> Option<[u8; 8]> {
    if cle.len() != 64 || !cle.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return None;
    }
    let h = Sha256::digest(cle.as_bytes());
    let mut e = [0u8; 8];
    e.copy_from_slice(&h[..8]);
    Some(e)
}

fn hex(e: &[u8; 8]) -> String {
    e.iter().map(|b| format!("{b:02x}")).collect()
}

enum Sortie {
    Texte(String),
    Fermer(u16, &'static str),
}
type Tx = mpsc::Sender<Sortie>;
/// Lignes en attente par connexion, et le temps laissé à une connexion qui n'écoule plus rien.
const FILE: usize = 256;
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Salle {
    carte: Option<(u64, Tx)>,
    clients: HashMap<u64, Tx>,
}

#[derive(Default)]
struct Boite {
    n: u64,
    vu: u64,
    lectures: Vec<Value>,
}

type Cle = (usize, [u8; 8]);

struct Etat {
    r: Reglages,
    salles: Mutex<HashMap<Cle, Salle>>,
    boites: Mutex<HashMap<Cle, Boite>>,
    suivant: AtomicU64,
    connexions: AtomicUsize,
}

impl Etat {
    fn log(&self, quoi: std::fmt::Arguments) {
        if self.r.journal {
            println!("{quoi}");
        }
    }
    /// Une ligne à tous les clients d'une clé. Un client lent retient celui qui parle (comme les relais d'origine) ;
    /// s'il n'écoule plus rien pendant `PATIENCE`, il est lâché.
    async fn diffuser(&self, k: &Cle, ligne: &str) {
        let clients: Vec<(u64, Tx)> = match self.salles.lock().unwrap().get(k) {
            Some(s) => s.clients.iter().map(|(i, tx)| (*i, tx.clone())).collect(),
            None => return,
        };
        for (i, tx) in clients {
            if tx.send_timeout(Sortie::Texte(ligne.to_string()), PATIENCE).await.is_err() {
                if let Some(s) = self.salles.lock().unwrap().get_mut(k) {
                    s.clients.remove(&i);
                }
            }
        }
    }
}

/// Le routeur axum du relais (à servir avec `axum::serve`).
pub fn routeur(r: Reglages) -> axum::Router {
    let e = Arc::new(Etat {
        r,
        salles: Mutex::new(HashMap::new()),
        boites: Mutex::new(HashMap::new()),
        suivant: AtomicU64::new(1),
        connexions: AtomicUsize::new(0),
    });
    axum::Router::new().fallback(tout).with_state(e)
}

/// Sert le relais sur un port déjà ouvert, jusqu'à la fin du processus.
pub async fn servir(ecoute: tokio::net::TcpListener, r: Reglages) -> std::io::Result<()> {
    axum::serve(ecoute, routeur(r)).await
}

fn texte(code: StatusCode, t: impl Into<String>) -> Response {
    (code, [(header::CONTENT_TYPE, "text/plain; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], t.into()).into_response()
}

fn objet(code: StatusCode, v: Value) -> Response {
    (code, [(header::CONTENT_TYPE, "application/json; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], comme_python(&v)).into_response()
}

/// Le JSON écrit comme `json.dumps(…, ensure_ascii=False)` de Python (« , » et « : »), pour répondre octet pour octet
/// comme le relais d'origine.
fn comme_python(v: &Value) -> String {
    fn ecrire(v: &Value, s: &mut String) {
        match v {
            Value::Array(l) => {
                s.push('[');
                for (i, x) in l.iter().enumerate() {
                    if i > 0 {
                        s.push_str(", ");
                    }
                    ecrire(x, s);
                }
                s.push(']');
            }
            Value::Object(o) => {
                s.push('{');
                for (i, (k, x)) in o.iter().enumerate() {
                    if i > 0 {
                        s.push_str(", ");
                    }
                    s.push_str(&Value::String(k.clone()).to_string());
                    s.push_str(": ");
                    ecrire(x, s);
                }
                s.push('}');
            }
            autre => s.push_str(&autre.to_string()),
        }
    }
    let mut s = String::new();
    ecrire(v, &mut s);
    s
}

/// `/relais/<genre>/<rôle>` ou `/<genre>-relais/<rôle>` → (numéro du genre, rôle).
fn lire_chemin<'a>(genres: &[Genre], chemin: &'a str) -> Option<(usize, &'a str)> {
    let segs: Vec<&str> = chemin.split('/').filter(|s| !s.is_empty()).collect();
    let n = segs.len();
    if n < 2 {
        return None;
    }
    let role = segs[n - 1];
    let nom = if n >= 3 && segs[n - 3] == "relais" { segs[n - 2] } else { segs[n - 2].strip_suffix("-relais")? };
    genres.iter().position(|g| g.nom == nom).map(|i| (i, role))
}

async fn tout(State(e): State<Arc<Etat>>, req: Request) -> Response {
    let (mut parts, corps) = req.into_parts();
    let Some((g, role)) = lire_chemin(&e.r.genres, parts.uri.path()) else {
        return objet(StatusCode::NOT_FOUND, json!({"erreur": "chemin"}));
    };
    let role = role.to_string();
    match e.r.genres[g].sorte.clone() {
        Sorte::Fil { prefixe } => {
            if role == "ping" {
                return (StatusCode::OK, [(header::CONTENT_TYPE, "text/plain"), (header::CACHE_CONTROL, "no-store")], "ok\n").into_response();
            }
            let Ok(ws) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
                return texte(StatusCode::UPGRADE_REQUIRED, "WebSocket attendu\n");
            };
            if e.connexions.load(Ordering::Relaxed) >= e.r.connexions_max {
                return texte(StatusCode::SERVICE_UNAVAILABLE, "plein\n");
            }
            let taille = e.r.taille_message;
            ws.max_message_size(taille.max(1 << 20)).max_frame_size(taille.max(1 << 20)).on_upgrade(move |s| async move {
                e.connexions.fetch_add(1, Ordering::Relaxed);
                fil(s, &e, g, &prefixe, &role).await;
                e.connexions.fetch_sub(1, Ordering::Relaxed);
            })
        }
        Sorte::Boite => boite(&e, g, &role, &parts.method, parts.uri.query().unwrap_or(""), &parts.headers, corps).await,
    }
}

// ───────────────────────────── les genres « fil » ─────────────────────────────

async fn fermer(s: &mut WebSocket, code: u16, raison: &'static str) {
    let _ = s.send(Message::Close(Some(CloseFrame { code, reason: raison.into() }))).await;
}

fn en_texte(m: Message) -> Option<String> {
    match m {
        Message::Text(t) => Some(t.to_string()),
        Message::Binary(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        _ => None,
    }
}

async fn fil(mut s: WebSocket, e: &Etat, g: usize, p: &str, role: &str) {
    let carte = match role {
        "carte" => true,
        "client" => false,
        _ => return fermer(&mut s, 1008, "chemin").await,
    };
    // le premier message : « CLE <64 hex> », dans les 10 secondes
    let premier = tokio::time::timeout(e.r.delai_cle, async {
        loop {
            match s.recv().await {
                Some(Ok(m @ (Message::Text(_) | Message::Binary(_)))) => return en_texte(m),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    let Ok(Some(m)) = premier else { return fermer(&mut s, 1000, "").await };
    let Some(emp) = m.trim().strip_prefix("CLE ").and_then(empreinte) else {
        return fermer(&mut s, 1008, "cle").await;
    };
    let k: Cle = (g, emp);
    let id = e.suivant.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<Sortie>(FILE);

    // l'arrivée
    if carte {
        let vieille = e.salles.lock().unwrap().entry(k).or_default().carte.replace((id, tx));
        if let Some((_, v)) = vieille {
            let _ = v.try_send(Sortie::Fermer(1000, "remplacee"));
        }
        e.log(format_args!("{} carte {} arrive", e.r.genres[g].nom, hex(&emp)));
        e.diffuser(&k, &format!("{p} LIEN 1")).await;
    } else {
        let lien = {
            let mut salles = e.salles.lock().unwrap();
            let salle = salles.entry(k).or_default();
            if salle.clients.len() >= e.r.clients_par_cle {
                None
            } else {
                salle.clients.insert(id, tx);
                Some(salle.carte.is_some())
            }
        };
        let Some(lien) = lien else { return fermer(&mut s, 1013, "plein").await };
        if s.send(Message::Text(format!("{p} LIEN {}", lien as u8).into())).await.is_err() {
            rx.close();
        }
    }

    let hors_ligne = format!("{p} ERREUR carte hors ligne");
    let prefixe = format!("{p} ");
    let mut tic = tokio::time::interval_at(tokio::time::Instant::now() + e.r.battement, e.r.battement);
    let mut pong = true;
    let envoi = PATIENCE * 2;
    loop {
        tokio::select! {
            sortie = rx.recv() => match sortie {
                Some(Sortie::Texte(t)) => {
                    if !matches!(tokio::time::timeout(envoi, s.send(Message::Text(t.into()))).await, Ok(Ok(()))) { break }
                }
                Some(Sortie::Fermer(code, raison)) => { fermer(&mut s, code, raison).await; break }
                None => break,
            },
            recu = s.recv() => match recu {
                Some(Ok(Message::Pong(_))) => pong = true,
                Some(Ok(Message::Ping(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(m)) => {
                    let Some(t) = en_texte(m) else { continue };
                    if t.len() > e.r.taille_message { fermer(&mut s, 1009, "").await; break }
                    if carte {
                        for l in t.split(['\n', '\r']) {
                            if l.starts_with(&prefixe) { e.diffuser(&k, l).await; }
                        }
                    } else {
                        let ligne = if t.ends_with('\n') { t } else { t + "\n" };
                        let vers = e.salles.lock().unwrap().get(&k).and_then(|x| x.carte.as_ref()).map(|(_, c)| c.clone());
                        let parti = match vers {
                            Some(c) => c.send_timeout(Sortie::Texte(ligne), PATIENCE).await.is_ok(),
                            None => false,
                        };
                        if !parti && !matches!(tokio::time::timeout(envoi, s.send(Message::Text(hors_ligne.clone().into()))).await, Ok(Ok(()))) { break }
                    }
                }
            },
            _ = tic.tick() => {
                if !pong { fermer(&mut s, 1011, "muet").await; break }
                pong = false;
                if !matches!(tokio::time::timeout(envoi, s.send(Message::Ping(Vec::new().into()))).await, Ok(Ok(()))) { break }
            }
        }
    }

    // le départ
    let partie = {
        let mut salles = e.salles.lock().unwrap();
        let mut partie = false;
        if let Some(salle) = salles.get_mut(&k) {
            if carte {
                if salle.carte.as_ref().is_some_and(|(i, _)| *i == id) {
                    salle.carte = None;
                    partie = true;
                }
            } else {
                salle.clients.remove(&id);
            }
            if salle.carte.is_none() && salle.clients.is_empty() {
                salles.remove(&k);
            }
        }
        partie
    };
    if partie {
        e.log(format_args!("{} carte {} partie", e.r.genres[g].nom, hex(&emp)));
        e.diffuser(&k, &format!("{p} LIEN 0")).await;
    }
}

// ───────────────────────────── les genres « boîte » ─────────────────────────────

/// Comme `urllib.parse.parse_qs` : les valeurs par nom, dans l'ordre d'arrivée, sans les valeurs vides.
fn parse_qs(q: &str) -> Vec<(String, Vec<String>)> {
    let mut v: Vec<(String, Vec<String>)> = Vec::new();
    for (k, x) in form_urlencoded::parse(q.as_bytes()) {
        if x.is_empty() {
            continue;
        }
        match v.iter_mut().find(|(n, _)| *n == k) {
            Some((_, l)) => l.push(x.into_owned()),
            None => v.push((k.into_owned(), vec![x.into_owned()])),
        }
    }
    v
}

fn premier<'a>(q: &'a [(String, Vec<String>)], nom: &str) -> &'a str {
    q.iter().find(|(n, _)| n == nom).map(|(_, l)| l[0].as_str()).unwrap_or("")
}

async fn boite(e: &Etat, g: usize, role: &str, methode: &Method, requete: &str, entetes: &HeaderMap, corps: Body) -> Response {
    let q = parse_qs(requete);
    let cle = || empreinte(&premier(&q, "cle").trim().to_lowercase()).map(|x| (g, x));
    let refus = || objet(StatusCode::FORBIDDEN, json!({"erreur": "cle"}));
    if methode == Method::GET || methode == Method::HEAD {
        if role == "ping" {
            return texte(StatusCode::OK, "ok");
        }
        if role != "lectures" {
            return objet(StatusCode::NOT_FOUND, json!({"erreur": "chemin"}));
        }
        let Some(k) = cle() else { return refus() };
        let depuis: i64 = premier(&q, "depuis").trim().parse().unwrap_or(0);
        let boites = e.boites.lock().unwrap();
        let (n, lectures) = match boites.get(&k) {
            Some(b) => (b.n, b.lectures.iter().filter(|x| x["n"].as_i64().unwrap_or(0) > depuis).cloned().collect()),
            None => (0, Vec::new()),
        };
        return objet(StatusCode::OK, json!({"n": n, "lectures": Value::Array(lectures)}));
    }
    if methode != Method::POST {
        return objet(StatusCode::METHOD_NOT_ALLOWED, json!({"erreur": "methode"}));
    }
    if role != "lecture" {
        return objet(StatusCode::NOT_FOUND, json!({"erreur": "chemin"}));
    }
    let Some(k) = cle() else { return refus() };
    let trop = || objet(StatusCode::PAYLOAD_TOO_LARGE, json!({"erreur": "trop gros"}));
    let annonce = entetes.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<usize>().ok());
    if annonce.is_some_and(|n| n > e.r.taille_depot) {
        return trop();
    }
    let Ok(octets) = to_bytes(corps, e.r.taille_depot).await else { return trop() };
    let brut = String::from_utf8_lossy(&octets).into_owned();
    let ct = entetes.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_string();
    let mut donnees = Value::Null;
    if ct.contains("json") || brut.is_empty() || brut.starts_with(['{', '[']) {
        donnees = serde_json::from_str(&brut).unwrap_or(Value::Null);
    }
    if donnees.is_null() && !brut.is_empty() && ct == "application/x-www-form-urlencoded" {
        let mut o = Map::new();
        for (n, mut l) in parse_qs(&brut) {
            o.insert(n, if l.len() == 1 { Value::String(l.remove(0)) } else { Value::Array(l.into_iter().map(Value::String).collect()) });
        }
        donnees = Value::Object(o);
    }
    // ?type=…&texte=… dans l'adresse marche aussi
    let url: Map<String, Value> = q.iter().filter(|(n, _)| n != "cle").map(|(n, l)| (n.clone(), Value::String(l[0].clone()))).collect();
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let num = {
        let mut boites = e.boites.lock().unwrap();
        if !boites.contains_key(&k) && boites.len() >= e.r.boites_max {
            if let Some(vieille) = boites.iter().min_by_key(|(_, b)| b.vu).map(|(c, _)| *c) {
                boites.remove(&vieille);
            }
        }
        let b = boites.entry(k).or_default();
        b.n += 1;
        b.vu = t;
        b.lectures.push(json!({"n": b.n, "t": t, "type": ct, "brut": brut, "donnees": donnees, "url": url}));
        let de_trop = b.lectures.len().saturating_sub(e.r.lectures_gardees);
        b.lectures.drain(..de_trop);
        b.n
    };
    texte(StatusCode::OK, format!("Reçu (lecture n°{num}), regarde le PC."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chemins() {
        let g = vec![Genre::fil("ir", "IR"), Genre::boite("nfc")];
        assert_eq!(lire_chemin(&g, "/relais/ir/carte"), Some((0, "carte")));
        assert_eq!(lire_chemin(&g, "/relais/ir/client/"), Some((0, "client")));
        assert_eq!(lire_chemin(&g, "/ir-relais/ping"), Some((0, "ping")));
        assert_eq!(lire_chemin(&g, "/devant/nfc-relais/lecture"), Some((1, "lecture")));
        assert_eq!(lire_chemin(&g, "/relais/nfc/lectures"), Some((1, "lectures")));
        assert_eq!(lire_chemin(&g, "/relais/hid/carte"), None);
        assert_eq!(lire_chemin(&g, "/relais/ir"), None);
        assert_eq!(lire_chemin(&g, "/ir/carte"), None);
        assert_eq!(lire_chemin(&g, "/"), None);
    }

    #[test]
    fn empreintes() {
        // sha256("ab" × 32 en texte) : la même valeur que hashlib.sha256(cle.encode()).hexdigest()[:16]
        let e = empreinte(&"ab".repeat(32)).unwrap();
        assert_eq!(hex(&e).len(), 16);
        assert!(empreinte(&"AB".repeat(32)).is_none());
        assert!(empreinte(&"ab".repeat(31)).is_none());
        assert!(empreinte(&("ab".repeat(31) + "zz")).is_none());
    }

    #[test]
    fn requete_comme_python() {
        let q = parse_qs("cle=abc&vide=&a=1&a=2&t=un+deux%21");
        assert_eq!(premier(&q, "cle"), "abc");
        assert_eq!(premier(&q, "vide"), "");
        assert_eq!(q.iter().find(|(n, _)| n == "a").unwrap().1, vec!["1", "2"]);
        assert_eq!(premier(&q, "t"), "un deux!");
    }
}
