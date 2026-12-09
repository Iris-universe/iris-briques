//! Le relais de bout en bout, sur un port d'essai : un genre « fil » et un genre « boîte ».
use futures_util::{SinkExt, StreamExt};
use iris_relais::{servir, Genre, Reglages};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::{connect_async, tungstenite::Message};

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn relais() -> String {
    let ecoute = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let adresse = ecoute.local_addr().unwrap().to_string();
    let mut r = Reglages::new(vec![Genre::fil("ir", "IR"), Genre::boite("nfc")]);
    r.journal = false;
    tokio::spawn(servir(ecoute, r));
    adresse
}

async fn ouvrir(a: &str, chemin: &str, premier: &str) -> Ws {
    let (mut ws, _) = connect_async(format!("ws://{a}{chemin}")).await.unwrap();
    ws.send(Message::text(premier)).await.unwrap();
    ws
}

/// Le prochain message : le texte, ou « FERMÉ <code> <raison> ».
async fn lire(ws: &mut Ws) -> String {
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(3), ws.next()).await.expect("rien reçu") {
            Some(Ok(Message::Text(t))) => return t.to_string(),
            Some(Ok(Message::Close(Some(f)))) => return format!("FERMÉ {} {}", u16::from(f.code), f.reason),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            autre => return format!("FERMÉ {autre:?}"),
        }
    }
}

async fn http(a: &str, requete: String) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect(a).await.unwrap();
    s.write_all(requete.as_bytes()).await.unwrap();
    let mut r = String::new();
    s.read_to_string(&mut r).await.unwrap();
    let code = r[9..12].parse().unwrap();
    (code, r.split_once("\r\n\r\n").map(|x| x.1.to_string()).unwrap_or_default())
}

async fn get(a: &str, chemin: &str) -> (u16, String) {
    http(a, format!("GET {chemin} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")).await
}

async fn post(a: &str, chemin: &str, ct: &str, corps: &str) -> (u16, String) {
    http(a, format!("POST {chemin} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n{corps}", corps.len())).await
}

#[tokio::test]
async fn le_fil() {
    let a = relais().await;
    let cle = "ab".repeat(32);
    assert_eq!(get(&a, "/relais/ir/ping").await, (200, "ok\n".into()));
    assert_eq!(get(&a, "/relais/ir/client").await.0, 426);
    assert_eq!(get(&a, "/relais/inconnu/ping").await.0, 404);

    let mut c1 = ouvrir(&a, "/relais/ir/client", &format!("CLE {cle}")).await;
    assert_eq!(lire(&mut c1).await, "IR LIEN 0");
    c1.send(Message::text("IR X")).await.unwrap();
    assert_eq!(lire(&mut c1).await, "IR ERREUR carte hors ligne");

    // la carte arrive par l'ancien chemin : c'est la même salle
    let mut k1 = ouvrir(&a, "/ir-relais/carte", &format!("CLE {cle}")).await;
    assert_eq!(lire(&mut c1).await, "IR LIEN 1");
    let mut c2 = ouvrir(&a, "/relais/ir/client", &format!("CLE {cle}")).await;
    assert_eq!(lire(&mut c2).await, "IR LIEN 1");
    let mut autre = ouvrir(&a, "/relais/ir/client", &format!("CLE {}", "cd".repeat(32))).await;
    assert_eq!(lire(&mut autre).await, "IR LIEN 0");

    c1.send(Message::text("E 1")).await.unwrap();
    assert_eq!(lire(&mut k1).await, "E 1\n");
    k1.send(Message::text("IR R ok\r\nBRUIT\nIR deux")).await.unwrap();
    for c in [&mut c1, &mut c2] {
        assert_eq!(lire(c).await, "IR R ok");
        assert_eq!(lire(c).await, "IR deux");
    }

    // une carte remplace l'autre : pas de « LIEN 0 » entre les deux
    let mut k2 = ouvrir(&a, "/relais/ir/carte", &format!("CLE {cle}")).await;
    assert_eq!(lire(&mut k1).await, "FERMÉ 1000 remplacee");
    assert_eq!(lire(&mut c1).await, "IR LIEN 1");
    c1.send(Message::text("E 2\n")).await.unwrap();
    assert_eq!(lire(&mut k2).await, "E 2\n");
    k2.close(None).await.unwrap();
    assert_eq!(lire(&mut c1).await, "IR LIEN 0");
    assert_eq!(lire(&mut c2).await, "IR LIEN 1");
    assert_eq!(lire(&mut c2).await, "IR LIEN 0");

    // les refus
    for premier in ["CLE abc".to_string(), format!("CLE {}", "AB".repeat(32)), "BONJOUR".to_string()] {
        assert_eq!(lire(&mut ouvrir(&a, "/relais/ir/carte", &premier).await).await, "FERMÉ 1008 cle");
    }
    assert_eq!(lire(&mut ouvrir(&a, "/relais/ir/autre", &format!("CLE {cle}")).await).await, "FERMÉ 1008 chemin");
}

#[tokio::test]
async fn la_boite() {
    let a = relais().await;
    let cle = "ab".repeat(32);
    assert_eq!(get(&a, "/relais/nfc/ping").await, (200, "ok".into()));
    assert_eq!(get(&a, "/relais/nfc/lectures?cle=abc").await, (403, r#"{"erreur": "cle"}"#.into()));
    assert_eq!(get(&a, &format!("/relais/nfc/lectures?cle={cle}")).await, (200, r#"{"n": 0, "lectures": []}"#.into()));
    assert_eq!(post(&a, &format!("/relais/nfc/lecture?cle={cle}&source=essai"), "application/json", r#"{"uid":"04A1"}"#).await,
        (200, "Reçu (lecture n°1), regarde le PC.".into()));
    assert_eq!(post(&a, &format!("/nfc-relais/lecture?cle={cle}"), "application/x-www-form-urlencoded", "a=1&a=2&b=x+y").await.0, 200);
    assert_eq!(post(&a, &format!("/relais/nfc/lecture?cle={cle}"), "text/plain", &"x".repeat(16385)).await.0, 413);
    let (code, corps) = get(&a, &format!("/relais/nfc/lectures?cle={cle}&depuis=0")).await;
    let j: serde_json::Value = serde_json::from_str(&corps).unwrap();
    assert_eq!((code, &j["n"]), (200, &serde_json::json!(2)));
    assert_eq!(j["lectures"][0]["donnees"], serde_json::json!({"uid": "04A1"}));
    assert_eq!(j["lectures"][0]["url"], serde_json::json!({"source": "essai"}));
    assert_eq!(j["lectures"][1]["donnees"], serde_json::json!({"a": ["1", "2"], "b": "x y"}));
    assert_eq!(j["lectures"][1]["brut"], "a=1&a=2&b=x+y");
    let (_, corps) = get(&a, &format!("/relais/nfc/lectures?cle={cle}&depuis=1")).await;
    assert_eq!(serde_json::from_str::<serde_json::Value>(&corps).unwrap()["lectures"].as_array().unwrap().len(), 1);
}
