//! Les promesses d'iris-store, une par section. Chaque test marqué « bug » échouait avant son correctif.
use iris_store::{read_json, write_json};
use serde_json::{json, Value};
use std::path::PathBuf;

/// Dossier temporaire effacé à la fin du test.
struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("iris-store-inv-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn nested(depth: usize) -> Value {
    (0..depth).fold(json!(1), |v, _| json!([v]))
}

// ---- 1. Ce qui est écrit se relit à l'identique

/// Bug : le dernier chiffre d'un f64 pouvait changer à la relecture (réglages, notes, positions qui dérivent).
#[test]
fn les_nombres_se_relisent_au_bit_pres() {
    let d = Dir::new("nombres");
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    let v: Vec<f64> = (0..20_000)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            f64::from_bits(s)
        })
        .filter(|x| x.is_finite())
        .collect();
    let f = d.0.join("a.json");
    write_json(&f, &json!(v)).unwrap();
    let back = read_json(&f).unwrap();
    let wrong = back.as_array().unwrap().iter().zip(&v).filter(|(a, b)| a.as_f64().unwrap().to_bits() != b.to_bits()).count();
    assert_eq!(wrong, 0, "nombres changés sur {}", v.len());
}

#[test]
fn les_textes_et_extremes_se_relisent() {
    let d = Dir::new("textes");
    let f = d.0.join("sous/dossier/é à.json");
    let v = json!({ "": null, "a\u{0}\u{feff}\"\\\n": "\u{1F3B5}\u{2028}", "max": u64::MAX, "min": i64::MIN, "vide": [[], {}] });
    write_json(&f, &v).unwrap();
    assert_eq!(read_json(&f), Some(v));
}

// ---- 2. Une écriture acceptée est relisible

/// Bug : un JSON trop imbriqué remplaçait l'ancien contenu, puis `read_json` rendait `None`.
#[test]
fn un_json_illisible_est_refuse_sans_toucher_l_ancien() {
    let d = Dir::new("profond");
    let f = d.0.join("a.json");
    write_json(&f, &nested(127)).unwrap();
    assert_eq!(read_json(&f), Some(nested(127)));
    assert!(write_json(&f, &nested(128)).is_err());
    assert_eq!(read_json(&f), Some(nested(127)));
}

// ---- 3. Une écriture ratée garde l'ancien contenu et ne laisse rien

/// Bug : le fichier temporaire restait à côté.
#[test]
fn une_ecriture_ratee_ne_laisse_pas_de_temporaire() {
    let d = Dir::new("ratee");
    std::fs::create_dir_all(d.0.join("cible/contenu")).unwrap(); // renommer par-dessus un dossier échoue
    assert!(write_json(&d.0.join("cible"), &json!(1)).is_err());
    assert_eq!(d.names(), ["cible"]);
    assert!(d.0.join("cible/contenu").is_dir());
}

// ---- 4. Des écritures simultanées ne se mélangent pas

/// Bug : toutes passaient par le même `a.json.tmp` (contenus mélangés, renommage d'un fichier déjà parti).
#[test]
fn ecritures_simultanees() {
    let d = Dir::new("simultanees");
    let f = d.0.join("a.json");
    let value = |t: usize| json!({ "t": t, "data": vec![t; 200 * (t + 1)] });
    write_json(&f, &value(0)).unwrap();
    std::thread::scope(|s| {
        for t in 0..6 {
            let f = &f;
            s.spawn(move || {
                for _ in 0..25 {
                    write_json(f, &value(t)).expect("écriture refusée");
                    let v = read_json(f).expect("fichier illisible");
                    assert_eq!(v, value(v["t"].as_u64().unwrap() as usize));
                }
            });
        }
    });
    assert_eq!(d.names(), ["a.json"]);
}

// ---- 5. Une coupure de courant ne vide pas le fichier

/// Bug : le renommage partait sans que le contenu soit forcé sur le disque. Une vraie coupure ne se joue pas dans
/// un test : on relance ce test sous strace et on vérifie l'ordre des appels système (sauté si strace est absent).
#[cfg(target_os = "linux")]
#[test]
fn le_contenu_est_sur_le_disque_avant_le_renommage() {
    if let Ok(f) = std::env::var("IRIS_STORE_SOUS_STRACE") {
        write_json(&PathBuf::from(f), &json!({ "x": 1 })).unwrap();
        return;
    }
    let d = Dir::new("strace");
    let log = d.0.join("strace.log");
    let run = std::process::Command::new("strace")
        .args(["-f", "-e", "trace=fsync,fdatasync,rename,renameat,renameat2", "-o"])
        .arg(&log)
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "le_contenu_est_sur_le_disque_avant_le_renommage"])
        .env("IRIS_STORE_SOUS_STRACE", d.0.join("a.json"))
        .output();
    if !run.is_ok_and(|o| o.status.success()) {
        eprintln!("strace absent ou interdit : test sauté");
        return;
    }
    let log = std::fs::read_to_string(log).unwrap();
    let rename = log.find("rename").expect("aucun renommage vu");
    assert!(log[..rename].contains("sync("), "renommé sans synchroniser :\n{log}");
}

// ---- 6. Un fichier hostile donne `None`, jamais de panique

#[test]
fn les_fichiers_hostiles_donnent_none() {
    let d = Dir::new("hostiles");
    let f = d.0.join("a.json");
    let deep = "[".repeat(1_000_000);
    let cases: [&[u8]; 8] = [b"", b"\xef\xbb\xbf", b"{\"a\":1", b"{} {}", b"\xff\xfe{\0}\0", b"\0\0\0\0", b"1e999", deep.as_bytes()];
    for c in cases {
        std::fs::write(&f, c).unwrap();
        assert_eq!(read_json(&f), None, "{:?}", &c[..c.len().min(20)]);
    }
    assert_eq!(read_json(&d.0), None);
    assert_eq!(read_json(&d.0.join("absent.json")), None);
    std::fs::write(&f, b"\xef\xbb\xbf{\"a\":1}").unwrap();
    assert_eq!(read_json(&f), Some(json!({ "a": 1 })));
}
