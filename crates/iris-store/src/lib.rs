//! Petits utilitaires de fichiers partagés par les apps Iris.
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `%APPDATA%\<app>`
pub fn data_dir(app: &str) -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(app)
}
/// `Documents\<app>`
pub fn documents_dir(app: &str) -> PathBuf {
    dirs::document_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Documents")).join(app)
}
/// `Musique\<app>`
pub fn music_dir(app: &str) -> PathBuf {
    dirs::audio_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Music")).join(app)
}

/// Lit un JSON (tolère le BOM UTF-8). `None` si absent ou illisible.
pub fn read_json(f: &Path) -> Option<Value> {
    let s = std::fs::read_to_string(f).ok()?;
    serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()
}

/// Imbrication maximale que [`read_json`] sait relire (limite de serde_json).
const MAX_DEPTH: usize = 127;

fn too_deep(v: &Value, left: usize) -> bool {
    match v {
        Value::Array(a) => left == 0 || a.iter().any(|x| too_deep(x, left - 1)),
        Value::Object(o) => left == 0 || o.values().any(|x| too_deep(x, left - 1)),
        _ => false,
    }
}

/// Écrit un JSON de façon atomique (fichier temporaire puis renommage), en créant le dossier.
///
/// En cas d'erreur, l'ancien contenu reste en place et le fichier temporaire est effacé. Plusieurs écritures
/// simultanées du même fichier ne se mélangent pas : la dernière renommée gagne.
pub fn write_json(f: &Path, v: &Value) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static RENAME: std::sync::Mutex<()> = std::sync::Mutex::new(()); // Windows refuse deux remplacements simultanés

    if too_deep(v, MAX_DEPTH) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "JSON trop imbriqué : il ne pourrait pas être relu"));
    }
    let text = serde_json::to_string_pretty(v)?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    // Nom propre à cette écriture, pour ne pas partager le fichier temporaire d'une autre (thread ou appli).
    let mut tmp = f.as_os_str().to_owned();
    tmp.push(format!(".{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    let done = write_synced(&tmp, text.as_bytes()).and_then(|_| {
        let _g = RENAME.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::rename(&tmp, f)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Le contenu doit être sur le disque avant le renommage : sinon une coupure de courant laisse un fichier vide.
fn write_synced(f: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut h = std::fs::File::create(f)?;
    h.write_all(data)?;
    h.sync_all()
}

/// Chemin Windows avec des `\` uniquement (l'Explorateur refuse les `/` et ouvre alors un dossier par défaut).
fn win_path(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\")
}

/// Ouvre un fichier (raccourci .lnk compris) ou un dossier avec l'Explorateur.
pub fn open_path(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(win_path(p)).spawn();
}
/// Ouvre l'Explorateur avec le fichier sélectionné.
pub fn show_in_folder(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", win_path(p))).spawn();
}
/// Ouvre une URL http(s) dans le navigateur par défaut.
pub fn open_url(url: &str) {
    if url.starts_with("http://") || url.starts_with("https://") {
        let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_roundtrip() {
        let d = std::env::temp_dir().join(format!("iris-store-test-{}", std::process::id()));
        let f = d.join("a.json");
        let v = serde_json::json!({ "x": 1, "s": "é" });
        super::write_json(&f, &v).unwrap();
        assert_eq!(super::read_json(&f), Some(v));
        let _ = std::fs::remove_dir_all(d);
    }
}
