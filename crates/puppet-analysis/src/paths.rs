//! Paths and `file://` URIs, the same way on Unix and on Windows.

use std::io;
use std::path::{Path, PathBuf};

/// `Path::canonicalize`, without the `\\?\` prefix that Windows adds: the paths
/// stay comparable with the ones that come from URIs, and readable in messages.
pub fn canonical(p: &Path) -> io::Result<PathBuf> {
    let real = p.canonicalize()?;
    Ok(if cfg!(windows) { strip_verbatim(&real.to_string_lossy()).map_or(real, PathBuf::from) } else { real })
}

fn strip_verbatim(s: &str) -> Option<String> {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{rest}"));
    }
    let rest = s.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| rest.to_string())
}

/// The path of a `file://` URI, or `None` for another kind of URI.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    uri_to_path_for(uri, cfg!(windows))
}

/// The `file://` URI of a path.
pub fn path_to_uri(p: &Path) -> String {
    path_to_uri_for(&p.to_string_lossy(), cfg!(windows))
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn uri_to_path_for(uri: &str, windows: bool) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = decode(rest);
    if !windows {
        return Some(PathBuf::from(path));
    }
    // file:///C:/x/a.pp, file:///c%3A/x/a.pp (VS Code), file://server/share/a.pp
    let b = path.as_bytes();
    let win = if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        format!("{}{}", (b[1] as char).to_ascii_uppercase(), &path[2..])
    } else if !path.starts_with('/') {
        format!("//{path}")
    } else {
        path
    };
    Some(PathBuf::from(win.replace('/', "\\")))
}

fn path_to_uri_for(path: &str, windows: bool) -> String {
    let mut s = String::from("file://");
    let path = if windows { path.replace('\\', "/") } else { path.to_string() };
    let path = match path.strip_prefix("//") {
        // A UNC path: the server is the authority of the URI.
        Some(unc) if windows => unc.to_string(),
        _ if windows && !path.starts_with('/') => format!("/{path}"),
        _ => path,
    };
    let drive = windows && path.as_bytes().get(2) == Some(&b':');
    for (i, b) in path.bytes().enumerate() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) || (drive && i == 2) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix() {
        assert_eq!(path_to_uri_for("/home/me/my site/init.pp", false), "file:///home/me/my%20site/init.pp");
        assert_eq!(uri_to_path_for("file:///home/me/my%20site/init.pp", false), Some(PathBuf::from("/home/me/my site/init.pp")));
        assert_eq!(uri_to_path_for("untitled:1", false), None);
    }

    #[test]
    fn windows() {
        assert_eq!(path_to_uri_for(r"C:\Users\me\site\init.pp", true), "file:///C:/Users/me/site/init.pp");
        assert_eq!(path_to_uri_for(r"\\server\share\init.pp", true), "file://server/share/init.pp");
        let back = |u: &str| uri_to_path_for(u, true).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(back("file:///C:/Users/me/site/init.pp").as_deref(), Some(r"C:\Users\me\site\init.pp"));
        assert_eq!(back("file:///c%3A/Users/me/site/init.pp").as_deref(), Some(r"C:\Users\me\site\init.pp"));
        assert_eq!(back("file://server/share/init.pp").as_deref(), Some(r"\\server\share\init.pp"));
        assert_eq!(strip_verbatim(r"\\?\C:\x\a.pp").as_deref(), Some(r"C:\x\a.pp"));
        assert_eq!(strip_verbatim(r"\\?\UNC\server\share").as_deref(), Some(r"\\server\share"));
        assert_eq!(strip_verbatim(r"C:\x"), None);
    }
}
