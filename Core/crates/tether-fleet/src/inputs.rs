use std::fs;
use std::path::Path;

const LIMIT: usize = 500;

pub fn expand(paths: &[String]) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    let mut remaining = 10_000;
    for path in paths {
        let before = files.len();
        visit(Path::new(path), 0, &mut remaining, &mut files)?;
        if before == files.len() {
            return Err(format!("no YAML flows in {path}"));
        }
        files[before..].sort();
    }
    Ok(files)
}

fn visit(
    path: &Path,
    depth: usize,
    remaining: &mut usize,
    files: &mut Vec<String>,
) -> Result<(), String> {
    if depth > 32 || *remaining == 0 {
        return Err("flow directory is too large or too deeply nested".into());
    }
    *remaining -= 1;
    let unreadable = || format!("cannot read flow input {}", path.display());
    let info = fs::symlink_metadata(path).map_err(|_| unreadable())?;
    if info.is_dir() {
        for entry in fs::read_dir(path).map_err(|_| unreadable())? {
            let entry = entry.map_err(|_| unreadable())?;
            if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                visit(&entry.path(), depth + 1, remaining, files)?;
            }
        }
    } else if info.is_file()
        && (depth == 0
            || path.extension().is_some_and(|suffix| {
                suffix.eq_ignore_ascii_case("yml") || suffix.eq_ignore_ascii_case("yaml")
            }))
    {
        if files.len() >= LIMIT {
            return Err(format!("use up to {LIMIT} flows per invocation"));
        }
        files.push(path.to_str().ok_or("flow paths must be UTF-8")?.to_owned());
    } else if depth == 0 {
        return Err("choose a regular file or directory, not a link or special file".into());
    }
    Ok(())
}
