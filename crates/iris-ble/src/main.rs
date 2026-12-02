//! `iris-ble` : périphérique BLE piloté par une autre app (Electron…) en JSON, une ligne par message.
//!
//! Lancement : `iris-ble --service <uuid> --rx <uuid> --tx <uuid>` (ou `iris-ble --check`).
//!
//! stdout (évènements) :
//!   {"ev":"ready"}                                   service publié
//!   {"ev":"adv","status":"Started"}                  état de la publicité
//!   {"ev":"subscribed","client":"…","max":182}       téléphone connecté et abonné
//!   {"ev":"unsubscribed","client":"…"}
//!   {"ev":"data","client":"…","b64":"…"}             octets écrits par le téléphone
//!   {"ev":"error","msg":"…"}  /  {"ev":"fatal","msg":"…"} (puis sortie)
//! stdin (commandes) :
//!   {"cmd":"send","client":"…","b64":"…"}            une notification (≤ max octets)
//!   {"cmd":"stop"}
//! Le programme s'arrête quand stdin se ferme (l'app parente a quitté).

use std::io::{BufRead, Write};
use std::sync::mpsc;

use base64::Engine;
use iris_ble::{parse_uuid, peripheral_supported, Event, Peripheral};
use serde_json::{json, Value};

fn out(v: Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn main() {

    if std::env::args().any(|a| a == "--check") {
        match peripheral_supported() {
            Ok(ok) => out(json!({ "ev": "check", "peripheral": ok })),
            Err(e) => out(json!({ "ev": "check", "peripheral": false, "msg": e })),
        }
        return;
    }

    let uuids = (|| -> Result<_, String> {
        let get = |n: &str| arg(n).ok_or_else(|| format!("argument {n} manquant"));
        Ok((parse_uuid(&get("--service")?)?, parse_uuid(&get("--rx")?)?, parse_uuid(&get("--tx")?)?))
    })();
    let (service, rx, tx) = match uuids {
        Ok(u) => u,
        Err(e) => return out(json!({ "ev": "fatal", "msg": e })),
    };

    match peripheral_supported() {
        Ok(true) => {}
        Ok(false) => return out(json!({ "ev": "fatal", "msg": "cet adaptateur Bluetooth ne sait pas jouer le rôle de périphérique" })),
        Err(e) => return out(json!({ "ev": "fatal", "msg": format!("pas d'adaptateur Bluetooth : {e}") })),
    }

    let peripheral = match Peripheral::start(service, rx, tx, move |e| match e {
        Event::Advertising(s) => out(json!({ "ev": "adv", "status": s })),
        Event::Subscribed { client, max } => out(json!({ "ev": "subscribed", "client": client, "max": max })),
        Event::Unsubscribed { client } => out(json!({ "ev": "unsubscribed", "client": client })),
        Event::Data { client, bytes } => {
            out(json!({ "ev": "data", "client": client, "b64": B64.encode(bytes) }))
        }
    }) {
        Ok(p) => p,
        Err(e) => return out(json!({ "ev": "fatal", "msg": e })),
    };
    out(json!({ "ev": "ready" }));

    // Les envois sont faits dans l'ordre, un par un, sur ce fil.
    let (send_tx, send_rx) = mpsc::channel::<(String, Vec<u8>)>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            match v["cmd"].as_str() {
                Some("send") => {
                    let client = v["client"].as_str().unwrap_or_default().to_string();
                    match B64.decode(v["b64"].as_str().unwrap_or_default()) {
                        Ok(bytes) => {
                            let _ = send_tx.send((client, bytes));
                        }
                        Err(_) => out(json!({ "ev": "error", "msg": "base64 invalide" })),
                    }
                }
                Some("stop") => break,
                _ => {}
            }
        }
        // stdin fermé : on s'arrête (le canal se ferme, la boucle principale aussi)
    });

    for (client, bytes) in send_rx {
        if let Err(e) = peripheral.send(&client, &bytes) {
            out(json!({ "ev": "error", "msg": format!("envoi : {e}"), "client": client }));
        }
    }
    peripheral.stop();
}
