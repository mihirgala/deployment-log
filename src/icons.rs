use regex::Regex;
use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

static LINKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<!--.*?-->|<link\b[^>]*>").unwrap());
static ATTRS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(rel|href)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
});

fn local(root: &Path, rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    if rel.contains([':', '\\'])
        || !p
            .components()
            .all(|v| matches!(v, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let ext = p.extension()?.to_str()?.to_lowercase();
    if !matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "ico" | "png" | "svg" | "webp" | "gif" | "bmp"
    ) {
        return None;
    }
    let file = root.join(p);
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    file.canonicalize().ok()?.starts_with(root).then_some(file)
}
pub fn find(dir: &Path) -> Option<PathBuf> {
    let root = dir.canonicalize().ok()?;
    for doc in [
        "index.html",
        "public/index.html",
        "src/index.html",
        "web/index.html",
        "app/root.tsx",
        "src/root.tsx",
        "src/routes/__root.tsx",
        "app/routes/__root.tsx",
    ] {
        let file = root.join(doc);
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() < 512 * 1024)
            || !file.canonicalize().is_ok_and(|p| p.starts_with(&root))
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        for tag in LINKS
            .find_iter(&text)
            .map(|m| m.as_str())
            .filter(|t| !t.starts_with("<!--"))
        {
            let (mut icon, mut href) = (false, "");
            for a in ATTRS.captures_iter(tag) {
                let value = (2..=4).find_map(|i| a.get(i)).unwrap().as_str();
                if a[1].eq_ignore_ascii_case("rel") {
                    icon = value
                        .split_whitespace()
                        .any(|v| v.eq_ignore_ascii_case("icon"))
                } else {
                    href = value
                }
            }
            if !icon || href.starts_with("//") || href.contains(':') {
                continue;
            }
            let rel = href
                .split(['?', '#'])
                .next()?
                .trim_start_matches("%PUBLIC_URL%")
                .trim_start_matches('/');
            if rel.is_empty() {
                continue;
            }
            for prefix in ["public/", "", "web/public/", "static/", "src/"] {
                if let Some(p) = local(&root, &format!("{prefix}{rel}")) {
                    return Some(p);
                }
            }
        }
    }
    for prefix in [
        "",
        "public/",
        "web/public/",
        "app/",
        "src/",
        "src/app/",
        "web/",
        "static/",
        "static/img/",
        "src/lib/assets/",
        "assets/",
        "src/assets/",
        "src/assets/auth/",
        ".idea/",
    ] {
        if !root.join(prefix).is_dir() {
            continue;
        }
        for base in ["favicon", "icon", "logo", "apple-touch-icon"] {
            for ext in ["svg", "ico", "png", "jpg", "jpeg", "webp", "gif", "bmp"] {
                if let Some(p) = local(&root, &format!("{prefix}{base}.{ext}")) {
                    return Some(p);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn html_and_fallback() -> std::io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let p = tmp.path();
        fs::create_dir(p.join("public"))?;
        fs::write(p.join("public/team.jpg"), "icon")?;
        fs::write(p.join("favicon.svg"), "fallback")?;
        fs::write(
            p.join("index.html"),
            r#"<!-- <link rel="icon" href="/favicon.svg"> -->
 <link href="%PUBLIC_URL%/team.jpg?v=1" rel="shortcut icon">"#,
        )?;
        assert!(find(p).unwrap().ends_with("public/team.jpg"));
        fs::write(
            p.join("index.html"),
            r#"<link rel="icon" href="https://example.org/team.jpg">"#,
        )?;
        assert!(find(p).unwrap().ends_with("favicon.svg"));
        assert!(local(p, "../team.jpg").is_none());
        Ok(())
    }
}

#[test]
fn common_types() -> std::io::Result<()> {
    for ext in ["png", "jpg", "jpeg", "ico", "svg", "webp", "bmp", "gif"] {
        let tmp = tempfile::tempdir()?;
        let filename = format!("favicon.{ext}");
        fs::write(tmp.path().join(&filename), "icon")?;
        assert!(find(tmp.path()).unwrap().ends_with(filename));
    }
    Ok(())
}
#[test]
#[ignore = "set DEPLOYMENT_ICON_DIR to a workspace to inspect its local icons"]
fn audit_workspace() {
    let folder = std::env::var_os("DEPLOYMENT_ICON_DIR").unwrap();
    let crate::core::Selection::Workspace(_, repos) =
        crate::core::discover(Path::new(&folder), 30).unwrap()
    else {
        panic!()
    };
    let hits = repos
        .iter()
        .filter(|p| {
            let icon = find(p);
            println!(
                "{} : {:?}",
                p.file_name().unwrap().to_string_lossy(),
                icon.as_ref().and_then(|i| i.file_name())
            );
            icon.is_some()
        })
        .count();
    println!("Found local icons for {hits}/{} repositories", repos.len());
}
