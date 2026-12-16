// ou_balise.h — la balise BLE « IO1 » de la commande « ou » : un appareil dit son nom, les capteurs
// (ou-capteur sur les machines) mesurent sa force et en déduisent qui est dans la même pièce.
//
// Format (annonce BLE « legacy », non connectable) :
//   données fabricant, société 0xFFFF (essai/test), contenu  "IO1" + nom ascii  ([a-z0-9_-], 1 à 20 caractères)
//
// Nom : lu dans la NVS (namespace "ou", puis "bion", puis "clavier", clé "nom" — celle que pose le flasher
// d'iris-maille), sinon "bion-" + les 2 derniers octets de l'adresse Bluetooth. ouBaliseNommer() l'écrit.
//
// Pour un firmware qui n'annonce RIEN d'autre en BLE : ouBaliseDemarrer() suffit.
// Un firmware qui annonce déjà ses propres données fabricant 0xFFFF ne peut pas émettre les deux dans la même
// annonce (31 octets, une seule entrée par société côté écouteur) : donner plutôt son adresse MAC au capteur
// (« macs » de ou-capteur.json), ou utiliser ouBaliseDonnees() dans son propre cycle d'annonces.
//
// Bibliothèque BLE unifiée du cœur Arduino-ESP32 4.x (BLE.h, Bluedroid ou NimBLE) : ESP32, ESP32-C3, ESP32-S3 (XIAO…).
#pragma once
#include <Arduino.h>
#include <BLE.h>
#include <Preferences.h>
#include <esp_mac.h>

#define OU_BALISE_VERSION "1.0"
#define OU_SOCIETE 0xFFFF

static String ouNettoyer(const String &s) {
  String r;
  for (size_t i = 0; i < s.length() && r.length() < 20; i++) {
    char c = tolower((unsigned char)s[i]);
    if ((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_' || c == '-') r += c;
    else if (c == ' ') r += '-';
  }
  return r;
}

// le nom de la balise (NVS, sinon dérivé de l'adresse)
static String ouBaliseNom() {
  const char *espaces[] = {"ou", "bion", "clavier"};
  for (const char *e : espaces) {
    Preferences p;
    if (!p.begin(e, true)) continue;
    String n = p.isKey("nom") ? p.getString("nom", "") : "";
    p.end();
    n = ouNettoyer(n);
    if (n.length()) return n;
  }
  uint8_t mac[6] = {0};
  esp_read_mac(mac, ESP_MAC_BT);
  char t[12];
  snprintf(t, sizeof t, "bion-%02x%02x", mac[4], mac[5]);
  return String(t);
}

// enregistre le nom (namespace "ou") : vrai si accepté
static bool ouBaliseNommer(const String &nom) {
  String n = ouNettoyer(nom);
  if (!n.length()) return false;
  Preferences p;
  if (!p.begin("ou", false)) return false;
  bool ok = p.putString("nom", n) > 0;
  p.end();
  return ok;
}

// le contenu des données fabricant, sans la société : "IO1" + nom (à passer avec OU_SOCIETE)
static String ouBaliseDonnees(const String &nom) {
  return String("IO1") + ouNettoyer(nom);
}

// démarre l'annonce (BLE.begin est fait ici s'il ne l'a pas déjà été) ; intervalle en ms ; vrai si elle part
static bool ouBaliseDemarrer(const String &nom, uint16_t intervalle_ms = 250) {
  if (!BLE.isInitialized() && !BLE.begin("")) return false;
  String d = ouBaliseDonnees(nom);
  BLEAdvertisementData ad;
  ad.setFlags(BLEAdvFlag::BrEdrNotSupported);   // simple balise : pas « découvrable »
  ad.setManufacturerData(OU_SOCIETE, (const uint8_t *)d.c_str(), d.length());
  BLEAdvertising adv = BLE.getAdvertising();
  adv.setAdvertisementData(ad);
  adv.setScanResponse(false);
  adv.setType(BLEAdvType::NonConnectable);
  adv.setInterval(intervalle_ms, intervalle_ms + 10);
  return (bool)adv.start();
}
