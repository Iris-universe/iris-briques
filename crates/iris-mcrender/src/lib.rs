//! iris-mcrender : le vrai rendu de Minecraft Java, sans fenêtre.
//!
//! Une « caméra » = un client Minecraft 26.1.2 (Fabric + le mod `mod/`) lancé une
//! fois, fenêtre cachée, qui reste ouvert et reçoit des tournages en JSON sur un port
//! local. Chaque tournage ouvre un monde (copie) ou rejoint un serveur, place la
//! caméra, joue des commandes et écrit un MP4 (ffmpeg) ou un PNG.
//!
//! ```no_run
//! let cfg = iris_mcrender::Config::default();
//! let job = serde_json::json!({
//!     "world": {"new": "flat"}, "output": "C:/tmp/plan.png", "size": [1280, 720],
//!     "camera": {"pos": [0, -55, -8], "look": [0, -60, 0]}
//! });
//! let result = iris_mcrender::render(&cfg, &job, &mut |m| eprintln!("{m}")).unwrap();
//! println!("{result}");
//! ```

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

pub const DEFAULT_PORT: u16 = 25790;
const FFMPEG_URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

pub type Result<T> = std::result::Result<T, String>;

/// Réglages de la caméra (variables d'environnement `MCRENDER_*` prises par défaut).
#[derive(Clone, Debug)]
pub struct Config {
    /// Dossier du mod Fabric (projet Gradle).
    pub mod_dir: PathBuf,
    /// Données : dossier du jeu (`game/`), journaux, ffmpeg téléchargé.
    pub data_dir: PathBuf,
    /// Port TCP local du pilotage.
    pub port: u16,
    /// Fenêtre visible (débogage).
    pub visible: bool,
    /// Mods Fabric en plus (jars 26.1.2), par ex. le mod Janus.
    pub mods: Vec<PathBuf>,
    /// ffmpeg imposé (sinon PATH, puis copie téléchargée).
    pub ffmpeg: Option<PathBuf>,
    /// Mémoire max de Java.
    pub memory: String,
    /// Portable à deux GPU : demander la carte dédiée pour java.exe (préférence Windows).
    pub high_performance_gpu: bool,
}

impl Default for Config {
    fn default() -> Self {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        Config {
            mod_dir: env("MCRENDER_MOD").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("mod")),
            data_dir: env("MCRENDER_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("iris-mcrender")),
            port: env("MCRENDER_PORT").and_then(|v| v.to_str()?.parse().ok()).unwrap_or(DEFAULT_PORT),
            visible: false,
            mods: vec![],
            ffmpeg: env("MCRENDER_FFMPEG").map(PathBuf::from),
            memory: "4G".into(),
            high_performance_gpu: env("MCRENDER_GPU").map(|v| v != "default").unwrap_or(true),
        }
    }
}

// ── Pilotage ────────────────────────────────────────────────────────────────

/// Une requête JSON, une réponse JSON (une ligne chacune).
pub fn request(port: u16, req: &Value, timeout: Duration) -> Result<Value> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| format!("caméra injoignable : {e}"))?;
    stream.set_read_timeout(Some(timeout)).ok();
    let mut w = stream.try_clone().map_err(|e| e.to_string())?;
    w.write_all(format!("{req}\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| format!("pas de réponse de la caméra : {e}"))?;
    serde_json::from_str(&line).map_err(|e| format!("réponse illisible ({e}) : {line}"))
}

/// État de la caméra, ou `None` si elle ne tourne pas.
pub fn ping(cfg: &Config) -> Option<Value> {
    request(cfg.port, &json!({"cmd": "ping"}), Duration::from_secs(3)).ok()
}

/// Tourne un plan : démarre la caméra si besoin, attend la fin, renvoie le résultat
/// (`{"ok":true,"output":...,"frames":...}` ou `{"ok":false,"error":...}`).
pub fn render(cfg: &Config, job: &Value, log: &mut dyn FnMut(&str)) -> Result<Value> {
    start(cfg, log)?;
    request(cfg.port, &json!({"cmd": "render", "job": job}), Duration::from_secs(4 * 3600))
}

/// Démarre la caméra (ou la relance si le mod a changé, ou si les réglages diffèrent).
pub fn start(cfg: &Config, log: &mut dyn FnMut(&str)) -> Result<Value> {
    let launch_file = cfg.mod_dir.join("build").join("mcrender-launch.json");
    if let Some(p) = ping(cfg) {
        let st = read_state(cfg);
        let same = st["visible"] == json!(cfg.visible)
            && st["mods"] == json!(mod_state(cfg))
            && st["built"] == json!(mtime_secs(&launch_file))
            && !mod_outdated(cfg);
        if same {
            return if p["ready"] == json!(true) { Ok(p) } else { wait_ready(cfg, None, log) };
        }
        log("caméra relancée (mod modifié ou autres réglages)");
        stop(cfg)?;
    }
    let launch = build(cfg, log)?;
    let ffmpeg = find_ffmpeg(cfg, log)?;
    log("démarrage de Minecraft (fenêtre cachée)…");
    let child = spawn(cfg, &launch, &ffmpeg)?;
    let state = json!({
        "pid": child.id(), "port": cfg.port, "visible": cfg.visible,
        "mods": mod_state(cfg), "built": mtime_secs(&launch_file),
    });
    fs::write(cfg.data_dir.join("camera.json"), state.to_string()).map_err(|e| e.to_string())?;
    wait_ready(cfg, Some(child), log)
}

/// Arrête la caméra.
pub fn stop(cfg: &Config) -> Result<()> {
    if ping(cfg).is_none() {
        return Ok(());
    }
    let _ = request(cfg.port, &json!({"cmd": "quit"}), Duration::from_secs(5));
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if ping(cfg).is_none() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    if let Some(pid) = read_state(cfg)["pid"].as_u64() {
        let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).output();
    }
    Ok(())
}

/// Journal du client Minecraft (dernières lignes).
pub fn log_tail(cfg: &Config, lines: usize) -> String {
    let text = fs::read_to_string(cfg.data_dir.join("client.log")).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn wait_ready(cfg: &Config, mut child: Option<Child>, log: &mut dyn FnMut(&str)) -> Result<Value> {
    let t0 = Instant::now();
    let end = t0 + Duration::from_secs(240);
    let mut said = false;
    while Instant::now() < end {
        if let Some(p) = ping(cfg) {
            if p["ready"] == json!(true) {
                log(&format!("caméra prête en {:.0} s ({})", t0.elapsed().as_secs_f32(), p["gpu"].as_str().unwrap_or("?")));
                return Ok(p);
            }
            if !said {
                log("chargement des ressources du jeu…");
                said = true;
            }
        }
        if let Some(c) = child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                return Err(format!("Minecraft s'est arrêté ({status}) :\n{}", log_tail(cfg, 40)));
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    Err(format!("la caméra ne démarre pas :\n{}", log_tail(cfg, 40)))
}

// ── Construction du mod et lancement ────────────────────────────────────────

fn mod_list(cfg: &Config) -> Vec<String> {
    cfg.mods.iter().map(|p| p.to_string_lossy().into_owned()).collect()
}

/// Mods en plus avec leur date : un jar recompilé relance la caméra.
fn mod_state(cfg: &Config) -> Vec<String> {
    cfg.mods.iter().map(|p| format!("{}|{}", p.display(), mtime_secs(p))).collect()
}

fn read_state(cfg: &Config) -> Value {
    fs::read_to_string(cfg.data_dir.join("camera.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn mtime(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn mtime_secs(p: &Path) -> u64 {
    mtime(p).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

fn newest(dir: &Path) -> Option<SystemTime> {
    let mut best = mtime(dir);
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let t = if p.is_dir() { newest(&p) } else { mtime(&p) };
            best = best.max(t);
        }
    }
    best
}

/// Sources du mod plus récentes que sa dernière construction.
fn mod_outdated(cfg: &Config) -> bool {
    let built = mtime(&cfg.mod_dir.join("build").join("mcrender-launch.json"));
    let src = [newest(&cfg.mod_dir.join("src")), mtime(&cfg.mod_dir.join("build.gradle")), mtime(&cfg.mod_dir.join("gradle.properties"))]
        .into_iter()
        .flatten()
        .max();
    match (built, src) {
        (Some(b), Some(s)) => s > b,
        _ => true,
    }
}

fn build(cfg: &Config, log: &mut dyn FnMut(&str)) -> Result<Value> {
    let file = cfg.mod_dir.join("build").join("mcrender-launch.json");
    if mod_outdated(cfg) {
        log("compilation du mod (Gradle)…");
        fs::create_dir_all(&cfg.data_dir).map_err(|e| e.to_string())?;
        // Chemin complet : avec NoDefaultCurrentDirectoryInExePath, le dossier courant n'est pas cherché.
        let out = Command::new(cfg.mod_dir.join("gradlew.bat"))
            .args(["mcrenderLaunch", "-q", "--console=plain"])
            .current_dir(&cfg.mod_dir)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Gradle introuvable : {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: Vec<&str> = err.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(format!("compilation du mod impossible :\n{}", tail.join("\n")));
        }
    }
    let text = fs::read_to_string(&file).map_err(|e| format!("{} : {e}", file.display()))?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Argument d'un fichier @argfile de Java : entre guillemets, `\` et `"` échappés.
fn quote(a: &str) -> String {
    format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\""))
}

fn spawn(cfg: &Config, launch: &Value, ffmpeg: &Path) -> Result<Child> {
    let game = cfg.data_dir.join("game");
    fs::create_dir_all(&game).map_err(|e| e.to_string())?;
    seed_options(&game)?;
    let strs = |v: &Value| -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
    let mut args = vec![format!("-Xmx{}", cfg.memory)];
    args.extend(strs(&launch["jvmArgs"]).into_iter().filter(|a| !a.starts_with('@') && !a.starts_with("-Duser.")));
    args.push(format!("-Dmcrender.port={}", cfg.port));
    args.push(format!("-Dmcrender.hidden={}", !cfg.visible));
    args.push(format!("-Dmcrender.ffmpeg={}", ffmpeg.display()));
    if !cfg.mods.is_empty() {
        args.push(format!("-Dfabric.addMods={}", mod_list(cfg).join(";")));
    }
    // Options Java en plus (débogage : -Dmcrender.debug=true journalise le tournage image par image).
    if let Ok(extra) = std::env::var("MCRENDER_JAVA_OPTS") {
        args.extend(extra.split_whitespace().map(String::from));
    }
    args.push("-cp".into());
    args.push(strs(&launch["classpath"]).join(";"));
    args.push(launch["mainClass"].as_str().ok_or("mainClass absent")?.to_string());
    args.extend(strs(&launch["args"]));
    args.extend(["--gameDir".into(), game.to_string_lossy().into_owned(), "--username".into(), "McRender".into()]);
    let argfile = cfg.data_dir.join("java.args");
    let body: Vec<String> = args.iter().map(|a| quote(a)).collect();
    fs::write(&argfile, body.join("\n")).map_err(|e| e.to_string())?;

    let java = launch["java"].as_str().ok_or("java absent de mcrender-launch.json")?;
    if cfg.high_performance_gpu {
        prefer_high_performance_gpu(Path::new(java));
    }
    let logf = fs::File::create(cfg.data_dir.join("client.log")).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    std_handles_not_inherited();
    let mut cmd = Command::new(java);
    cmd.arg(format!("@{}", argfile.display()))
        .current_dir(&game)
        .stdin(Stdio::null())
        .stdout(logf.try_clone().map_err(|e| e.to_string())?)
        .stderr(logf);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().map_err(|e| format!("lancement de Java impossible ({java}) : {e}"))
}

/// Portables à deux GPU : Windows donne la puce intégrée à java.exe. Comme le lanceur
/// officiel de Minecraft pour ses propres Java, on demande la carte « hautes
/// performances » (Paramètres > Système > Affichage > Graphiques), sans toucher à
/// une préférence déjà choisie.
fn prefer_high_performance_gpu(java: &Path) {
    const KEY: &str = r"HKCU\Software\Microsoft\DirectX\UserGpuPreferences";
    let name = java.to_string_lossy().into_owned();
    let exists = Command::new("reg").args(["query", KEY, "/v", &name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if exists.map(|s| s.success()).unwrap_or(true) {
        return;
    }
    let _ = Command::new("reg")
        .args(["add", KEY, "/v", &name, "/t", "REG_SZ", "/d", "GpuPreference=2;", "/f"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Sans ça, Java hérite de la sortie du terminal (CreateProcess hérite de toutes les
/// poignées héritables) et `mcrender start` ne rend la main qu'à l'arrêt du jeu.
#[cfg(windows)]
fn std_handles_not_inherited() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n: u32) -> isize;
        fn SetHandleInformation(h: isize, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    for n in [-10i32, -11, -12] {
        // SAFETY : poignées standard du processus, seul leur drapeau d'héritage change.
        unsafe {
            let h = GetStdHandle(n as u32);
            if h != 0 && h != -1 {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// options.txt du jeu : pas d'écran d'accueil, pas de son, pas de bridage quand la fenêtre n'a pas le focus.
fn seed_options(game: &Path) -> Result<()> {
    let path = game.join("options.txt");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let wanted = [
        ("onboardAccessibility", "false"),
        ("pauseOnLostFocus", "false"),
        ("soundCategory_master", "0.0"),
        ("tutorialStep", "none"),
        ("joinedFirstServer", "true"),
        ("skipMultiplayerWarning", "true"),
        ("realmsNotifications", "false"),
        ("inactivityFpsLimit", "\"minimized\""),
        ("chunkSectionFadeInTime", "0.0"),
        ("enableVsync", "false"),
        ("maxFps", "260"),
        ("showAutosaveIndicator", "false"),
    ];
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| !wanted.iter().any(|(k, _)| l.starts_with(&format!("{k}:"))))
        .map(String::from)
        .collect();
    lines.extend(wanted.iter().map(|(k, v)| format!("{k}:{v}")));
    fs::write(&path, lines.join("\n") + "\n").map_err(|e| e.to_string())
}

// ── ffmpeg ──────────────────────────────────────────────────────────────────

/// ffmpeg : imposé, sinon dans le PATH, sinon copie téléchargée (gyan.dev, une fois).
pub fn find_ffmpeg(cfg: &Config, log: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    if let Some(p) = &cfg.ffmpeg {
        return if p.is_file() { Ok(p.clone()) } else { Err(format!("ffmpeg introuvable : {}", p.display())) };
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join("ffmpeg.exe");
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    let dir = cfg.data_dir.join("ffmpeg");
    let exe = dir.join("ffmpeg.exe");
    if exe.is_file() {
        return Ok(exe);
    }
    log("téléchargement de ffmpeg (une seule fois, ~100 Mo)…");
    let tmp = dir.join("telechargement");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let zip = tmp.join("ffmpeg.zip");
    let ok = Command::new("curl.exe")
        .args(["-L", "--fail", "--silent", "--show-error", "-o"])
        .arg(&zip)
        .arg(FFMPEG_URL)
        .status()
        .map_err(|e| format!("curl.exe : {e}"))?;
    if !ok.success() {
        return Err(format!("téléchargement de ffmpeg impossible ({FFMPEG_URL})"));
    }
    let ok = Command::new("tar.exe").arg("-xf").arg(&zip).arg("-C").arg(&tmp).status().map_err(|e| format!("tar.exe : {e}"))?;
    if !ok.success() {
        return Err("décompression de ffmpeg impossible".into());
    }
    let found = find_file(&tmp, "ffmpeg.exe").ok_or("ffmpeg.exe absent de l'archive")?;
    fs::copy(&found, &exe).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(&tmp);
    Ok(exe)
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            return Some(p);
        }
    }
    None
}

// ── Tournages ───────────────────────────────────────────────────────────────

/// Chemins relatifs d'un tournage (`world`, `output`) résolus depuis `base`.
pub fn resolve_paths(job: &mut Value, base: &Path) {
    for key in ["world", "output"] {
        if let Some(s) = job.get(key).and_then(|v| v.as_str()) {
            let p = Path::new(s);
            if p.is_relative() {
                let abs = base.join(p);
                job[key] = json!(abs.to_string_lossy());
            }
        }
    }
}
