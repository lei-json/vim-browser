use std::path::{Path, PathBuf};

const MAX_FILENAME_BYTES: usize = 180;
const MAX_EXTENSION_BYTES: usize = 32;
const FALLBACK_FILENAME: &str = "download";

/// Sanitizes a server-suggested download filename into a safe single path component.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mapped: String = base
        .chars()
        .map(|ch| {
            if !ch.is_control()
                && (ch == ' ' || ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-' | '(' | ')'))
            {
                ch
            } else {
                '_'
            }
        })
        .collect();

    let trimmed = mapped
        .trim_end()
        .trim_start_matches(|ch: char| ch == '.' || ch.is_whitespace())
        .trim_end();

    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return FALLBACK_FILENAME.to_string();
    }

    truncate_preserving_ext(trimmed, MAX_FILENAME_BYTES)
}

/// Returns a collision-free path under `dir` using a sanitized filename.
pub fn unique_download_path(dir: &Path, suggested: &str) -> PathBuf {
    let name = sanitize_filename(suggested);
    let candidate = dir.join(&name);
    if !path_exists(&candidate) {
        return candidate;
    }

    let (stem, ext) = split_stem_ext(&name);
    let mut idx = 1u64;
    loop {
        let next_name = match ext {
            Some(ext) => format!("{stem} ({idx}).{ext}"),
            None => format!("{name} ({idx})"),
        };
        let next = dir.join(next_name);
        if !path_exists(&next) {
            return next;
        }
        let Some(next_idx) = idx.checked_add(1) else {
            return next;
        };
        idx = next_idx;
    }
}

fn path_exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn split_stem_ext(name: &str) -> (&str, Option<&str>) {
    let Some(dot) = name.rfind('.') else {
        return (name, None);
    };
    if dot == 0 || dot + 1 >= name.len() {
        return (name, None);
    }
    (&name[..dot], Some(&name[dot + 1..]))
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = 0;
    for (idx, ch) in s.char_indices() {
        if idx + ch.len_utf8() > max_bytes {
            break;
        }
        end = idx + ch.len_utf8();
    }
    &s[..end]
}

fn truncate_preserving_ext(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }

    if let (stem, Some(ext)) = split_stem_ext(name) {
        let ext_len = ext.len() + 1;
        if ext_len <= MAX_EXTENSION_BYTES && ext_len < max_bytes {
            let keep_stem = max_bytes - ext_len;
            let clipped_stem = truncate_utf8_bytes(stem, keep_stem).trim_end();
            if !clipped_stem.is_empty() {
                return format!("{clipped_stem}.{ext}");
            }
        }
    }

    let clipped = truncate_utf8_bytes(name, max_bytes).trim_end();
    if clipped.is_empty() || clipped == "." || clipped == ".." {
        FALLBACK_FILENAME.to_string()
    } else {
        clipped.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;

    #[test]
    fn sanitizes_traversal_windows_hidden_empty_and_unicode() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename(r"C:\temp\dir\report.pdf"), "report.pdf");
        assert_eq!(sanitize_filename("dir/"), "download");
        assert_eq!(sanitize_filename(""), "download");
        assert_eq!(sanitize_filename("   "), "download");
        assert_eq!(sanitize_filename("."), "download");
        assert_eq!(sanitize_filename(".."), "download");
        assert_eq!(sanitize_filename(".hidden"), "hidden");
        assert_eq!(sanitize_filename("  ..secret  "), "secret");
        assert_eq!(sanitize_filename("café notes (1).txt"), "café notes (1).txt");
        assert_eq!(sanitize_filename("bad\0name\nfile:*.zip"), "bad_name_file__.zip");

        let long_name = format!("{}.tar.gz", "a".repeat(220));
        let sanitized = sanitize_filename(&long_name);
        assert_eq!(sanitized.len(), MAX_FILENAME_BYTES);
        assert!(sanitized.ends_with(".gz"));

        let multibyte = format!("{}.pdf", "é".repeat(180));
        let sanitized_mb = sanitize_filename(&multibyte);
        assert!(sanitized_mb.len() <= MAX_FILENAME_BYTES);
        assert!(sanitized_mb.ends_with(".pdf"));
    }

    #[test]
    fn allocates_collision_free_download_paths() {
        let dir = env::temp_dir().join(format!("browser-core-dl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let p0 = unique_download_path(&dir, "report.pdf");
        assert_eq!(p0, dir.join("report.pdf"));
        fs::write(&p0, b"first").unwrap();

        let p1 = unique_download_path(&dir, "report.pdf");
        assert_eq!(p1, dir.join("report (1).pdf"));
        fs::write(&p1, b"second").unwrap();

        let p2 = unique_download_path(&dir, "report.pdf");
        assert_eq!(p2, dir.join("report (2).pdf"));

        let no_ext0 = unique_download_path(&dir, "README");
        assert_eq!(no_ext0, dir.join("README"));
        fs::write(&no_ext0, b"a").unwrap();

        let no_ext1 = unique_download_path(&dir, "README");
        assert_eq!(no_ext1, dir.join("README (1)"));

        let traversal = unique_download_path(&dir, "../../evil.bin");
        assert_eq!(traversal, dir.join("evil.bin"));

        let _ = fs::remove_dir_all(&dir);
    }
}
