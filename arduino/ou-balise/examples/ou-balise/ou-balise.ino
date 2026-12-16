// ou-balise : un ESP32 / XIAO qui ne fait que dire son nom en Bluetooth, pour la commande « ou »
// (ses appareils se situent seuls). Voir ../../src/ou_balise.h pour le format.
//
// Console série 115200 :  nom <nouveau-nom>   ·   nom   ·   aide
// Le nom vient de la NVS (posé par le flasher d'iris-maille, ou par la commande « nom »), sinon bion-xxxx.
// Compilation : arduino-cli compile -b esp32:esp32:XIAO_ESP32S3 --library ../.. .   (ou ESP32C3, esp32)
#include <BLE.h>           // avant ou_balise.h : la détection des bibliothèques ne lit que le .ino
#include <Preferences.h>
#include <ou_balise.h>

String nom;

void setup() {
  Serial.begin(115200);
  nom = ouBaliseNom();
  bool ok = ouBaliseDemarrer(nom);
  Serial.printf("ou-balise %s : balise IO1%s %s\n", OU_BALISE_VERSION, nom.c_str(), ok ? "émise" : "IMPOSSIBLE");
}

void loop() {
  static String ligne;
  while (Serial.available()) {
    char c = Serial.read();
    if (c != '\n' && c != '\r') { if (ligne.length() < 64) ligne += c; continue; }
    ligne.trim();
    if (ligne == "nom") Serial.printf("nom %s\n", nom.c_str());
    else if (ligne.startsWith("nom ")) {
      if (ouBaliseNommer(ligne.substring(4))) {
        Serial.println("ok, redémarrage");
        delay(100);
        ESP.restart();
      } else Serial.println("nom refusé ([a-z0-9_-], 1 à 20)");
    } else if (ligne.length()) Serial.println("commandes : nom · nom <nouveau-nom>");
    ligne = "";
  }
  delay(20);
}
