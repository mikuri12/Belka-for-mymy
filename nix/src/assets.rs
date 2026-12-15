use super::*;
fn key<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|s| s.split_once('='))
        .find_map(|(k, v)| (k.trim() == name).then(|| v.trim()))
}
fn score(path: &str, icon: &str) -> i32 {
    let stem = |s: &str| {
        Path::new(s)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    };
    let want = if [".png", ".svg", ".xpm"]
        .iter()
        .any(|ext| icon.ends_with(ext))
    {
        stem(icon)
    } else {
        icon.to_lowercase()
    };
    let base = stem(path);
    if want.is_empty() || !base.starts_with(&want) {
        return 0;
    }
    let mut n = if base == want { 200 } else { 100 };
    if path.contains("/share/icons/") {
        n += 30
    } else {
        n += 25
    }
    if path.contains("/scalable/") {
        n += 6
    }
    if ["1024", "512", "256", "128"]
        .iter()
        .any(|s| path.contains(s))
    {
        n += 5
    }
    if ["16", "22", "24", "32", "48"]
        .iter()
        .any(|s| path.contains(s))
    {
        n -= 5
    }
    n
}
fn relative<'a>(paths: &[&str], path: &'a str) -> Option<&'a str> {
    let rel = paths
        .iter()
        .find_map(|p| path.strip_prefix(p)?.strip_prefix('/'))?;
    rel.split('/')
        .all(|s| !matches!(s, "" | "." | ".."))
        .then_some(rel)
}
impl Provider {
    fn list(&self, paths: &[&str], script: &str) -> Result<Vec<String>> {
        let bytes = self.inside(script, paths)?;
        let mut files = String::from_utf8_lossy(&bytes)
            .split('\0')
            .filter(|p| relative(paths, p).is_some())
            .map(String::from)
            .collect::<Vec<_>>();
        files.sort();
        Ok(files)
    }
    pub fn assets(&self, v: &Value, dest: &Path) -> Result<()> {
        let paths = outputs(v)?;
        let exe = field(v, "exec")?;
        let files=self.list(&paths,r#"for p do find "$p/share/applications" -maxdepth 1 -name '*.desktop' -xtype f -print0 2>/dev/null || :; done"#)?;
        let mut desktops = vec![];
        for path in files {
            if let Ok(data) = self.inside(r#"cat -- "$1""#, &[&path]) {
                let matches = key(&String::from_utf8_lossy(&data), "Exec")
                    .and_then(shlex::split)
                    .is_some_and(|args| args.first().is_some_and(|s| Path::new(s).ends_with(exe)));
                desktops.push((path, data));
                if matches {
                    desktops.reverse();
                    desktops.truncate(1);
                    break;
                }
            }
        }
        if desktops.len() != 1 {
            return Ok(());
        }
        let (path, data) = desktops.pop().unwrap();
        let write = |path: &str, bytes: &[u8]| -> Result<()> {
            let rel = relative(&paths, path).context("ruta de recurso inválida")?;
            let out = dest.join(rel);
            fs::create_dir_all(out.parent().unwrap())?;
            ensure!(
                out.parent()
                    .unwrap()
                    .canonicalize()?
                    .starts_with(dest.canonicalize()?),
                "destino fuera del staging"
            );
            atomic(&out, bytes)?;
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(out, fs::Permissions::from_mode(0o644))?;
            Ok(())
        };
        write(&path, &data)?;
        let text = String::from_utf8_lossy(&data);
        let Some(icon) = key(&text, "Icon") else {
            return Ok(());
        };
        let candidates = if icon.starts_with('/') {
            if relative(&paths, icon).is_none() {
                return Ok(());
            }
            vec![icon.to_owned()]
        } else {
            let mut icons=self.list(&paths,r#"for p do find "$p/share/icons" "$p/share/pixmaps" -xtype f -print0 2>/dev/null || :; done"#)?;
            icons.retain(|s| score(s, icon) > 0);
            icons.sort_by_cached_key(|s| -score(s, icon));
            icons
        };
        for path in candidates {
            if let Ok(data) = self.inside(r#"test -f "$1" && cat -- "$1""#, &[&path]) {
                write(&path, &data)?;
                break;
            }
        }
        Ok(())
    }
}
