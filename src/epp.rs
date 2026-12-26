//! Gabarits EPP : on remplace le texte par des blancs pour analyser le code
//! en conservant les positions d'origine.

use crate::parser::{parse_epp_code, NParam, Parsed};

pub struct Epp {
    pub params: Option<Vec<NParam>>,
    pub parsed: Parsed,
}

fn tag_end(b: &[u8], mut i: usize) -> Option<usize> {
    while i + 1 < b.len() {
        match b[i] {
            b'%' if b[i + 1] == b'>' => return Some(i),
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'#' => {
                while i + 1 < b.len() && b[i + 1] != b'\n' && !(b[i + 1] == b'%' && b.get(i + 2) == Some(&b'>')) {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Le code seul, aux mêmes positions que dans le gabarit, et l'éventuelle erreur de balise.
pub fn mask(src: &str) -> (String, Option<(usize, &'static str)>) {
    let b = src.as_bytes();
    let mut code: Vec<u8> = b.iter().map(|&c| if c == b'\n' { c } else { b' ' }).collect();
    let mut error = None;
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] != b'<' || b[i + 1] != b'%' {
            i += 1;
            continue;
        }
        match b.get(i + 2) {
            Some(b'%') => i += 3,
            Some(b'#') => match src[i + 3..].find("%>") {
                Some(p) => i += 3 + p + 2,
                None => {
                    error = Some((i, "balise EPP non refermée"));
                    break;
                }
            },
            next => {
                let from = i + 2 + usize::from(matches!(next, Some(b'=') | Some(b'-')));
                let Some(end) = tag_end(b, from) else {
                    error = Some((i, "balise EPP non refermée"));
                    break;
                };
                let to = if end > from && b[end - 1] == b'-' { end - 1 } else { end };
                code[from..to].copy_from_slice(&b[from..to]);
                // Le « ; » sépare deux affichages voisins. Après « { » ou « } » il serait
                // fautif : « case $x { » peut se poursuivre dans la balise suivante.
                if !matches!(src[from..to].trim_end().as_bytes().last(), Some(b'{' | b'}')) {
                    code[end] = b';';
                }
                i = end + 2;
            }
        }
    }
    (String::from_utf8_lossy(&code).into_owned(), error)
}

pub fn parse_epp(src: &str) -> Epp {
    let (code, error) = mask(src);
    // « | params | ; » : le point-virgule de fin de balise est sans effet.
    let (params, mut parsed) = parse_epp_code(&code);
    if let Some((at, m)) = error {
        parsed.error = Some((at, at + 2, m.into()));
    }
    Epp { params, parsed }
}
