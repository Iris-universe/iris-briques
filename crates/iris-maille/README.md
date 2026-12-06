# iris-maille

Le protocole **Maille v1** — le maillage Bluetooth du xerboxion (spécification : `docs/protocole/MAILLE-v1.md` de ploxi0n) — et ce qu'il
faut autour pour mettre une carte dans le maillage : **la signer, la provisionner, la vérifier**. Sans dépendance, `no_std` + `alloc`
(fonction `std` par défaut), compile en WASM.

| Module | |
|---|---|
| `morceaux` | §3 : couper un paquet en morceaux BLE de 180 octets (`0xB1`, id, rang, n), recoller (par voisin, oubli à 30 s) |
| `paquet` | §4-§5 : lire et valider un paquet, l'écrire, le texte à relayer (`h - 1`, `c : 1`, champs inconnus gardés), un `Noeud` (dédoublonnage, âge, anti-déluge) comme `ref/c` |
| `signe` | les genres signés par une clé partagée de 32 octets : adresse = `HMAC(clé, "<g>-adresse")[..8]`, commande `HMAC(clé, "<g>1|a|o|i|q|t|x")`, verdict côté appareil (signature, rejeu, fenêtre ±2 min), réponse `HMAC(clé, "<g>1r|r|e")`. Le genre « clavier » du clavier pilotable et de xerchaoxion en est un cas |
| `provision` | ce qu'un nœud ESP32 reçoit au flash : `ckey`, `nom`, `cq` (anti-rejeu = l'heure du flash), d'autres réglages |
| `nvs` | une partition NVS d'ESP-IDF (format v2) : identique octet pour octet à `esp_idf_nvs_partition_gen` (testé, plusieurs pages) |
| `qui` | vérifier une carte par sa console : `qui <défi>` → `qui1 <adresse> <nom> <version> <HMAC(clé, "qui1\|défi\|adresse\|nom\|version")>` |
| `abi`, `wasm` | une seule porte JSON + octets (`mx_tampon`, `mx_appel`, `mx_sortie`) pour une page |

Testé contre : les vecteurs de ploxi0n (`vecteurs-v1.json` : morceaux, relais d'un type inconnu), un paquet signé par le vrai code JS
du ploxion clavier, l'outil NVS d'Espressif, la ligne `qui1` du firmware C++ `esp32-clavier` 2.1.

Pas encore là : la cryptographie des privés (§7 : ECDH P-256, AES-GCM) — un relais et un nœud signé n'en ont pas besoin.

```js
// dans une page : public/wasm/maille.wasm
const x = (await WebAssembly.instantiate(await (await fetch('/wasm/maille.wasm')).arrayBuffer())).instance.exports;
const ecrire = (q, u8) => new Uint8Array(x.memory.buffer, x.mx_tampon(q, u8.length), u8.length).set(u8);
ecrire(0, new TextEncoder().encode(JSON.stringify({ f: 'adresse', cle }))); ecrire(1, new Uint8Array(0));
x.mx_appel(); // 0 = bon
const rep = JSON.parse(new TextDecoder().decode(new Uint8Array(x.memory.buffer, x.mx_sortie(0), x.mx_sortie_len(0))));
```
