use super::*;
use engine::{checked, curl};
const LEGACY: &str = "legacyPackages.x86_64-linux.";
fn selector_ok(s: &str) -> bool {
    s.split('.').all(attr_ok)
}
pub fn parts(src: &str) -> Result<(Option<String>, &str)> {
    ensure!(
        !src.contains(['\r', '\n', '\t', '"', '\\', '\0']),
        "fuente Nix no representable"
    );
    let s = src.strip_prefix("nix:").unwrap_or(src);
    let s = s.strip_prefix("flake:").unwrap_or(s);
    if src.starts_with("nix:") && !src.starts_with("nix:flake:") && selector_ok(s) {
        return Ok((None, s));
    }
    let (url, attr) = s.split_once('#').unwrap_or((s, "default"));
    ensure!(selector_ok(attr), "selector de flake inválido");
    ensure!(
        ["github:", "git+https:", "https:", "path:", "/", "./"]
            .iter()
            .any(|p| url.starts_with(p)),
        "usá nix:paquete o flake:URL#paquete"
    );
    let url = if let Some(repo) = url.strip_prefix("https://github.com/") {
        format!(
            "github:{}",
            repo.trim_end_matches('/').trim_end_matches(".git")
        )
    } else {
        url.to_owned()
    };
    Ok((Some(url), attr))
}
pub fn name(src: &str) -> Result<String> {
    let (url, attr) = parts(src)?;
    let mut n = attr.rsplit('.').next().unwrap();
    if let (Some(url), "default") = (&url, n) {
        let base = url.split('?').next().unwrap().trim_end_matches('/');
        n = if let Some(repo) = base.strip_prefix("github:") {
            repo.split('/')
                .nth(1)
                .context("falta el repositorio de GitHub")?
        } else {
            base.rsplit('/').next().unwrap()
        };
        if base.starts_with("git+https:") {
            n = n.strip_suffix(".git").unwrap_or(n);
        }
    }
    ensure!(name_ok(n), "nombre de paquete inválido");
    Ok(n.to_owned())
}
fn pkgs(reference: &str) -> Result<String> {
    ensure!(
        reference.starts_with("github:") && !reference.contains('$'),
        "referencia Nixpkgs inválida"
    );
    Ok(format!(
        r#"import (builtins.getFlake {}).outPath {{ system = "x86_64-linux"; config.allowUnfree = true; }}"#,
        json!(reference)
    ))
}
fn expression(reference: &str, attr: &str) -> Result<String> {
    ensure!(selector_ok(attr), "atributo Nixpkgs inválido");
    let path = attr
        .split('.')
        .map(|x| json!(x).to_string())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(format!(
        r#"let pkgs = {}; path = [ {path} ]; in if pkgs.lib.hasAttrByPath path pkgs then pkgs.lib.getAttrFromPath path pkgs else throw "BELKA_NIX_ATTRIBUTE_MISSING:{attr}""#,
        pkgs(reference)?
    ))
}
pub fn build_args(data: &Value) -> Result<Vec<String>> {
    let locked = field(data, "locked")?;
    let attr = field(data, "attribute")?;
    if parts(field(data, "source")?)?.0.is_some() {
        ensure!(
            selector_ok(attr) && !locked.starts_with('-'),
            "flake inválido"
        );
        return Ok(vec![format!("{locked}#{attr}")]);
    }
    Ok(vec![
        "--expr".into(),
        expression(
            locked,
            attr.strip_prefix(LEGACY).context("atributo inválido")?,
        )?,
    ])
}
fn missing(e: &engine::Engine, reference: &str, attr: &str) -> Result<(Value, Option<String>)> {
    let names = e.eval(&[
        "eval",
        "--json",
        "--expr",
        &format!(
            "let pkgs = {}; in builtins.attrNames pkgs",
            pkgs(reference)?
        ),
    ])?;
    let len = attr.len();
    let mut matches = names
        .as_array()
        .context("lista inválida")?
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| {
            let other = s.chars().count();
            100 * len.min(other) >= 55 * len.max(other)
        })
        .map(|s| (strsim::normalized_levenshtein(s, attr), s))
        .filter(|x| x.0 >= 0.55)
        .collect::<Vec<_>>();
    matches.sort_by(|a, b| b.0.total_cmp(&a.0));
    let hints = matches
        .iter()
        .take(5)
        .map(|x| format!("nix:{}", x.1))
        .collect::<Vec<_>>()
        .join(", ");
    bail!("Nixpkgs no tiene el atributo '{attr}'. Atributos parecidos: {hints}. Buscá con nix search nixpkgs {attr}")
}
fn cpu_name() -> Result<String> {
    let out = checked(Command::new("gcc").args(["-march=native", "-Q", "--help=target"]))?;
    let cpu = out
        .split_once("-march=")
        .and_then(|x| x.1.split_whitespace().next())
        .context("falta CPU")?;
    ensure!(cpu != "native" && attr_ok(cpu), "CPU inválida");
    Ok(cpu.to_owned())
}
fn evaluate(
    e: &engine::Engine,
    attr: &str,
    reference: &str,
    native: bool,
    meta: &str,
) -> Result<(Value, Option<String>)> {
    let expr = expression(reference, attr)?;
    let eval = |expr: &str| e.eval(&["eval", "--json", "--expr", expr, "--apply", meta]);
    let regular = match eval(&expr) {
        Err(err) if err.to_string().contains("BELKA_NIX_ATTRIBUTE_MISSING:") => {
            return missing(e, reference, attr)
        }
        other => other?,
    };
    if !native {
        return Ok((regular, None));
    }
    let cpu = cpu_name()?;
    let native_expr = format!(
        r#"let pkgs = {}; p = ({expr}); in p.override {{ stdenv = pkgs.stdenvAdapters.withCFlags [ "-march={cpu}" "-mtune={cpu}" ] pkgs.stdenv; }}"#,
        pkgs(reference)?
    );
    let v = eval(&native_expr)?;
    ensure!(
        v["outputs"] != regular["outputs"],
        "la receta ignora el cambio de stdenv"
    );
    e.runtime(&[
        "build",
        "--no-link",
        "--print-build-logs",
        "--expr",
        &native_expr,
        "--option",
        "cores",
        "2",
    ])?;
    Ok((v, Some(cpu)))
}
impl Provider {
    pub fn resolve(&self, src: &str, name: &str, mut opts: &[&str]) -> Result<Value> {
        let mut native = false;
        let mut exe = None;
        while !opts.is_empty() {
            match opts {
                ["--native", rest @ ..] => {
                    native = true;
                    opts = rest
                }
                ["--bin", bin, rest @ ..] => {
                    exe = Some(*bin);
                    opts = rest
                }
                _ => bail!("opción de resolve inválida"),
            }
        }
        ensure!(
            name_ok(name) && exe.is_none_or(name_ok),
            "nombre o ejecutable inválido"
        );
        let (url, attr) = parts(src)?;
        ensure!(!native || url.is_none(), "--native requiere Nixpkgs");
        let key = hash(canonical(&json!([src, name, exe, self.prefix, native])));
        let saved = self.cache.join(format!("nix/resolutions/{key}.json"));
        if saved.is_file() && !flag("BELKA_NIX_REFRESH") {
            let mut data: Value = serde_json::from_slice(&fs::read(saved)?)?;
            validate(&data)?;
            ensure!(
                data["prefix"] == json!(self.prefix)
                    && data["source"] == src
                    && data["name"] == name,
                "resolución incompatible"
            );
            data["launcher"] = json!("rust");
            return Ok(data);
        }
        ensure!(
            !flag("BELKA_OFFLINE"),
            "offline: no hay resolución fijada para {src}"
        );
        let e = self.engine()?;
        let meta =
            include_str!("metadata.nix").replace("ATTR_TAIL", attr.rsplit('.').next().unwrap());
        let (locked, attribute, v, cpu) = if let Some(url) = url {
            let info = e.eval(&["flake", "metadata", "--json", "--no-write-lock-file", &url])?;
            let locked = field(&info, "url")?;
            let v = e.eval(&[
                "eval",
                "--json",
                "--no-write-lock-file",
                &format!("{locked}#{attr}"),
                "--apply",
                &meta,
            ])?;
            (locked.to_owned(), attr.to_owned(), v, None)
        } else {
            let revision = checked(&mut curl(
                "https://channels.nixos.org/nixos-unstable/git-revision",
            ))?;
            let rev = revision.trim();
            ensure!(
                rev.len() == 40 && rev.bytes().all(|x| x.is_ascii_hexdigit()),
                "revisión inválida"
            );
            let locked = format!("github:NixOS/nixpkgs/{rev}");
            let (v, cpu) = evaluate(&e, attr, &locked, native, &meta)?;
            (locked, format!("{LEGACY}{attr}"), v, cpu)
        };
        let version = field(&v, "version")?.replace(
            |c: char| !c.is_ascii_alphanumeric() && !"._+-".contains(c),
            "-",
        );
        let id = hash(canonical(&v["outputs"]));
        let data = json!({
            "format": 1, "launcher": "rust", "name": name, "source": src,
            "locked": locked, "attribute": attribute, "outputs": v["outputs"],
            "exec": exe.or(v["main"].as_str()), "version": format!("{version}+{}",&id[..12]),
            "prefix": self.prefix, "native": native, "cpu": cpu
        });
        validate(&data)?;
        atomic(&saved, canonical(&data).as_bytes())?;
        Ok(data)
    }
}

#[test]
fn build_uses_pinned_source() {
    let mut v = json!({"source":"nix:hello","locked":"github:NixOS/nixpkgs/abc",
                     "attribute":"legacyPackages.x86_64-linux.hello"});
    let args = build_args(&v).unwrap();
    assert_eq!(args[0], "--expr");
    assert!(args[1].contains("github:NixOS/nixpkgs/abc"));
    assert!(args[1].contains("hasAttrByPath"));
    v["attribute"] = json!("hello");
    assert!(build_args(&v).is_err());
    v["source"] = json!("flake:github:NixOS/nixpkgs#hello");
    assert_eq!(build_args(&v).unwrap(), ["github:NixOS/nixpkgs/abc#hello"]);
}

#[test]
fn github_default_and_selector() {
    let (url, attr) = parts("flake:https://github.com/org/pkg.git").unwrap();
    assert_eq!(url.as_deref(), Some("github:org/pkg"));
    assert_eq!(attr, "default");
    assert_eq!(
        name("flake:github:org/pkg#packages.x86_64-linux.tool").unwrap(),
        "tool"
    );
    assert!(parts("flake:github:org/pkg#").is_err());
}

#[test]
fn variants() {
    assert_eq!(
        name("flake:github:org/tool/release/v2?dir=app").unwrap(),
        "tool"
    );
    assert_eq!(
        name("flake:git+https://example.org/team/tool.git?ref=main").unwrap(),
        "tool"
    );
    assert_eq!(name("nix:python312Packages.black").unwrap(), "black");
    for src in [
        "nix:.foo",
        "nix:a..b",
        "flake:github:org/tool#foo..bar",
        "nix:flake:foo",
    ] {
        assert!(parts(src).is_err());
    }
}
