//! Un petit JSON sans dépendance : lire (avec la place de chaque valeur dans le texte) et écrire comme `JSON.stringify`.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq)]
pub enum Valeur {
    Nul,
    Bool(bool),
    /// le nombre et son texte d'origine (pour relire un entier de 64 bits sans perte)
    Nombre(f64, String),
    Texte(String),
    Liste(Vec<Valeur>),
    /// les champs dans l'ordre du texte, avec où commence et finit chaque valeur (octets)
    Objet(Vec<(String, Valeur, usize, usize)>),
}

impl Valeur {
    pub fn champ(&self, k: &str) -> Option<&Valeur> {
        match self { Valeur::Objet(c) => c.iter().find(|x| x.0 == k).map(|x| &x.1), _ => None }
    }
    /// où est la valeur du champ `k` dans le texte : (début, fin)
    pub fn place(&self, k: &str) -> Option<(usize, usize)> {
        match self { Valeur::Objet(c) => c.iter().find(|x| x.0 == k).map(|x| (x.2, x.3)), _ => None }
    }
    pub fn texte(&self) -> Option<&str> { if let Valeur::Texte(s) = self { Some(s) } else { None } }
    pub fn nombre(&self) -> Option<f64> { if let Valeur::Nombre(n, _) = self { Some(*n) } else { None } }
    /// un entier positif écrit sans virgule ni exposant (jusqu'à 2^64 - 1)
    pub fn entier(&self) -> Option<u64> {
        if let Valeur::Nombre(_, t) = self { if !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit()) { return t.parse().ok(); } }
        None
    }
    /// un entier signé écrit sans virgule ni exposant
    pub fn entier_signe(&self) -> Option<i64> {
        if let Valeur::Nombre(_, t) = self {
            let c = t.strip_prefix('-').unwrap_or(t);
            if !c.is_empty() && c.bytes().all(|c| c.is_ascii_digit()) { return t.parse().ok(); }
        }
        None
    }
    pub fn liste(&self) -> Option<&[Valeur]> { if let Valeur::Liste(l) = self { Some(l) } else { None } }
    pub fn est_objet(&self) -> bool { matches!(self, Valeur::Objet(_)) }
}

struct Lecteur<'a> { s: &'a [u8], i: usize, prof: usize }

pub fn lire(texte: &str) -> Option<Valeur> {
    let mut l = Lecteur { s: texte.as_bytes(), i: 0, prof: 0 };
    l.blanc();
    let v = l.valeur()?;
    l.blanc();
    if l.i != l.s.len() { return None; }
    Some(v)
}

impl Lecteur<'_> {
    fn blanc(&mut self) { while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') { self.i += 1; } }
    fn valeur(&mut self) -> Option<Valeur> {
        match *self.s.get(self.i)? {
            b'{' => self.objet(),
            b'[' => self.liste(),
            b'"' => self.chaine().map(Valeur::Texte),
            b't' => self.mot(b"true", Valeur::Bool(true)),
            b'f' => self.mot(b"false", Valeur::Bool(false)),
            b'n' => self.mot(b"null", Valeur::Nul),
            _ => self.nombre(),
        }
    }
    fn mot(&mut self, m: &[u8], v: Valeur) -> Option<Valeur> {
        if self.s[self.i..].starts_with(m) { self.i += m.len(); Some(v) } else { None }
    }
    fn nombre(&mut self) -> Option<Valeur> {
        let d = self.i;
        if self.s.get(self.i) == Some(&b'-') { self.i += 1; }
        let chiffres = |l: &mut Self| { let a = l.i; while l.i < l.s.len() && l.s[l.i].is_ascii_digit() { l.i += 1; } l.i > a };
        if !chiffres(self) { return None; }
        if self.s.get(self.i) == Some(&b'.') { self.i += 1; if !chiffres(self) { return None; } }
        if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.s.get(self.i), Some(b'+' | b'-')) { self.i += 1; }
            if !chiffres(self) { return None; }
        }
        let t = core::str::from_utf8(&self.s[d..self.i]).ok()?;
        Some(Valeur::Nombre(t.parse().ok()?, t.to_string()))
    }
    fn hex4(&mut self) -> Option<u32> {
        let t = core::str::from_utf8(self.s.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(t, 16).ok()
    }
    fn chaine(&mut self) -> Option<String> {
        self.i += 1;
        let mut o: Vec<u8> = Vec::new();
        loop {
            let c = *self.s.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(o).ok(),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => o.push(b'"'), b'\\' => o.push(b'\\'), b'/' => o.push(b'/'),
                        b'b' => o.push(8), b'f' => o.push(12), b'n' => o.push(b'\n'), b'r' => o.push(b'\r'), b't' => o.push(b'\t'),
                        b'u' => {
                            let mut u = self.hex4()?;
                            if (0xD800..0xDC00).contains(&u) && self.s.get(self.i) == Some(&b'\\') && self.s.get(self.i + 1) == Some(&b'u') {
                                self.i += 2;
                                let b = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&b) { return None; }
                                u = 0x10000 + ((u - 0xD800) << 10) + (b - 0xDC00);
                            }
                            let ch = char::from_u32(u).unwrap_or('\u{FFFD}');
                            let mut tmp = [0u8; 4];
                            o.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                        }
                        _ => return None,
                    }
                }
                c if c < 0x20 => return None,
                c => o.push(c),
            }
        }
    }
    fn liste(&mut self) -> Option<Valeur> {
        self.prof += 1;
        if self.prof > 64 { return None; }
        self.i += 1;
        let mut l = Vec::new();
        self.blanc();
        if self.s.get(self.i) == Some(&b']') { self.i += 1; self.prof -= 1; return Some(Valeur::Liste(l)); }
        loop {
            self.blanc();
            l.push(self.valeur()?);
            self.blanc();
            match *self.s.get(self.i)? { b',' => self.i += 1, b']' => { self.i += 1; break; } _ => return None }
        }
        self.prof -= 1;
        Some(Valeur::Liste(l))
    }
    fn objet(&mut self) -> Option<Valeur> {
        self.prof += 1;
        if self.prof > 64 { return None; }
        self.i += 1;
        let mut c = Vec::new();
        self.blanc();
        if self.s.get(self.i) == Some(&b'}') { self.i += 1; self.prof -= 1; return Some(Valeur::Objet(c)); }
        loop {
            self.blanc();
            if self.s.get(self.i) != Some(&b'"') { return None; }
            let k = self.chaine()?;
            self.blanc();
            if self.s.get(self.i) != Some(&b':') { return None; }
            self.i += 1;
            self.blanc();
            let d = self.i;
            let v = self.valeur()?;
            c.push((k, v, d, self.i));
            self.blanc();
            match *self.s.get(self.i)? { b',' => self.i += 1, b'}' => { self.i += 1; break; } _ => return None }
        }
        self.prof -= 1;
        Some(Valeur::Objet(c))
    }
}

/// Une chaîne en JSON, échappée exactement comme `JSON.stringify` (les signatures portent parfois sur ce texte).
pub fn chaine(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                const H: &[u8; 16] = b"0123456789abcdef";
                o.push_str("\\u00");
                o.push(H[(c as usize) >> 4] as char);
                o.push(H[(c as usize) & 15] as char);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Écrit une valeur en JSON compact (comme `JSON.stringify`, sans espaces ; un nombre garde son texte d'origine).
pub fn ecrire(v: &Valeur) -> String {
    let mut o = String::new();
    ecrire_dans(v, &mut o);
    o
}

fn ecrire_dans(v: &Valeur, o: &mut String) {
    match v {
        Valeur::Nul => o.push_str("null"),
        Valeur::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
        Valeur::Nombre(_, t) => o.push_str(t),
        Valeur::Texte(s) => o.push_str(&chaine(s)),
        Valeur::Liste(l) => {
            o.push('[');
            for (i, x) in l.iter().enumerate() { if i > 0 { o.push(','); } ecrire_dans(x, o); }
            o.push(']');
        }
        Valeur::Objet(c) => {
            o.push('{');
            for (i, (k, x, _, _)) in c.iter().enumerate() { if i > 0 { o.push(','); } o.push_str(&chaine(k)); o.push(':'); ecrire_dans(x, o); }
            o.push('}');
        }
    }
}

/// Construire un objet JSON compact champ par champ, dans l'ordre (comme un littéral JavaScript passé à `JSON.stringify`).
#[derive(Default)]
pub struct Objet { s: String }

impl Objet {
    pub fn new() -> Self { Objet { s: String::from("{") } }
    fn cle(&mut self, k: &str) { if self.s.len() > 1 { self.s.push(','); } self.s.push_str(&chaine(k)); self.s.push(':'); }
    pub fn texte(mut self, k: &str, v: &str) -> Self { self.cle(k); self.s.push_str(&chaine(v)); self }
    pub fn entier(mut self, k: &str, v: i128) -> Self { self.cle(k); self.s.push_str(&v.to_string()); self }
    pub fn brut(mut self, k: &str, json: &str) -> Self { self.cle(k); self.s.push_str(json); self }
    pub fn finir(mut self) -> String { self.s.push('}'); self.s }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aller_retour() {
        let t = r#" {"a": [1, -2.5e3, "xé😀\n"], "b": {"c": null, "d": true}, "q": 18446744073709551615} "#;
        let v = lire(t).unwrap();
        assert_eq!(v.champ("q").unwrap().entier(), Some(u64::MAX));
        assert_eq!(ecrire(&v), "{\"a\":[1,-2.5e3,\"xé😀\\n\"],\"b\":{\"c\":null,\"d\":true},\"q\":18446744073709551615}");
        let (d, f) = v.place("b").unwrap();
        assert_eq!(&t[d..f], r#"{"c": null, "d": true}"#);
        assert!(lire("{\"a\":1,}").is_none());
        assert!(lire("[1 2]").is_none());
        assert_eq!(chaine("\u{1}\"\\"), "\"\\u0001\\\"\\\\\"");
    }
}
