# iris-flash

Flasher des cartes, **sans entrée-sortie** : le protocole est une fonction `async` qui demande au transport ce qu'il lui faut
(`Ecrire`, `Lire`, `Signaux` DTR/RTS, `Debit`, `UsbControle`, `UsbEnvoyer`, `UsbRecevoir`, `Heure`…) ; l'appelant le fait et répond.
Aucun exécuteur, aucune dépendance : le même code tourne dans une page (Web Serial / WebUSB, `flasher.wasm`), un programme natif ou un banc.

| | carte | transport | comme |
|---|---|---|---|
| `esp` | ESP32, S2, S3, C3, C6… | fil série, reset DTR/RTS (ou USB-Serial-JTAG) | esptool en mode ROM : SYNC, puce, débit, SPI_ATTACH, FLASH_BEGIN/DATA (1 Ko), MD5, reset |
| `pico` | RP2040, RP2350 en BOOTSEL | WebUSB (interface PICOBOOT) | picotool : effacer/écrire par secteur, relire, redémarrer |
| `avr::flasher_stk500` | Arduino (optiboot) | fil série | `avrdude -c arduino` |
| `avr::flasher_usbasp` | AVR nus (ISP) | WebUSB | `avrdude -c usbasp` |
| `avr::flasher_micronucleus` | Digispark ATtiny85 | WebUSB | `micronucleus` (v2, vecteur de reset déplacé) |
| `plan` | ESP32 | — | quel fichier va où (sortie d'Arduino, image « merged »), la partition NVS, y poser la provision d'iris-maille |
| `verifier` | tout nœud qui parle « qui » | fil série | — |

Testé contre de faux appareils écrits d'après esptool, picoboot.h, avrdude et micronucleus, et contre **la vraie ROM de l'ESP32**
(QEMU d'Espressif) : 1,5 Mo écrits et vérifiés par MD5.

La page : `abi::commencer(demande, octets)` puis, en boucle, `abi::avancer` (la requête en JSON + octets) et `Tache::repondre`.
En WASM : `fl_commencer`, `fl_avancer`, `fl_repondre(code, nombre)`, `fl_appel` (et toutes les fonctions `mx_*` d'iris-maille).
