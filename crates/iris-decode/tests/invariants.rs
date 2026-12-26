//! Les promesses d'iris-decode, une par section. Chaque test marqué « bug » échouait avant son correctif.
//! `fixtures/` : sons de synthèse faits avec ffmpeg (sinus, bruit).
use iris_decode::{decode_bytes, resample, Pcm};

const OGG_44100: &[u8] = include_bytes!("fixtures/sinus-44100.ogg");
const OGG_22050: &[u8] = include_bytes!("fixtures/sinus-22050.ogg");
const M4A: &[u8] = include_bytes!("fixtures/bruit.m4a");
const MKV: &[u8] = include_bytes!("fixtures/opus-puis-vorbis.mkv");

/// Un WAV : `fmt` = suite du bloc fmt après les 16 premiers octets.
fn wav(format: u16, ch: u16, sr: u32, bits: u16, fmt: &[u8], data: &[u8]) -> Vec<u8> {
    let align = (ch * bits / 8).max(1);
    let mut w = b"RIFF".to_vec();
    w.extend((36 + fmt.len() as u32 + data.len() as u32).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend((16 + fmt.len() as u32).to_le_bytes());
    w.extend(format.to_le_bytes());
    w.extend(ch.to_le_bytes());
    w.extend(sr.to_le_bytes());
    w.extend(sr.wrapping_mul(align as u32).to_le_bytes());
    w.extend(align.to_le_bytes());
    w.extend(bits.to_le_bytes());
    w.extend(fmt);
    w.extend(b"data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    w
}

fn wav_f32(ch: u16, sr: u32, samples: &[f32]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|x| x.to_le_bytes()).collect();
    wav(3, ch, sr, 32, &[], &data)
}

/// WAVE_FORMAT_EXTENSIBLE en 16 bits, avec le masque des canaux.
fn wav_mask(ch: u16, mask: u32, samples: &[i16]) -> Vec<u8> {
    let mut fmt = vec![22, 0, 16, 0];
    fmt.extend(mask.to_le_bytes());
    fmt.extend([1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
    let data: Vec<u8> = samples.iter().flat_map(|x| x.to_le_bytes()).collect();
    wav(0xFFFE, ch, 44_100, 16, &fmt, &data)
}

fn sine(sr: u32, n: usize) -> Vec<f32> {
    (0..n).map(|i| (i as f64 * 440.0 * std::f64::consts::TAU / sr as f64).sin() as f32 * 0.5).collect()
}

fn pcm(l: Vec<f32>, sr: f64) -> Pcm {
    Pcm { r: l.clone(), l, sr }
}

fn peak(v: &[f32]) -> f32 {
    v.iter().fold(0.0, |m, x| m.max(x.abs()))
}

// ---- 1. Le son décodé est celui du fichier

#[test]
fn un_wav_se_relit_a_l_identique() {
    let v = sine(44_100, 10_000);
    let p = decode_bytes(wav_f32(2, 44_100, &v), Some("wav")).unwrap();
    assert_eq!(p.sr, 44_100.0);
    assert!(p.l.iter().zip(&p.r).flat_map(|(a, b)| [a, b]).eq(&v));
    let m = decode_bytes(wav_f32(1, 44_100, &v), None).unwrap();
    assert_eq!((&m.l, &m.r), (&v, &v));
}

/// Bug : seuls les deux premiers canaux étaient lus ; la voix d'un 5.1 (canal central) disparaissait.
#[test]
fn aucun_canal_utile_ne_disparait() {
    let play = |mask: u32, ch: usize, on: usize| {
        let s: Vec<i16> = (0..500 * ch).map(|i| if i % ch == on { 16_384 } else { 0 }).collect();
        let p = decode_bytes(wav_mask(ch as u16, mask, &s), Some("wav")).unwrap();
        assert_eq!(p.l.len(), 500);
        (peak(&p.l), peak(&p.r))
    };
    // 5.1 : FL FR FC LFE BL BR
    let v: Vec<(f32, f32)> = (0..6).map(|on| play(0x3f, 6, on)).collect();
    assert!(v[0].0 > 0.1 && v[0].1 == 0.0, "avant gauche {:?}", v[0]);
    assert!(v[1].1 > 0.1 && v[1].0 == 0.0, "avant droit {:?}", v[1]);
    assert!(v[2].0 > 0.1 && v[2].0 == v[2].1, "centre {:?}", v[2]);
    assert!(v[4].0 > 0.1 && v[4].1 == 0.0, "arrière gauche {:?}", v[4]);
    assert!(v[5].1 > 0.1 && v[5].0 == 0.0, "arrière droit {:?}", v[5]);
}

#[test]
fn le_mixage_stereo_ne_sature_pas() {
    let p = decode_bytes(wav_mask(6, 0x3f, &[i16::MAX; 6 * 500]), Some("wav")).unwrap();
    assert!(peak(&p.l) <= 1.0 && peak(&p.r) <= 1.0);
}

// ---- 2. Le fichier est lu jusqu'au bout

/// Bug : un seul paquet abîmé (symphonia rend IoError, ou panique) coupait tout le reste du morceau.
#[test]
fn un_paquet_abime_ne_coupe_pas_la_suite() {
    let whole = decode_bytes(M4A.to_vec(), Some("m4a")).unwrap().l.len();
    let mdat = M4A.windows(4).position(|w| w == b"mdat").unwrap();
    for at in [2000, 3000, 4000, 5000] {
        let mut b = M4A.to_vec();
        b[mdat + at..mdat + at + 300].fill(0);
        let n = decode_bytes(b, Some("m4a")).unwrap().l.len();
        assert!(n * 10 > whole * 9, "trou à {at} : {n} échantillons sur {whole}");
    }
}

/// Bug : seul le premier flux d'un OGG enchaîné (radio enregistrée) était lu.
#[test]
fn un_ogg_enchaine_est_lu_en_entier() {
    let one = decode_bytes(OGG_44100.to_vec(), Some("ogg")).unwrap().l.len();
    let p = decode_bytes([OGG_44100, OGG_44100].concat(), Some("ogg")).unwrap();
    assert_eq!((p.l.len(), p.sr), (2 * one, 44_100.0));
}

/// Bug : le deuxième flux était perdu. S'il a une autre fréquence, il est ramené à celle du premier, sans changer de vitesse.
#[test]
fn un_changement_de_frequence_garde_la_duree() {
    let secs = |b: Vec<u8>| {
        let p = decode_bytes(b, Some("ogg")).unwrap();
        assert_eq!(p.l.len(), p.r.len());
        p.l.len() as f64 / p.sr
    };
    let sum = secs(OGG_44100.to_vec()) + secs(OGG_22050.to_vec());
    assert!((secs([OGG_44100, OGG_22050].concat()) - sum).abs() < 0.001);
}

/// Bug : la première piste était prise même sans décodeur pour elle (Opus), d'où un refus à tort.
#[test]
fn la_premiere_piste_lisible_est_choisie() {
    let p = decode_bytes(MKV.to_vec(), Some("mkv")).unwrap();
    assert_eq!(p.sr, 44_100.0);
    assert!((p.l.len() as f64 / p.sr - 0.5).abs() < 0.05);
}

// ---- 3. Un fichier abîmé ou hostile rend la main proprement

/// Bug : symphonia panique sur certains fichiers abîmés (ici un ADPCM à trois canaux).
#[test]
fn une_panique_de_symphonia_devient_une_erreur() {
    let b = wav(0x11, 3, 44_100, 4, &[2, 0, 0xf9, 0x07], &[0; 12 * 1024]);
    assert_eq!(decode_bytes(b, Some("wav")).err().as_deref(), Some("UNSUPPORTED"));
}

/// Bug : un MKV coupé dans son en-tête faisait paniquer.
#[test]
fn un_fichier_tronque_ne_panique_pas() {
    for (b, ext) in [(OGG_44100, "ogg"), (M4A, "m4a"), (MKV, "mkv"), (&wav_f32(2, 44_100, &sine(44_100, 2000))[..], "wav")] {
        for cut in (0..b.len()).step_by(b.len() / 40) {
            if let Ok(p) = decode_bytes(b[..cut].to_vec(), Some(ext)) {
                assert!(!p.l.is_empty() && p.l.len() == p.r.len() && p.sr > 0.0);
            }
        }
    }
}

// ---- 4. Le résultat est utilisable : fréquence plausible, durée bornée, aucun NaN

/// Bug : un en-tête à 1 Hz passait, et le rééchantillonnage multipliait ensuite la taille par 48 000.
#[test]
fn une_frequence_impossible_est_refusee() {
    for sr in [1, 999, 384_001, 4_000_000_000] {
        assert_eq!(decode_bytes(wav_f32(1, sr, &[0.1; 1000]), Some("wav")).err().as_deref(), Some("UNSUPPORTED"), "{sr} Hz");
    }
    for sr in [8_000, 11_025, 44_100, 96_000, 192_000, 384_000] {
        assert_eq!(decode_bytes(wav_f32(1, sr, &[0.1; 1000]), Some("wav")).unwrap().sr, sr as f64);
    }
}

/// Bug : sous 8 kHz, la limite de 20 min était calculée comme à 8 kHz.
#[test]
fn la_duree_limite_vaut_a_toute_frequence() {
    let minutes = |m: u32| decode_bytes(wav(1, 1, 1_000, 8, &[], &vec![128; (m * 60_000) as usize]), Some("wav"));
    assert_eq!(minutes(20).unwrap().l.len(), 1_200_000);
    assert!(minutes(21).err().unwrap().starts_with("Morceau trop long"));
}

/// Bug : un NaN du fichier passait tel quel, et la FFT l'étalait sur tout le bloc.
#[test]
fn aucun_nan_ne_sort() {
    let mut v = sine(44_100, 4000);
    (v[10], v[501], v[1000]) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    let p = decode_bytes(wav_f32(2, 44_100, &v), Some("wav")).unwrap();
    assert!(p.l.iter().chain(&p.r).all(|x| x.is_finite()));
}

// ---- 5. Rééchantillonner garde la durée, le calage et le son

/// Bug : entre fréquences sans diviseur commun (44101 -> 48000), la fin du morceau était coupée.
#[test]
fn le_reechantillonnage_garde_la_duree_et_la_fin() {
    for (from, to) in [(44_100, 48_000), (48_000, 44_100), (8_000, 44_100), (192_000, 44_100), (44_101, 48_000), (44_099, 48_000), (33_333, 44_100)] {
        for n in [1, 4096, from as usize * 3 / 2] {
            let p = resample(pcm(sine(from, n), from as f64), to as f64);
            let want = (n as f64 * to as f64 / from as f64).round() as usize;
            assert_eq!((p.l.len(), p.r.len(), p.sr), (want, want, to as f64), "{from} -> {to}, {n} échantillons");
            if n > 10_000 {
                let end = peak(&p.l[want - to as usize / 100..]);
                assert!(end > 0.4, "{from} -> {to} : fin muette ({end})");
            }
        }
    }
}

/// Bug : même cause, le son d'après la coupe manquait.
#[test]
fn le_reechantillonnage_garde_le_calage() {
    for (from, to) in [(44_100u32, 48_000u32), (48_000, 44_100), (44_101, 48_000)] {
        let mut v = vec![0.0; 60_000];
        v[30_000] = 1.0;
        let p = resample(pcm(v, from as f64), to as f64);
        let at = p.l.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0 as f64;
        assert!((at - 30_000.0 * to as f64 / from as f64).abs() <= 1.0, "{from} -> {to} : {at}");
    }
}

/// Bug : fréquence nulle -> panique « capacity overflow ».
#[test]
fn une_frequence_invalide_ne_panique_pas() {
    for (from, to) in [(0.0, 48_000.0), (f64::NAN, 48_000.0), (-1.0, 48_000.0), (44_100.0, 0.0), (44_100.0, f64::NAN), (44_100.0, f64::INFINITY)] {
        assert_eq!(resample(pcm(vec![0.5; 100], from), to).l.len(), 100);
    }
}

/// Bug : canal droit plus court que le gauche -> panique (`Pcm` se construit aussi à la main).
#[test]
fn des_canaux_inegaux_ne_paniquent_pas() {
    let p = resample(Pcm { l: vec![0.5; 10_000], r: vec![0.5; 6_000], sr: 44_100.0 }, 48_000.0);
    assert_eq!((p.l.len(), p.r.len()), (10_884, 10_884));
}
