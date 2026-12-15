use super::*;
use flate2::{write::GzEncoder, Compression};
use std::collections::HashSet;

pub fn adapter(v: &Value) -> Result<Vec<u8>> {
    let prefix = field(v, "prefix")?;
    let exe = field(v, "exec")?;
    let target = format!("{}/bin/{exe}", outputs(v)?[0]);
    let legacy = v["launcher"] != "rust";
    let helper = if legacy { "belka_nix.py" } else { "belka-nix" };
    let quote = |s: &str| {
        if s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
        {
            s.to_owned()
        } else {
            format!("'{}'", s.replace('\'', "'\"'\"'"))
        }
    };
    let wrapper = format!(
        "#!/bin/sh\nexec {}{} run --prefix {} {} \"$@\"\n",
        if legacy { "python3 " } else { "" },
        quote(&format!("{prefix}/libexec/{helper}")),
        quote(prefix),
        quote(&target)
    );
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data, mode) in [
        (".belka-nix.json".to_owned(), canonical(v), 0o644),
        (format!("bin/{exe}"), wrapper, 0o755),
    ] {
        let mut h = tar::Header::new_ustar();
        h.set_mode(mode);
        h.set_uid(0);
        h.set_gid(0);
        h.set_mtime(0);
        h.set_size(data.len() as u64);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_path(path)?;
        h.set_cksum();
        // tarfile de Python usa seis dígitos, NUL y espacio para la suma.
        let sum = h.cksum()?;
        h.as_mut_bytes()[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.append(&h, data.as_bytes())?;
    }
    let mut buf = tar.into_inner()?;
    buf.resize(buf.len().next_multiple_of(10240), 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(&buf)?;
    Ok(gz.finish()?)
}
fn dirs(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let mut paths = vec![];
    for e in fs::read_dir(path)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            paths.push(e.path())
        }
    }
    Ok(paths)
}
fn retained(prefix: &Path) -> Result<Vec<Value>> {
    let mut keep = Vec::new();
    for dir in dirs(&directory("BELKA_STATE_DIR", ".local/share/belka")?)? {
        for file in ["manifest", "manifest.bak"] {
            let path = dir.join(file);
            if path.try_exists()? {
                for token in fs::read_to_string(path)?
                    .lines()
                    .filter_map(|l| l.strip_prefix("url="))
                    .filter(|s| s.starts_with("nix+json:"))
                {
                    keep.push(decode(token)?);
                }
            }
        }
    }
    for dir in dirs(&prefix.join("generations"))? {
        let path = dir.join("meta/packages.tsv");
        if path.try_exists()? {
            for row in fs::read_to_string(path)?.lines() {
                if let Some(t) = row
                    .split('\t')
                    .nth(3)
                    .filter(|t| t.starts_with("nix+json:"))
                {
                    keep.push(decode(t)?);
                }
            }
        }
    }
    Ok(keep)
}
impl Provider {
    fn roots(&self) -> PathBuf {
        self.runtime.join("nix/var/nix/gcroots/belka")
    }
    pub fn gc(&self) -> Result<()> {
        if !self.runtime.join("nix/var/nix/db/db.sqlite").is_file() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let data = retained(&self.prefix)?;
        let keep: HashSet<_> = data
            .iter()
            .map(|v| self.roots().join(hash(canonical(v))))
            .collect();
        let pending = self.runtime.join(".gc-pending");
        for p in dirs(&self.roots())? {
            if !keep.contains(&p) {
                File::create(&pending)?;
                fs::remove_dir_all(p)?;
            }
        }
        if pending.try_exists()? {
            self.engine()?.runtime(&[
                "store",
                "gc",
                "--option",
                "keep-derivations",
                "false",
                "--option",
                "keep-outputs",
                "false",
            ])?;
            let store = self.prefix.join("store");
            let versions: HashSet<_> = data
                .iter()
                .map(|v| {
                    store
                        .join(v["name"].as_str().unwrap())
                        .join(v["version"].as_str().unwrap())
                })
                .collect();
            for pkg in dirs(&store)? {
                for ver in dirs(&pkg)? {
                    if !versions.contains(&ver) && ver.join("tree/.belka-nix.json").is_file() {
                        fs::remove_dir_all(ver)?;
                    }
                }
            }
            fs::remove_file(pending)?;
        }
        Ok(())
    }
    pub fn materialize(&self, v: &Value, dest: &Path) -> Result<()> {
        let paths = outputs(v)?;
        let e = self.engine()?;
        if flag("BELKA_OFFLINE") || v["native"] == true {
            e.runtime(&[&["path-info", "--recursive"][..], &paths].concat())?;
        } else if let Err(err) =
            e.runtime(&[&["copy", "--from", "https://cache.nixos.org"][..], &paths].concat())
        {
            eprintln!("belka: {err}. Se intentará compilar localmente");
            let build = resolve::build_args(v)?;
            let mut args = vec!["build", "--no-link", "--print-build-logs"];
            args.extend(build.iter().map(String::as_str));
            args.extend(["--option", "cores", "2"]);
            e.runtime(&args)
                .context("la caché binaria y la compilación local fallaron")?;
        }
        let exe = field(v, "exec")?;
        self.inside(
            r#"test -f "$1" && test -x "$1""#,
            &[&format!("{}/bin/{exe}", paths[0])],
        )
        .with_context(|| {
            format!("el paquete no contiene bin/{exe}; usá -e para elegir el ejecutable")
        })?;
        let roots = self.roots().join(hash(canonical(v)));
        fs::create_dir_all(&roots)?;
        for (i, path) in paths.iter().enumerate() {
            e.runtime(&[
                "--realise",
                path,
                "--add-root",
                &roots.join(i.to_string()).to_string_lossy(),
            ])?
        }
        atomic(dest, &adapter(v)?)
    }
}

#[test]
fn legacy_lock_digest() {
    let data = json!({
        "format": 1,
        "name": "hello",
        "exec": "hello",
        "source": "nix:hello",
        "version": "1.0+abcdef",
        "prefix": "/tmp/example prefix",
        "native": false,
        "locked": "github:NixOS/nixpkgs/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "attribute": "legacyPackages.x86_64-linux.hello",
        "outputs": [
            "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-hello-1.0"
        ]
    });
    assert_eq!(
        hash(adapter(&data).unwrap()),
        "9b8f38f50e7130c30e24e09727b43ef35555d2cad5c02088153071ba89d488e4"
    );
}
