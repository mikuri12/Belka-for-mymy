use super::*;
use std::{ffi::OsString, os::unix::process::CommandExt};
const DIST: &str = "nix-2.34.1-x86_64-linux";
const SHA: &str = "92fc64a0740353215dec590508b9008cc8bd8e7c3d2b387a65da28146a78442f";

pub fn checked(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("no se pudo ejecutar {:?}", cmd.get_program()))?;
    let err = String::from_utf8_lossy(&out.stderr);
    ensure!(out.status.success(), "{} ({})", err.trim(), out.status);
    eprint!("{err}");
    Ok(String::from_utf8(out.stdout)?)
}
pub fn curl(url: &str) -> Command {
    let mut c = Command::new("curl");
    c.args(["-q", "-fsSL", "--proto", "=https", "--max-time", "60", url]);
    c
}
fn verified(path: &Path) -> Result<bool> {
    let mut digest = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()) == SHA)
}

fn namespace(prefix: &Path, store: &Path, writable: bool) -> Result<Command> {
    let bundled = prefix.join("libexec/bwrap");
    let bwrap = env::var_os("BELKA_NIX_BWRAP")
        .filter(|x| !x.is_empty())
        .unwrap_or_else(|| {
            if bundled.is_file() {
                bundled.into()
            } else {
                "bwrap".into()
            }
        });
    let mut cmd = if writable {
        Command::new("timeout")
    } else {
        Command::new(&bwrap)
    };
    if writable {
        cmd.arg("600").arg(bwrap);
    }
    cmd.arg("--die-with-parent");
    for item in fs::read_dir("/")? {
        let path = item?.path();
        if matches!(path.to_str(), Some("/nix" | "/dev" | "/proc")) {
            continue;
        }
        if path.is_symlink() {
            cmd.arg("--symlink")
                .arg(Path::new("/").join(fs::read_link(&path)?))
                .arg(&path);
        } else if path.is_dir() && fs::read_dir(&path).is_ok() {
            cmd.arg("--bind").arg(&path).arg(&path);
        }
    }
    fs::create_dir_all(store)?;
    cmd.args([
        "--proc",
        "/proc",
        "--dev-bind",
        "/dev",
        "/dev",
        "--dir",
        "/nix",
    ])
    .arg(if writable { "--bind" } else { "--ro-bind" })
    .arg(store)
    .arg("/nix/store");
    Ok(cmd)
}
pub fn run(prefix: &Path, target: &str, args: impl Iterator<Item = OsString>) -> Result<()> {
    ensure!(
        target
            .split_once("/bin/")
            .is_some_and(|(root, exe)| output_ok(root) && name_ok(exe)),
        "ejecutable fuera del store administrado"
    );
    Err(
        namespace(prefix, &prefix.join("nix-root/nix/store"), false)?
            .arg(target)
            .args(args)
            .exec()
            .into(),
    )
}
impl Provider {
    pub fn inside(&self, script: &str, args: &[&str]) -> Result<Vec<u8>> {
        let out = namespace(&self.prefix, &self.runtime.join("nix/store"), false)?
            .args(["/usr/bin/timeout", "30", "/bin/sh", "-c", script, "sh"])
            .args(args)
            .output()?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out.stdout)
    }
    fn archive(&self) -> Result<PathBuf> {
        let dir = self.cache.join("nix/engine");
        fs::create_dir_all(&dir)?;
        let file = dir.join(format!("{DIST}.tar.xz"));
        if file.is_file() && verified(&file)? {
            return Ok(file);
        }
        ensure!(
            !flag("BELKA_OFFLINE"),
            "offline: falta el evaluador verificado"
        );
        let temp = tempfile::NamedTempFile::new_in(dir)?;
        checked(
            curl(&format!(
                "https://releases.nixos.org/nix/nix-2.34.1/{DIST}.tar.xz"
            ))
            .arg("-o")
            .arg(temp.path()),
        )?;
        ensure!(verified(temp.path())?, "SHA256 inválido del evaluador");
        temp.persist(&file)?;
        Ok(file)
    }
    pub fn engine(&self) -> Result<Engine<'_>> {
        ensure!(cfg!(target_arch = "x86_64"), "se requiere x86_64-linux");
        let tmp = env::var_os("BELKA_TMPDIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir);
        for dir in [
            &tmp,
            &self.prefix.join("nix-state"),
            &self.cache.join("nix/cache"),
        ] {
            fs::create_dir_all(dir)?
        }
        let session = tempfile::tempdir_in(tmp)?;
        checked(
            Command::new("tar")
                .arg("-xJf")
                .arg(self.archive()?)
                .arg("-C")
                .arg(session.path()),
        )?;
        let store = session.path().join(DIST).join("store");
        let mut paths = Vec::new();
        let mut bin = None;
        for item in fs::read_dir(store)? {
            let item = item?;
            let path = item.path();
            let logical = Path::new("/nix/store").join(item.file_name());
            if logical.to_string_lossy().ends_with("-nix-2.34.1") && path.join("bin/nix").is_file()
            {
                bin = Some(logical.join("bin"));
            }
            paths.push((path, logical));
        }
        Ok(Engine {
            p: self,
            session,
            paths,
            bin: bin.context("distribución Nix incompleta")?,
        })
    }
}
pub struct Engine<'a> {
    p: &'a Provider,
    session: tempfile::TempDir,
    paths: Vec<(PathBuf, PathBuf)>,
    bin: PathBuf,
}
impl Engine<'_> {
    pub fn eval(&self, args: &[&str]) -> Result<Value> {
        Ok(serde_json::from_str(&self.invoke(
            &self.p.prefix.join("nix-evaluation"),
            "nix",
            args,
        )?)?)
    }
    pub fn runtime(&self, args: &[&str]) -> Result<()> {
        self.invoke(
            &self.p.runtime,
            if args.first() == Some(&"--realise") {
                "nix-store"
            } else {
                "nix"
            },
            args,
        )?;
        Ok(())
    }
    fn invoke(&self, root: &Path, program: &str, args: &[&str]) -> Result<String> {
        // El recolector recorre el store físico. Los montajes del evaluador deben quedar fuera.
        let store = if args.starts_with(&["store", "gc"]) {
            self.session.path().join("gc-store")
        } else {
            root.join("nix/store")
        };
        let mut c = namespace(&self.p.prefix, &store, true)?;
        for (path, logical) in &self.paths {
            c.arg("--ro-bind").arg(path).arg(logical);
        }
        for (key, _) in env::vars_os() {
            let s = key.to_string_lossy();
            if s.starts_with("NIX_")
                || matches!(s.as_ref(), "LD_LIBRARY_PATH" | "LD_PRELOAD" | "LD_AUDIT")
            {
                c.env_remove(key);
            }
        }
        let dir = self.session.path();
        c.env("NIX_CONF_DIR", dir.join("conf"))
            .env("NIX_USER_CONF_FILES", "")
            .env("NIX_STATE_DIR", self.p.prefix.join("nix-state"))
            .env("NIX_SSL_CERT_FILE", "/etc/ssl/certs/ca-certificates.crt")
            .env("XDG_CACHE_HOME", self.p.cache.join("nix/cache"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_STATE_HOME", dir.join("state-home"))
            .env("LC_ALL", "C");
        c.arg(self.bin.join(program))
            .arg("--store")
            .arg(root)
            .args(["--extra-experimental-features", "nix-command flakes"]);
        for (k, v) in [
            ("build-users-group", ""),
            ("builders", ""),
            ("allow-import-from-derivation", "false"),
            ("substituters", "https://cache.nixos.org"),
            ("accept-flake-config", "false"),
            ("connect-timeout", "15"),
            ("download-attempts", "2"),
        ] {
            c.args(["--option", k, v]);
        }
        checked(c.args(args))
    }
}
