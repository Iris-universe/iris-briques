# iris-relais

Un seul relais pour les cartes Wi-Fi. Une carte derrière une box (ESP32, Pico W…) ne peut pas être appelée : elle sort
vers le relais, la page aussi, et les deux se retrouvent par une clé de 64 hex qu'eux seuls connaissent. Le relais ne garde
rien sur disque et ne connaît que l'empreinte sha256 des clés.

```
iris-relais --port 8179 --fil ir=IR --fil hid=HID --boite nfc
```

| Sorte | Chemins | Protocole |
|---|---|---|
| **fil** (`--fil ir=IR`) | `/relais/ir/carte`, `/relais/ir/client`, `/relais/ir/ping` | WebSocket. Premier message : `CLE <64 hex>` (10 s, sinon fermé ; clé refusée : 1008 `cle`). Une carte par clé, la nouvelle remplace l'ancienne (1000 `remplacee`). Les clients reçoivent `IR LIEN 1` / `IR LIEN 0`. Ce qu'écrit un client part à la carte (une ligne) ; sans carte : `IR ERREUR carte hors ligne`. Les lignes `IR …` de la carte arrivent à tous les clients de la clé |
| **boîte** (`--boite nfc`) | `POST /relais/nfc/lecture?cle=…`, `GET /relais/nfc/lectures?cle=…&depuis=N`, `GET /relais/nfc/ping` | HTTP. Dépôt en JSON, texte ou formulaire (16 ko), les 100 derniers gardés en mémoire, numérotés |

Les anciens chemins `/<genre>-relais/<rôle>` sont acceptés aussi (un genre par service avant ce relais).

Garde-fous : ping toutes les 20 s (sans pong, fermé), 64 ko par message, 2048 connexions, 256 clients par clé, 512 boîtes.
Un client lent retient celui qui parle 5 s au plus, puis il est lâché.

À mettre derrière un serveur HTTPS, par exemple Caddy :

```
handle /relais/* {
    reverse_proxy 127.0.0.1:8179
}
```

Tests : `cargo test -p iris-relais` (le fil et la boîte de bout en bout sur un port d'essai).
