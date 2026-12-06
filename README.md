# iris-briques

Briques Rust réutilisables pour les apps Iris (Rust + Tauri 2 sur Windows, et des briques sans dépendance qui compilent aussi en WASM pour les pages du xerboxion).

| Crate | Rôle |
|---|---|
| [`iris-decode`](crates/iris-decode) | Décode MP3, AAC/M4A, FLAC, WAV, OGG et AIFF en PCM stéréo `f32` (symphonia), puis rééchantillonne (rubato, FFT) |
| [`iris-store`](crates/iris-store) | JSON lu et écrit de façon atomique, dossiers de données (`%APPDATA%`, Documents, Musique), ouverture d'un dossier ou d'une URL |
| [`iris-link`](crates/iris-link) | Rend une app Tauri pilotable par un assistant IA via un named pipe (`\\.\pipe\iris-link-<id>`), avec un manifeste d'outils, l'exécution des outils dans la page (`window.irisAgent`) et une capture de la fenêtre en PNG. Module `host` : côté assistant (découverte des apps, outils au format OpenAI Responses, appels avec lancement automatique, questions envoyées par les apps). Profil local facultatif `%APPDATA%\IrisLink\profils\<id>.md`, ajouté aux consignes |
| [`iris-secrets`](crates/iris-secrets) | Secrets chiffrés pour l'utilisateur Windows courant (DPAPI), et lecture des secrets `safeStorage` d'une ancienne app Electron |
| [`iris-ble`](crates/iris-ble) | Périphérique Bluetooth LE Windows (serveur GATT WinRT) : un service = tuyau d'octets avec un téléphone (écriture → PC, notification → téléphone). Exe `iris-ble` piloté en JSON par stdin/stdout depuis une autre app (Electron…), `--check` = rôle périphérique supporté ? |
| [`iris-maille`](crates/iris-maille) | Le protocole **Maille v1** (maillage Bluetooth du xerboxion) : morceaux BLE, paquets, décision de relais ; les genres **signés HMAC** (comme « clavier ») ; la **provision** d'un nœud ESP32 (partition NVS écrite octet pour octet comme `esp_idf_nvs_partition_gen`) ; la vérification **« qui ? »** d'une carte (preuve qu'elle a la clé). Sans dépendance, `no_std` + `alloc`, WASM (`mx_appel`) |
| [`iris-flash`](crates/iris-flash) | Flasher des cartes **sans entrée-sortie** (le transport est fourni : Web Serial, WebUSB, port natif, banc) : ESP32/S2/S3/C3 par la ROM (comme esptool sans stub, MD5), Pico RP2040/RP2350 par PICOBOOT (comme picotool), Arduino STK500, USBasp, Digispark micronucleus ; Intel HEX, UF2, partitions ESP. Sans dépendance, WASM (`fl_*`) |
| [`iris-mcrender`](crates/iris-mcrender) | Le vrai rendu de Minecraft Java 26.1.2 sans fenêtre : un tournage JSON (monde ou serveur, caméra scriptée, commandes) devient un MP4 ou un PNG. Client Fabric caché + CLI `mcrender` |

## Utilisation

```toml
[dependencies]
iris-decode = { git = "https://github.com/Iris-universe/iris-briques" }
iris-link   = { git = "https://github.com/Iris-universe/iris-briques" }
```

Pour développer en local, on peut aussi pointer vers une copie du dépôt : `{ path = "../iris-briques/crates/iris-link" }`.

### iris-link

```rust
fn tools() -> serde_json::Value {
    let obj = iris_link::obj;
    serde_json::json!([
        { "name": "get_state", "description": "État de l'écran", "parameters": obj(json!({}), json!([])) },
        { "name": "screenshot", "description": "Capture PNG", "parameters": obj(json!({}), json!([])) },
    ])
}

tauri::Builder::default()
    .invoke_handler(tauri::generate_handler![
        iris_link::commands::agent_reply,
        iris_link::commands::assistant_ask,
    ])
    .setup(|app| {
        iris_link::start(app.handle(), iris_link::AppInfo {
            id: "monapp", name: "Mon App",
            description: "Ce que fait l'app.",
            instructions: "Consignes pour l'assistant.",
            tools: tools(),
        });
        Ok(())
    })
```

Les outils déclarés, sauf `screenshot` et `show_window`, sont exécutés dans l'interface. Rust émet l'évènement `agent-call` `{ id, kind, tool, args }` à destination de la fenêtre `main`. La page appelle alors `window.irisAgent[tool](args)` et renvoie le résultat avec `invoke('agent_reply', { id, result })`. Quand `kind` vaut `"ui"`, il s'agit d'un outil générique (`get_screen`, `click`, `type_text`, `press_key`, `scroll`, `list_elements`, `execute_javascript`), exécuté par le script de pont de la page.

## Licence

MIT
