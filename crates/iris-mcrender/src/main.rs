//! mcrender : le vrai rendu de Minecraft Java en MP4 / PNG, sans fenêtre.

use iris_mcrender::{find_ffmpeg, log_tail, ping, render, resolve_paths, start, stop, Config};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

const USAGE: &str = "\
mcrender : le vrai rendu de Minecraft Java (26.1.2), sans fenêtre, en MP4 ou PNG.

  mcrender render <tournage.json | -> [-o sortie]     tourne un plan (JSON : fichier ou entrée standard)
  mcrender shot  (--world <dossier> | --flat | --normal [--seed n] | --server hôte:port)
                 --pos x,y,z (--look x,y,z | --yaw a --pitch b) [--size 1280x720] [--fov 70]
                 [--setup \"commande\"]... [--at secondes] -o image.png
  mcrender start | stop | status | log [lignes] | ffmpeg

Options communes : --visible (fenêtre affichée), --mod <jar> (mod Fabric en plus, répétable),
                   --port <n> (25790), --ffmpeg <exe>
Format d'un tournage : README de la brique (crates/iris-mcrender/README.md).
Le résultat (JSON) sort sur la sortie standard, la progression sur la sortie d'erreur.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(args) {
        Ok(v) => {
            let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            std::process::exit(if ok { 0 } else { 1 });
        }
        Err(e) => {
            eprintln!("mcrender : {e}");
            std::process::exit(2);
        }
    }
}

struct Args {
    rest: Vec<String>,
}

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        if let Some(i) = self.rest.iter().position(|a| a == name) {
            self.rest.remove(i);
            true
        } else {
            false
        }
    }

    fn value(&mut self, name: &str) -> Result<Option<String>, String> {
        let Some(i) = self.rest.iter().position(|a| a == name) else { return Ok(None) };
        if i + 1 >= self.rest.len() {
            return Err(format!("{name} : valeur manquante"));
        }
        let v = self.rest.remove(i + 1);
        self.rest.remove(i);
        Ok(Some(v))
    }

    fn values(&mut self, name: &str) -> Result<Vec<String>, String> {
        let mut out = vec![];
        while let Some(v) = self.value(name)? {
            out.push(v);
        }
        Ok(out)
    }
}

fn vec3(s: &str) -> Result<Value, String> {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| format!("x,y,z attendu : {s}"))?;
    if v.len() != 3 {
        return Err(format!("x,y,z attendu : {s}"));
    }
    Ok(json!(v))
}

fn abs(p: &str) -> String {
    let path = Path::new(p);
    let full = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    full.to_string_lossy().into_owned()
}

fn run(argv: Vec<String>) -> Result<Value, String> {
    let mut a = Args { rest: argv };
    if a.rest.is_empty() || a.flag("-h") || a.flag("--help") {
        println!("{USAGE}");
        std::process::exit(0);
    }
    let cmd = a.rest.remove(0);
    let mut cfg = Config::default();
    cfg.visible = a.flag("--visible");
    cfg.mods = a.values("--mod")?.iter().map(|m| PathBuf::from(abs(m))).collect();
    if let Some(p) = a.value("--port")? {
        cfg.port = p.parse().map_err(|_| "--port : nombre attendu")?;
    }
    if let Some(f) = a.value("--ffmpeg")? {
        cfg.ffmpeg = Some(PathBuf::from(abs(&f)));
    }
    let mut log = |m: &str| eprintln!("· {m}");
    match cmd.as_str() {
        "render" => {
            let output = a.value("-o")?;
            let src = a.rest.first().cloned().ok_or("render : fichier du tournage manquant (ou - pour l'entrée standard)")?;
            let (text, base) = if src == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
                (s, std::env::current_dir().unwrap_or_default())
            } else {
                let p = PathBuf::from(abs(&src));
                let s = std::fs::read_to_string(&p).map_err(|e| format!("{} : {e}", p.display()))?;
                (s, p.parent().map(Path::to_path_buf).unwrap_or_default())
            };
            let mut job: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("tournage illisible : {e}"))?;
            if let Some(o) = output {
                job["output"] = json!(abs(&o));
            }
            resolve_paths(&mut job, &base);
            render(&cfg, &job, &mut log)
        }
        "shot" => {
            let mut job = json!({});
            if let Some(w) = a.value("--world")? {
                job["world"] = json!(abs(&w));
            } else if let Some(s) = a.value("--server")? {
                job["server"] = json!(s);
            } else {
                let seed: i64 = a.value("--seed")?.map(|s| s.parse().unwrap_or(0)).unwrap_or(0);
                let kind = if a.flag("--normal") { "normal" } else { a.flag("--flat"); "flat" };
                job["world"] = json!({"new": kind, "seed": seed});
            }
            let pos = vec3(&a.value("--pos")?.ok_or("shot : --pos x,y,z manquant")?)?;
            let mut camera = json!({"mode": "fixed", "pos": pos});
            if let Some(l) = a.value("--look")? {
                camera["look"] = vec3(&l)?;
            } else {
                camera["yaw"] = json!(a.value("--yaw")?.map(|s| s.parse::<f64>().unwrap_or(0.0)).unwrap_or(0.0));
                camera["pitch"] = json!(a.value("--pitch")?.map(|s| s.parse::<f64>().unwrap_or(0.0)).unwrap_or(0.0));
            }
            if let Some(f) = a.value("--fov")? {
                camera["fov"] = json!(f.parse::<f64>().map_err(|_| "--fov : nombre attendu")?);
            }
            job["camera"] = camera;
            job["output"] = json!(abs(&a.value("-o")?.ok_or("shot : -o image.png manquant")?));
            if let Some(s) = a.value("--size")? {
                job["size"] = json!(s);
            }
            if let Some(t) = a.value("--at")? {
                job["at"] = json!(t.parse::<f64>().map_err(|_| "--at : secondes attendues")?);
            }
            let setup = a.values("--setup")?;
            if !setup.is_empty() {
                job["setup"] = json!(setup);
            }
            if a.flag("--reuse") {
                job["reuse"] = json!(true);
            }
            render(&cfg, &job, &mut log)
        }
        "start" => start(&cfg, &mut log),
        "stop" => {
            stop(&cfg)?;
            Ok(json!({"ok": true}))
        }
        "status" => Ok(ping(&cfg).unwrap_or_else(|| json!({"ok": true, "running": false}))),
        "log" => {
            let n = a.rest.first().and_then(|s| s.parse().ok()).unwrap_or(60);
            println!("{}", log_tail(&cfg, n));
            std::process::exit(0);
        }
        "ffmpeg" => Ok(json!({"ok": true, "ffmpeg": find_ffmpeg(&cfg, &mut log)?})),
        other => Err(format!("commande inconnue : {other} (mcrender --help)")),
    }
}
