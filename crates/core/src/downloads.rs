use std::path::{Path, PathBuf};

const MAX_FILENAME_CHARS: usize = 180;
const MAX_EXTENSION_CHARS: usize = 32;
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

    truncate_preserving_ext(trimmed, MAX_FILENAME_CHARS)
}

/// Returns a collision-free path under `dir` using a sanitized filename.
pub fn unique_download_path(dir: &Path, suggested: &str) -> PathBuf {
    let name = sanitize_filename(suggested);
    let candidate = dir.join(&name);
    if path_is_free(&candidate) {
        return candidate;
    }

    let (stem, ext) = split_stem_ext(&name);
    for idx in 1u64.. {
        let next_name = match ext {
            Some(ext) => format!("{stem} ({idx}).{ext}"),
            None => format!("{name} ({idx})"),
        };
        let next = dir.join(next_name);
        if path_is_free(&next) {
            return next;
        }
    }
    unreachable!("unbounded counter exhausted")
}

fn path_is_free(path: &Path) -> bool {
    !path.exists() && path.symlink_metadata().is_err()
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

fn truncate_preserving_ext(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }

    if let (stem, Some(ext)) = split_stem_ext(name) {
        let ext_len = ext.chars().count() + 1;
        if ext_len <= MAX_EXTENSION_CHARS && ext_len < max_chars {
            let keep_stem = max_chars - ext_len;
            let clipped_stem: String = stem.chars().take(keep_stem).collect();
            let clipped_stem = clipped_stem.trim_end();
            if !clipped_stem.is_empty() {
                return format!("{clipped_stem}.{ext}");
            }
        }
    }

    let clipped: String = name.chars().take(max_chars).collect();
    let clipped = clipped.trim_end();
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
        assert_eq!(sanitized.chars().count(), MAX_FILENAME_CHARS);
        assert!(sanitized.ends_with(".gz"));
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
