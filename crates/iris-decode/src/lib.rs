//! Décodage des fichiers audio (MP3, AAC/M4A, FLAC, WAV, OGG, AIFF…) avec symphonia,
//! puis rééchantillonnage à la fréquence du moteur (rubato).
//!
//! `Err("UNSUPPORTED")` : format inconnu de symphonia (ex. Opus/WebM), à décoder autrement.
use std::panic::{catch_unwind, AssertUnwindSafe};
use symphonia::core::audio::{Channels, SampleBuffer};
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub struct Pcm {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    pub sr: f64,
}

pub const MAX_MIN: f64 = 20.0;

/// Fréquences acceptées : au-dehors, l'en-tête ment (1 Hz donnerait des To au rééchantillonnage).
const SR_MIN: u32 = 1_000;
const SR_MAX: u32 = 384_000;

/// `Err("UNSUPPORTED")` : format inconnu de symphonia (ex. Opus/WebM) -> l'interface décode à la place
///
/// Un fichier abîmé qui fait paniquer symphonia donne aussi `Err("UNSUPPORTED")`.
pub fn decode(source: Box<dyn symphonia::core::io::MediaSource>, ext: Option<&str>) -> Result<Pcm, String> {
    catch_unwind(AssertUnwindSafe(|| decode_inner(source, ext))).unwrap_or_else(|_| Err("UNSUPPORTED".into()))
}

/// Première piste qu'on sait décoder (une piste Opus ou vidéo peut précéder l'audio lisible).
fn pick_track(format: &dyn FormatReader) -> Option<(u32, Option<u64>, Box<dyn Decoder>)> {
    format.tracks().iter().filter(|t| t.codec_params.codec != CODEC_TYPE_NULL).find_map(|t| {
        let dec = symphonia::default::get_codecs().make(&t.codec_params, &DecoderOptions::default()).ok()?;
        Some((t.id, t.codec_params.n_frames, dec))
    })
}

/// Poids gauche/droite d'un canal quand il y en a plus de deux (caissons de basses ignorés, comme ffmpeg).
fn weights(c: Channels) -> (f32, f32) {
    const SIDE: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let left = Channels::REAR_LEFT | Channels::SIDE_LEFT | Channels::FRONT_LEFT_CENTRE | Channels::TOP_FRONT_LEFT | Channels::TOP_REAR_LEFT
        | Channels::REAR_LEFT_CENTRE | Channels::FRONT_LEFT_WIDE | Channels::FRONT_LEFT_HIGH;
    let right = Channels::REAR_RIGHT | Channels::SIDE_RIGHT | Channels::FRONT_RIGHT_CENTRE | Channels::TOP_FRONT_RIGHT | Channels::TOP_REAR_RIGHT
        | Channels::REAR_RIGHT_CENTRE | Channels::FRONT_RIGHT_WIDE | Channels::FRONT_RIGHT_HIGH;
    if c == Channels::FRONT_LEFT {
        (1.0, 0.0)
    } else if c == Channels::FRONT_RIGHT {
        (0.0, 1.0)
    } else if c == Channels::LFE1 || c == Channels::LFE2 {
        (0.0, 0.0)
    } else if left.contains(c) {
        (SIDE, 0.0)
    } else if right.contains(c) {
        (0.0, SIDE)
    } else {
        (SIDE, SIDE)
    }
}

/// Mélange vers la stéréo, normalisé pour ne jamais dépasser le niveau d'entrée.
fn downmix(channels: Channels) -> Vec<(f32, f32)> {
    let mut w: Vec<(f32, f32)> = channels.iter().map(weights).collect();
    let (sl, sr) = w.iter().fold((0.0, 0.0), |s, x| (s.0 + x.0, s.1 + x.1));
    let k = 1.0 / f32::max(sl, sr).max(1.0);
    w.iter_mut().for_each(|x| *x = (x.0 * k, x.1 * k));
    w
}

fn clean(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

fn decode_inner(source: Box<dyn symphonia::core::io::MediaSource>, ext: Option<&str>) -> Result<Pcm, String> {
    let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(e) = ext {
        hint.with_extension(e);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .map_err(|_| "UNSUPPORTED".to_string())?;
    let mut format = probed.format;
    let (mut track_id, n_frames, mut dec) = pick_track(&*format).ok_or("UNSUPPORTED")?;
    // Un morceau par fréquence : elle peut changer en route (flux enchaînés, radio enregistrée).
    let mut parts: Vec<Pcm> = Vec::new();
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let mut sr = 0u32;
    let mut seconds = 0.0; // durée des morceaux déjà rangés
    // La durée annoncée n'est qu'un indice (0xFFFFFFFF pour un WAV écrit dans un tube) : réserve plafonnée.
    let hinted = n_frames.unwrap_or(0).min(60 * 48_000) as usize;
    l.reserve(hinted);
    r.reserve(hinted);
    let mut buf: Option<SampleBuffer<f32>> = None;
    let mut mix: (Channels, Vec<(f32, f32)>) = (Channels::empty(), Vec::new());
    let mut errors = 0;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            // OGG enchaîné : un nouveau flux commence, avec ses propres pistes.
            Err(Error::ResetRequired) => match pick_track(&*format) {
                Some((id, _, d)) => {
                    (track_id, dec) = (id, d);
                    continue;
                }
                None => break,
            },
            Err(e) => {
                if l.is_empty() && parts.is_empty() {
                    return Err(format!("lecture impossible : {e}"));
                }
                break;
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        // Certains décodeurs paniquent sur un paquet abîmé : c'est un paquet perdu, pas un morceau perdu.
        let d = &mut dec;
        let decoded = catch_unwind(AssertUnwindSafe(move || {
            let d = d; // déplacé, pour que le tampon rendu emprunte `dec` et non la fermeture
            d.decode(&packet)
        }))
        .unwrap_or(Err(Error::DecodeError("panique")));
        match decoded {
            Ok(audio) => {
                let spec = *audio.spec();
                if !(SR_MIN..=SR_MAX).contains(&spec.rate) {
                    return Err("UNSUPPORTED".into());
                }
                if spec.rate != sr {
                    if !l.is_empty() {
                        seconds += l.len() as f64 / sr as f64;
                        parts.push(Pcm { l: std::mem::take(&mut l), r: std::mem::take(&mut r), sr: sr as f64 });
                    }
                    sr = spec.rate;
                }
                let ch = spec.channels.count().max(1);
                if buf.as_ref().map(|b| b.capacity() < audio.capacity() * ch).unwrap_or(true) {
                    buf = Some(SampleBuffer::new(audio.capacity() as u64, spec));
                }
                let b = buf.as_mut().unwrap();
                b.copy_interleaved_ref(audio);
                let s = b.samples();
                if ch > 2 {
                    if mix.0 != spec.channels {
                        mix = (spec.channels, downmix(spec.channels));
                    }
                    for f in s.chunks_exact(ch) {
                        let (a, b) = f.iter().zip(&mix.1).fold((0.0, 0.0), |o, (x, w)| (o.0 + clean(*x) * w.0, o.1 + clean(*x) * w.1));
                        l.push(a);
                        r.push(b);
                    }
                } else {
                    for f in s.chunks_exact(ch) {
                        l.push(clean(f[0]));
                        r.push(clean(f[ch - 1]));
                    }
                }
                if seconds + l.len() as f64 / sr as f64 > MAX_MIN * 60.0 + 30.0 {
                    return Err(format!("Morceau trop long (plus de {} min) : c'est sûrement un mix entier. Choisis un morceau seul.", MAX_MIN as u32));
                }
            }
            // Paquet illisible (IoError = paquet trop court, pas la fin du fichier) : on passe au suivant.
            Err(Error::DecodeError(_) | Error::IoError(_)) => {
                dec.reset();
                errors += 1;
                if errors > 200 && l.is_empty() && parts.is_empty() {
                    return Err("UNSUPPORTED".into());
                }
            }
            Err(Error::ResetRequired) => dec.reset(),
            Err(_) => break,
        }
    }
    if !l.is_empty() {
        parts.push(Pcm { l, r, sr: sr as f64 });
    }
    // Tout à la fréquence du premier morceau.
    let mut parts = parts.into_iter();
    let mut out = parts.next().ok_or("UNSUPPORTED")?;
    for p in parts {
        let p = resample(p, out.sr);
        out.l.extend_from_slice(&p.l);
        out.r.extend_from_slice(&p.r);
    }
    Ok(out)
}

pub fn decode_file(path: &std::path::Path) -> Result<Pcm, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("fichier introuvable : {e}"))?;
    let ext = path.extension().and_then(|e| e.to_str()).map(|s| s.to_lowercase());
    decode(Box::new(f), ext.as_deref())
}

pub fn decode_bytes(bytes: Vec<u8>, ext: Option<&str>) -> Result<Pcm, String> {
    decode(Box::new(std::io::Cursor::new(bytes)), ext)
}

/// rééchantillonne vers `sr` (qualité FFT)
///
/// Rend exactement `round(n * sr / p.sr)` échantillons. Une fréquence impossible (0, NaN…) laisse `p` tel quel.
pub fn resample(mut p: Pcm, sr: f64) -> Pcm {
    let valid = |x: f64| x.is_finite() && x >= 1.0;
    if !valid(p.sr) || !valid(sr) || (p.sr - sr).abs() < 0.5 {
        return p;
    }
    // canaux de longueurs différentes : le plus court finit en silence
    let n = p.l.len().max(p.r.len());
    p.l.resize(n, 0.0);
    p.r.resize(n, 0.0);
    use rubato::{FftFixedIn, Resampler};
    let chunk = 4096;
    let Ok(mut rs) = FftFixedIn::<f32>::new(p.sr.round() as usize, sr.round() as usize, chunk, 2, 2) else {
        return linear(p, sr);
    };
    let expect = (n as f64 * sr / p.sr).round() as usize;
    let mut ol = Vec::with_capacity(expect + chunk * 2);
    let mut or = Vec::with_capacity(expect + chunk * 2);
    let delay = rs.output_delay();
    let mut i = 0;
    while i < n {
        let end = (i + chunk).min(n);
        let mut a = p.l[i..end].to_vec();
        let mut b = p.r[i..end].to_vec();
        a.resize(chunk, 0.0);
        b.resize(chunk, 0.0);
        if let Ok(out) = rs.process(&[a, b], None) {
            ol.extend_from_slice(&out[0]);
            or.extend_from_slice(&out[1]);
        }
        i = end;
    }
    // vide le filtre : pour des fréquences sans diviseur commun (44101 -> 48000), un bloc FFT fait une seconde
    let target = delay + expect;
    let mut flush = 4 + 2 * p.sr as usize / chunk;
    while ol.len() < target && flush > 0 {
        flush -= 1;
        let z = vec![0f32; chunk];
        if let Ok(out) = rs.process(&[z.clone(), z], None) {
            ol.extend_from_slice(&out[0]);
            or.extend_from_slice(&out[1]);
        }
    }
    let cut = |v: Vec<f32>| {
        let mut v: Vec<f32> = v.into_iter().skip(delay).take(expect).collect();
        v.resize(expect, 0.0);
        v
    };
    Pcm { l: cut(ol), r: cut(or), sr }
}

fn linear(p: Pcm, sr: f64) -> Pcm {
    let ratio = p.sr / sr;
    let n = ((p.l.len() as f64) / ratio).round() as usize;
    let get = |v: &Vec<f32>, x: f64| {
        let i = x as usize;
        let f = (x - i as f64) as f32;
        let a = v.get(i).copied().unwrap_or(0.0);
        let b = v.get(i + 1).copied().unwrap_or(a);
        a + (b - a) * f
    };
    let l = (0..n).map(|k| get(&p.l, k as f64 * ratio)).collect();
    let r = (0..n).map(|k| get(&p.r, k as f64 * ratio)).collect();
    Pcm { l, r, sr }
}
