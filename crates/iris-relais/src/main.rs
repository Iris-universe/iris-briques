use iris_relais::{servir, Genre, Reglages};

const AIDE: &str = "iris-relais : UN relais pour les cartes Wi-Fi (une carte et ses pages se retrouvent par une clé).

Usage : iris-relais [--port 8179] [--adresse 127.0.0.1] [--fil nom=PREFIXE]… [--boite nom]…

  --fil ir=IR     un genre WebSocket : /relais/ir/carte (la carte), /relais/ir/client (pages, commandes), /relais/ir/ping.
                  Premier message de chacun : « CLE <64 hex> ». Le relais dit « IR LIEN 1 » / « IR LIEN 0 » aux clients.
  --boite nfc     un genre HTTP : POST /relais/nfc/lecture?cle=…, GET /relais/nfc/lectures?cle=…&depuis=N, GET /relais/nfc/ping.
  Sans --fil ni --boite : ir=IR, hid=HID et la boîte nfc.

Les anciens chemins /<genre>-relais/<rôle> sont acceptés aussi. Rien n'est écrit sur disque ; le relais ne connaît que
l'empreinte sha256 des clés. À mettre derrière un serveur HTTPS (Caddy : reverse_proxy).";

fn finir(m: &str) -> ! {
    eprintln!("iris-relais : {m} (--help)");
    std::process::exit(2)
}

#[tokio::main]
async fn main() {
    let mut port: u16 = 8179;
    let mut adresse = "127.0.0.1".to_string();
    let mut genres: Vec<Genre> = Vec::new();
    let mut a = std::env::args().skip(1);
    while let Some(x) = a.next() {
        let mut valeur = |nom: &str| a.next().unwrap_or_else(|| finir(&format!("{nom} attend une valeur")));
        match x.as_str() {
            "--help" | "-h" => {
                println!("{AIDE}");
                return;
            }
            "--version" => {
                println!("iris-relais {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--port" => port = valeur("--port").parse().unwrap_or_else(|_| finir("--port : un nombre")),
            "--adresse" => adresse = valeur("--adresse"),
            "--fil" => {
                let v = valeur("--fil");
                match v.split_once('=') {
                    Some((n, p)) if bon_nom(n) && !p.is_empty() && p.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) => genres.push(Genre::fil(n, p)),
                    _ => finir("--fil nom=PREFIXE (nom en minuscules, préfixe en majuscules)"),
                }
            }
            "--boite" => {
                let v = valeur("--boite");
                if !bon_nom(&v) {
                    finir("--boite nom (minuscules, chiffres, tirets)");
                }
                genres.push(Genre::boite(&v));
            }
            autre => finir(&format!("option inconnue : {autre}")),
        }
    }
    if genres.is_empty() {
        genres = vec![Genre::fil("ir", "IR"), Genre::fil("hid", "HID"), Genre::boite("nfc")];
    }
    for (i, g) in genres.iter().enumerate() {
        if genres[..i].iter().any(|h| h.nom == g.nom) {
            finir(&format!("le genre {} est donné deux fois", g.nom));
        }
    }
    let noms: Vec<&str> = genres.iter().map(|g| g.nom.as_str()).collect();
    let ecoute = match tokio::net::TcpListener::bind((adresse.as_str(), port)).await {
        Ok(e) => e,
        Err(e) => finir(&format!("{adresse}:{port} : {e}")),
    };
    println!("iris-relais sur {adresse}:{port} · genres : {}", noms.join(", "));
    if let Err(e) = servir(ecoute, Reglages::new(genres)).await {
        finir(&e.to_string());
    }
}

fn bon_nom(n: &str) -> bool {
    !n.is_empty() && n.len() <= 24 && n != "relais" && n.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
