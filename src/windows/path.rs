use std::path::PathBuf;

use anyhow::{Result, bail};

pub(crate) fn is_relative(value: &str) -> bool {
    !value.trim().is_empty()
        && !has_root(value)
        && !value
            .split(['\\', '/'])
            .any(|segment| matches!(segment, "." | ".."))
}

fn has_root(value: &str) -> bool {
    value.starts_with('/') || value.starts_with('\\') || has_drive_prefix(value)
}

fn has_drive_prefix(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(letter) if letter.is_ascii_alphabetic())
        && matches!(chars.next(), Some(':'))
}

pub(crate) fn normalize(value: &str, id: &str) -> Result<PathBuf> {
    if has_root(value) {
        bail!("install file '{id}' has invalid Windows destination: {value}");
    }
    let mut normalized = PathBuf::new();
    for segment in value.split(['\\', '/']) {
        match segment {
            "" | "." => {}
            ".." => bail!("install file '{id}' has invalid Windows destination: {value}"),
            part => normalized.push(part),
        }
    }
    if normalized.as_os_str().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{is_relative, normalize};

    #[test]
    fn validates_windows_relative_paths_independently_of_host() {
        assert!(is_relative(r"bin\demo.exe"));
        assert!(is_relative("bin/demo.exe"));
        assert!(!is_relative(r"C:\Program Files\Demo"));
        assert!(!is_relative("C:demo.exe"));
        assert!(!is_relative(r"\bin\demo.exe"));
        assert!(!is_relative("/bin/demo.exe"));
        assert!(!is_relative(r"bin\..\demo.exe"));
        assert!(!is_relative("bin/./demo.exe"));
        assert!(!is_relative(""));
    }

    #[test]
    fn normalizes_windows_separators_independently_of_host() {
        assert_eq!(
            normalize(r"bin\sub/demo.exe", "demo").unwrap(),
            PathBuf::from("bin").join("sub").join("demo.exe")
        );
        assert!(
            normalize(r"C:\bin\demo.exe", "demo")
                .unwrap_err()
                .to_string()
                .contains("invalid Windows destination")
        );
        assert!(
            normalize(r"bin\..\demo.exe", "demo")
                .unwrap_err()
                .to_string()
                .contains("invalid Windows destination")
        );
        assert!(normalize(r"bin\.\demo.exe", "demo").is_ok());
    }
}
