use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
mod assets;
mod engine;
mod resolve;
mod store;

fn flag(key: &str) -> bool {
    matches!(
        env::var(key)
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "yes" | "true"
    )
}
fn directory(key: &str, default: &str) -> Result<PathBuf> {
    let p = match env::var_os(key).filter(|s| !s.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(env::var("HOME")?).join(default),
    };
    Ok(std::path::absolute(p)?)
}
struct Provider {
    prefix: PathBuf,
    cache: PathBuf,
    runtime: PathBuf,
}
impl Provider {
    fn new() -> Result<Self> {
        let prefix = directory("BELKA_PREFIX", ".local/belka")?;
        Ok(Self {
            runtime: prefix.join("nix-root"),
            prefix,
            cache: directory("BELKA_CACHE_DIR", ".cache/belka")?,
        })
    }
    fn lock(&self) -> Result<File> {
        fs::create_dir_all(&self.prefix)?;
        let f = File::options()
            .create(true)
            .append(true)
            .open(self.prefix.join(".nix-provider.lock"))?;
        f.lock()?;
        Ok(f)
    }
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("destino inválido")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.persist(path)?;
    Ok(())
}
fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
// Los hashes del formato 1 usan JSON ordenado con escapes ASCII.
fn canonical(data: &Value) -> String {
    let mut s = String::new();
    for c in data.to_string().encode_utf16() {
        if c < 127 {
            s.push(c as u8 as char)
        } else {
            s.push_str(&format!("\\u{c:04x}"))
        }
    }
    s
}
fn name_ok(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric()) && !s.contains("..") && attr_ok(s)
}
fn attr_ok(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}
fn output_ok(s: &str) -> bool {
    let Some((id, name)) = s
        .strip_prefix("/nix/store/")
        .and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    id.len() == 32
        && id
            .chars()
            .all(|c| "0123456789abcdfghijklmnpqrsvwxyz".contains(c))
        && !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+._?=-".contains(c))
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .with_context(|| format!("falta {k} en metadatos Nix"))
}
fn outputs(v: &Value) -> Result<Vec<&str>> {
    let paths = v["outputs"]
        .as_array()
        .filter(|a| !a.is_empty())
        .context("faltan outputs Nix")?;
    paths
        .iter()
        .map(|p| {
            p.as_str()
                .filter(|s| output_ok(s))
                .context("output Nix inválido")
        })
        .collect()
}
fn validate(v: &Value) -> Result<()> {
    ensure!(
        v["format"] == 1
            && ["name", "exec", "version"]
                .iter()
                .all(|k| v[k].as_str().is_some_and(name_ok)),
        "metadatos inválidos en token Nix"
    );
    ensure!(
        Path::new(field(v, "prefix")?).is_absolute(),
        "prefijo no absoluto"
    );
    outputs(v)?;
    resolve::parts(field(v, "source")?)?;
    Ok(())
}
fn decode(token: &str) -> Result<Value> {
    ensure!(token.len() <= 131072, "token demasiado largo");
    let payload = token
        .strip_prefix("nix+json:")
        .and_then(|x| x.strip_suffix("/bundle.tar.gz"))
        .context("token de paquete Nix inválido")?;
    let v = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload)?)?;
    validate(&v)?;
    Ok(v)
}
fn cli() -> Result<()> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() == Some("run".as_ref()) {
        ensure!(
            args.next().as_deref() == Some("--prefix".as_ref()),
            "falta --prefix"
        );
        let prefix = args.next().context("falta prefijo")?;
        let target = args.next().context("falta ejecutable")?;
        return engine::run(
            Path::new(&prefix),
            target.to_str().context("ruta inválida")?,
            args,
        );
    }
    let args = env::args().skip(1).collect::<Vec<_>>();
    let a = args.iter().map(String::as_str).collect::<Vec<_>>();
    match a.as_slice() {
        ["name", src] => println!("{}", resolve::name(src)?),
        ["source", t] => println!("{}", field(&decode(t)?, "source")?),
        ["metadata", t] => {
            let v = decode(t)?;
            println!("{}\t{}", field(&v, "source")?, field(&v, "exec")?)
        }
        ["resolve", src, name, opts @ ..] => {
            let v = Provider::new()?.resolve(src, name, opts)?;
            let token = URL_SAFE_NO_PAD.encode(canonical(&v));
            println!(
                "{}\tnix+json:{token}/bundle.tar.gz\t{}\t{}",
                field(&v, "version")?,
                hash(store::adapter(&v)?),
                field(&v, "exec")?
            )
        }
        [cmd @ ("archive" | "export-assets"), t, dest] => {
            let p = Provider::new()?;
            let v = decode(t)?;
            ensure!(
                Path::new(field(&v, "prefix")?) == p.prefix,
                "el paquete fue resuelto para otro prefijo de Belka"
            );
            let _lock = p.lock()?;
            if *cmd == "archive" {
                p.materialize(&v, Path::new(dest))?
            } else {
                p.assets(&v, Path::new(dest))?
            }
        }
        ["gc"] => Provider::new()?.gc()?,
        _ => bail!("argumentos inválidos"),
    };
    Ok(())
}
fn main() {
    if let Err(e) = cli() {
        eprintln!("belka-nix: {e:#}");
        std::process::exit(1)
    }
}
