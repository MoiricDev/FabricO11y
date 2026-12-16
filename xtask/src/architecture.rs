use proc_macro2::{TokenStream, TokenTree};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};
const PORTABLE_QUERY_ALLOW: &[&str] = &[
    "fabric-query-contract",
    "fabric-ops",
    "serde",
    "serde_core",
    "serde_derive",
    "serde_json",
    "proc-macro2",
    "quote",
    "syn",
    "unicode-ident",
    "itoa",
    "memchr",
    "zmij",
];

#[derive(Deserialize)]
struct Policy {
    crates: BTreeMap<String, Vec<String>>,
    headless: HeadlessPolicy,
    optional_crates: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct HeadlessPolicy {
    roots: Vec<String>,
    renderer_families: Vec<String>,
    optional_packages: Vec<String>,
}
fn audit(tokens: TokenStream) -> Result<(), String> {
    let mut declaration = false;
    for token in tokens {
        match token {
            TokenTree::Group(g) => {
                if declaration
                    && matches!(
                        g.delimiter(),
                        proc_macro2::Delimiter::Brace | proc_macro2::Delimiter::Parenthesis
                    )
                {
                    for field_token in g.stream() {
                        if matches!(field_token, TokenTree::Ident(ref i) if i == "pub") {
                            return Err("kernel state fields must be private".into());
                        }
                    }
                    if g.delimiter() == proc_macro2::Delimiter::Brace {
                        declaration = false;
                    }
                }
                audit(g.stream())?;
            }
            TokenTree::Ident(ref i) if i == "struct" || i == "enum" => declaration = true,
            TokenTree::Punct(ref p) if p.as_char() == ';' => declaration = false,
            TokenTree::Ident(i)
                if [
                    "unsafe",
                    "assume",
                    "admit",
                    "external",
                    "external_body",
                    "assume_specification",
                    "external_fn_specification",
                ]
                .contains(&i.to_string().as_str()) =>
            {
                return Err(format!("unreviewed kernel token: {i}"));
            }
            _ => {}
        }
    }
    Ok(())
}
fn files(path: &Path) -> Result<(), String> {
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            files(&path)?;
        } else if path.extension().is_some_and(|s| s == "rs") {
            let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            audit(
                text.parse()
                    .map_err(|e| format!("cannot parse {}: {e}", path.display()))?,
            )?;
        }
    }
    Ok(())
}
// These small Sans-I/O profiles are deliberately allowlisted transitively.
fn check_profile_graph(root_name: &str, graph: &str, allowed: &[&str]) -> Result<(), String> {
    for package in graph
        .lines()
        .filter_map(|line| line.split_whitespace().next())
    {
        if !allowed.contains(&package) {
            return Err(format!(
                "unreviewed transitive dependency for {root_name}: {package}"
            ));
        }
    }
    if !graph
        .lines()
        .any(|line| line.split_whitespace().next() == Some(root_name))
    {
        return Err(format!("missing profile root {root_name}"));
    }
    Ok(())
}

// Only workspace members are reviewed; metadata --no-deps never fetches or
// builds optional dependency closures. Lockfiles must already be present.
fn check_optional_metadata(
    metadata: &serde_json::Value,
    policy: &Policy,
    expected_members: &[&str],
    expected_defaults: &[&str],
) -> Result<(), String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("missing optional packages")?;
    let members = metadata["workspace_members"]
        .as_array()
        .ok_or("missing optional members")?;
    let defaults = metadata["workspace_default_members"]
        .as_array()
        .ok_or("missing optional defaults")?;
    let names = |ids: &[serde_json::Value]| -> Result<Vec<String>, String> {
        ids.iter()
            .map(|id| {
                let package = packages
                    .iter()
                    .find(|p| p["id"] == *id)
                    .ok_or("unknown optional member")?;
                Ok(package["name"]
                    .as_str()
                    .ok_or("missing optional name")?
                    .to_owned())
            })
            .collect()
    };
    let mut actual = names(members)?;
    let mut expected: Vec<String> = expected_members.iter().map(|s| (*s).into()).collect();
    actual.sort();
    expected.sort();
    if actual != expected {
        return Err("optional workspace members differ from policy".into());
    }
    let mut actual = names(defaults)?;
    let mut expected: Vec<String> = expected_defaults.iter().map(|s| (*s).into()).collect();
    actual.sort();
    expected.sort();
    if actual != expected {
        return Err("optional workspace defaults differ from policy".into());
    }
    for name in names(members)? {
        let package = packages
            .iter()
            .find(|p| p["name"].as_str() == Some(name.as_str()))
            .ok_or("missing optional package")?;
        let allowed = policy
            .optional_crates
            .get(&name)
            .ok_or_else(|| format!("unreviewed optional crate: {name}"))?;
        for dep in package["dependencies"]
            .as_array()
            .ok_or("missing optional dependencies")?
        {
            let dep = dep["name"].as_str().ok_or("missing dependency name")?;
            if !allowed.iter().any(|a| a == dep) {
                return Err(format!("unreviewed dependency {name} -> {dep}"));
            }
        }
    }
    Ok(())
}

pub fn check(root: &Path) -> Result<(), String> {
    let policy: Policy = toml::from_str(
        &fs::read_to_string(root.join("verification/architecture.toml"))
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let metadata: serde_json::Value = serde_json::from_str(&super::output(
        "cargo",
        &["metadata", "--no-deps", "--format-version", "1", "--locked"],
        root,
    )?)
    .map_err(|e| e.to_string())?;
    for package in metadata["packages"].as_array().ok_or("missing packages")? {
        let name = package["name"].as_str().ok_or("missing name")?;
        let allowed = policy
            .crates
            .get(name)
            .ok_or_else(|| format!("unreviewed crate: {name}"))?;
        for dependency in package["dependencies"]
            .as_array()
            .ok_or("missing dependencies")?
        {
            let dep = dependency["name"]
                .as_str()
                .ok_or("missing dependency name")?;
            if !allowed.iter().any(|a| a == dep) {
                return Err(format!("unreviewed dependency {name} -> {dep}"));
            }
        }
    }
    for (manifest, members, defaults) in [
        (
            "frontend/Cargo.toml",
            &[
                "fabric-app-core",
                "fabric-app-parity",
                "fabric-app-wasm",
                "fabric-ui-dom",
            ][..],
            &["fabric-app-core"][..],
        ),
        (
            "frontend/gateway/Cargo.toml",
            &["fabric-ui-gateway-core"][..],
            &["fabric-ui-gateway-core"][..],
        ),
        (
            "frontend/desktop/Cargo.toml",
            &["fabric-desktop"][..],
            &["fabric-desktop"][..],
        ),
    ] {
        let metadata: serde_json::Value = serde_json::from_str(&super::output(
            "cargo",
            &[
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--locked",
                "--offline",
                "--manifest-path",
                manifest,
            ],
            root,
        )?)
        .map_err(|e| e.to_string())?;
        check_optional_metadata(&metadata, &policy, members, defaults)?;
    }
    let mut args = vec![
        "tree",
        "--locked",
        "--edges",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ];
    for package in &policy.headless.roots {
        args.extend(["--package", package]);
    }
    let graph = super::output("cargo", &args, root)?;
    for package in graph
        .lines()
        .filter_map(|line| line.split_whitespace().next())
    {
        if policy
            .headless
            .optional_packages
            .iter()
            .any(|name| name == package)
            || policy.headless.renderer_families.iter().any(|family| {
                package == family
                    || package
                        .strip_prefix(family)
                        .is_some_and(|suffix| suffix.starts_with('-') || suffix.starts_with('_'))
            })
        {
            return Err(format!(
                "renderer dependency in default headless graph: {package}"
            ));
        }
    }
    for (package, allowed) in [
        ("fabric-query-contract", PORTABLE_QUERY_ALLOW),
        ("fabric-ports", &["fabric-ports"][..]),
        ("fabric-ops", &["fabric-ops"][..]),
        ("fabric-colloquium", &["fabric-colloquium"][..]),
        (
            "fabric-corpus",
            &[
                "fabric-corpus",
                "sha2",
                "cfg-if",
                "cpufeatures",
                "libc",
                "digest",
                "block-buffer",
                "crypto-common",
                "generic-array",
                "typenum",
                "version_check",
            ][..],
        ),
    ] {
        for target in ["x86_64-unknown-linux-gnu", "wasm32-unknown-unknown"] {
            let graph = super::output(
                "cargo",
                &[
                    "tree",
                    "--locked",
                    "--offline",
                    "--edges",
                    "normal,build",
                    "--prefix",
                    "none",
                    "--format",
                    "{p}",
                    "--target",
                    target,
                    "--package",
                    package,
                ],
                root,
            )?;
            check_profile_graph(package, &graph, allowed)?;
        }
    }
    files(&root.join("admission-kernel/src"))?;
    check_governance_manifests(root, &metadata)?;
    check_model_agnostic_inner_crates(root)?;
    check_wave11_hexagonal_gates(root, &metadata)?;
    println!("Architecture boundaries passed");
    Ok(())
}

#[derive(Deserialize)]
struct PurityPolicy {
    policy: PurityFlags,
    crates: BTreeMap<String, PurityCrateEntry>,
    deny: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct PurityFlags {
    sans_io: bool,
    build_scripts: bool,
    model_agnostic: bool,
}

#[derive(Deserialize)]
struct PurityCrateEntry {
    allowed_workspace_deps: Vec<String>,
    allowed_external_deps: Vec<String>,
}

fn check_governance_manifests(root: &Path, metadata: &serde_json::Value) -> Result<(), String> {
    let caps_raw = fs::read_to_string(root.join("docs/architecture/capabilities.toml"))
        .map_err(|e| format!("missing docs/architecture/capabilities.toml: {e}"))?;
    let caps_val: toml::Value = toml::from_str(&caps_raw)
        .map_err(|e| format!("invalid docs/architecture/capabilities.toml: {e}"))?;
    let caps_table = caps_val
        .get("capabilities")
        .and_then(toml::Value::as_table)
        .ok_or("docs/architecture/capabilities.toml missing [capabilities] table")?;
    if caps_table.is_empty() {
        return Err("docs/architecture/capabilities.toml declares zero capabilities".into());
    }

    let tb_raw = fs::read_to_string(root.join("verification/trust-boundary.toml"))
        .map_err(|e| format!("missing verification/trust-boundary.toml: {e}"))?;
    let tb_val: toml::Value = toml::from_str(&tb_raw)
        .map_err(|e| format!("invalid verification/trust-boundary.toml: {e}"))?;
    if tb_val.get("protected").is_none() || tb_val.get("implementation").is_none() {
        return Err(
            "verification/trust-boundary.toml must define [protected.*] and [implementation]"
                .into(),
        );
    }

    let purity_raw = fs::read_to_string(root.join("fabric-core/PURITY.toml"))
        .map_err(|e| format!("missing fabric-core/PURITY.toml: {e}"))?;
    let purity: PurityPolicy =
        toml::from_str(&purity_raw).map_err(|e| format!("invalid fabric-core/PURITY.toml: {e}"))?;
    if !purity.policy.sans_io || purity.policy.build_scripts || !purity.policy.model_agnostic {
        return Err("fabric-core/PURITY.toml must enforce sans_io=true, build_scripts=false, model_agnostic=true".into());
    }

    let packages = metadata["packages"]
        .as_array()
        .ok_or("missing packages in cargo metadata")?;
    for (crate_name, rules) in &purity.crates {
        let pkg = packages
            .iter()
            .find(|p| p["name"].as_str() == Some(crate_name.as_str()))
            .ok_or_else(|| format!("PURITY.toml lists unknown crate `{crate_name}`"))?;
        for dep in pkg["dependencies"]
            .as_array()
            .ok_or("missing dependencies")?
        {
            if dep["kind"].as_str() == Some("dev") {
                continue;
            }
            let dep_name = dep["name"].as_str().ok_or("missing dependency name")?;
            for (class, denied) in &purity.deny {
                if denied.iter().any(|d| d == dep_name) {
                    return Err(format!(
                        "purity violation: `{crate_name}` depends on denied {class} crate `{dep_name}`"
                    ));
                }
            }
            let allowed = rules.allowed_workspace_deps.iter().any(|d| d == dep_name)
                || rules.allowed_external_deps.iter().any(|d| d == dep_name);
            if !allowed {
                return Err(format!(
                    "purity violation: `{crate_name}` depends on unallowlisted crate `{dep_name}`"
                ));
            }
        }
    }
    Ok(())
}

fn scan_dir_for_vendor_models(root: &Path, dir: &Path, forbidden: &[&str]) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            scan_dir_for_vendor_models(root, &path, forbidden)?;
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("rs" | "toml")
        ) {
            let body = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let lower = body.to_ascii_lowercase();
            for needle in forbidden {
                if lower.contains(needle) {
                    let rel = path.strip_prefix(root).unwrap_or(&path).display();
                    return Err(format!(
                        "model-agnostic inner-crate violation: `{rel}` references forbidden vendor model identifier `{needle}`"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn check_model_agnostic_inner_crates(root: &Path) -> Result<(), String> {
    const FORBIDDEN_VENDORS: &[&str] = &["qwen4", "qwen_4", "lfm2", "lfm_2"];
    for crate_dir in [
        "fabric-core",
        "admission-kernel",
        "fabric-ports",
        "fabric-app",
    ] {
        let dir = root.join(crate_dir);
        if dir.is_dir() {
            scan_dir_for_vendor_models(root, &dir, FORBIDDEN_VENDORS)?;
        }
    }
    Ok(())
}

fn check_ports_no_std_metadata(root: &Path, metadata: &serde_json::Value) -> Result<(), String> {
    let lib_rs = fs::read_to_string(root.join("fabric-ports/src/lib.rs"))
        .map_err(|e| format!("missing fabric-ports/src/lib.rs: {e}"))?;
    if !lib_rs.contains("#![no_std]") {
        return Err(
            "FORBIDDEN [ports-not-no-std]: fabric-ports/src/lib.rs must declare #![no_std]".into(),
        );
    }
    if !lib_rs.contains("#![forbid(unsafe_code)]") {
        return Err("FORBIDDEN [ports-missing-forbid-unsafe]: fabric-ports/src/lib.rs must declare #![forbid(unsafe_code)]".into());
    }
    let prod_body = lib_rs
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(lib_rs.as_str());
    if prod_body.contains("std::") {
        return Err(
            "FORBIDDEN [ports-uses-std]: fabric-ports production source references std::".into(),
        );
    }
    let packages = metadata["packages"]
        .as_array()
        .ok_or("missing packages in cargo metadata")?;
    let pkg = packages
        .iter()
        .find(|p| p["name"].as_str() == Some("fabric-ports"))
        .ok_or("fabric-ports missing from workspace metadata")?;
    for dep in pkg["dependencies"]
        .as_array()
        .ok_or("missing fabric-ports dependencies")?
    {
        if dep["kind"].as_str() == Some("dev") {
            continue;
        }
        let dep_name = dep["name"].as_str().ok_or("missing dependency name")?;
        return Err(format!(
            "FORBIDDEN [ports-unallowlisted-dep]: fabric-ports must have zero runtime dependencies, found `{dep_name}`"
        ));
    }
    Ok(())
}

fn check_app_deps_metadata(root: &Path, metadata: &serde_json::Value) -> Result<(), String> {
    const ALLOWED_APP_DEPS: &[&str] = &["admission-kernel", "fabric-core", "fabric-ports"];
    const FORBIDDEN_AMBIENT_IO: &[&str] = &[
        "std::fs",
        "std::net",
        "std::process::Command",
        "std::env::",
        "Instant::now",
        "SystemTime::now",
    ];
    let lib_rs = fs::read_to_string(root.join("fabric-app/src/lib.rs"))
        .map_err(|e| format!("missing fabric-app/src/lib.rs: {e}"))?;
    if !lib_rs.contains("#![forbid(unsafe_code)]") {
        return Err("FORBIDDEN [app-missing-forbid-unsafe]: fabric-app/src/lib.rs must declare #![forbid(unsafe_code)]".into());
    }
    let packages = metadata["packages"]
        .as_array()
        .ok_or("missing packages in cargo metadata")?;
    let pkg = packages
        .iter()
        .find(|p| p["name"].as_str() == Some("fabric-app"))
        .ok_or("fabric-app missing from workspace metadata")?;
    for dep in pkg["dependencies"]
        .as_array()
        .ok_or("missing fabric-app dependencies")?
    {
        if dep["kind"].as_str() == Some("dev") {
            continue;
        }
        let dep_name = dep["name"].as_str().ok_or("missing dependency name")?;
        if !ALLOWED_APP_DEPS.contains(&dep_name) {
            return Err(format!(
                "FORBIDDEN [app-depends-outside-core-and-ports]: fabric-app depends on `{dep_name}`"
            ));
        }
    }
    scan_dir_for_ambient_io(root, &root.join("fabric-app/src"), FORBIDDEN_AMBIENT_IO)?;
    Ok(())
}

fn scan_dir_for_ambient_io(root: &Path, dir: &Path, forbidden: &[&str]) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            scan_dir_for_ambient_io(root, &path, forbidden)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            let body = fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let prod = body.split("#[cfg(test)]").next().unwrap_or(body.as_str());
            for needle in forbidden {
                if prod.contains(needle) {
                    let rel = path.strip_prefix(root).unwrap_or(&path).display();
                    return Err(format!(
                        "FORBIDDEN [app-ambient-io]: `{rel}` references `{needle}`"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn check_core_arrow_free(root: &Path) -> Result<(), String> {
    let graph = super::output(
        "cargo",
        &[
            "tree",
            "--locked",
            "--offline",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
            "--package",
            "fabric-core",
        ],
        root,
    )?;
    for package in graph
        .lines()
        .filter_map(|line| line.split_whitespace().next())
    {
        if package == "arrow"
            || package.starts_with("arrow-")
            || matches!(
                package,
                "parquet" | "chrono" | "tokio" | "redb" | "rusqlite"
            )
        {
            return Err(format!(
                "IMPURE [core-arrow-or-io-transitive]: fabric-core transitively depends on `{package}`"
            ));
        }
    }
    Ok(())
}

fn verify_capabilities_cli_parity(
    caps_table: &toml::map::Map<String, toml::Value>,
    cli_json_raw: &str,
) -> Result<(), String> {
    let mut expected = BTreeMap::<String, (String, String)>::new();
    for (id, entry) in caps_table {
        let tbl = entry
            .as_table()
            .ok_or_else(|| format!("capability `{id}` is not a TOML table"))?;
        let status = tbl
            .get("status")
            .and_then(toml::Value::as_str)
            .unwrap_or("active");
        if status != "active" {
            continue;
        }
        let owner = tbl
            .get("owner")
            .and_then(toml::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("CAPABILITY [missing-owner]: `{id}` missing owner"))?;
        let _ = owner;
        let api_surface = tbl
            .get("api_surface")
            .and_then(toml::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "CAPABILITY [missing-api-surface]: active capability `{id}` missing api_surface"
                )
            })?;
        let cli_command = tbl
            .get("cli_command")
            .and_then(toml::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                format!(
                    "CAPABILITY [missing-cli-command]: active capability `{id}` missing cli_command"
                )
            })?;
        expected.insert(id.clone(), (api_surface.to_owned(), cli_command.to_owned()));
    }

    let cli_val: serde_json::Value = serde_json::from_str(cli_json_raw)
        .map_err(|e| format!("invalid JSON from `fabric capabilities --json`: {e}"))?;
    let reported_list = cli_val["data"]["capabilities"]
        .as_array()
        .or_else(|| cli_val["payload"]["capabilities"].as_array())
        .or_else(|| cli_val["capabilities"].as_array())
        .ok_or("`fabric capabilities --json` missing capabilities array")?;

    let mut reported = BTreeMap::<String, (String, String)>::new();
    for item in reported_list {
        let id = item["id"]
            .as_str()
            .ok_or("`fabric capabilities --json` entry missing `id`")?;
        let api = item["api_surface"]
            .as_str()
            .ok_or_else(|| format!("CLI capability `{id}` missing `api_surface`"))?;
        let cli = item["cli_command"]
            .as_str()
            .ok_or_else(|| format!("CLI capability `{id}` missing `cli_command`"))?;
        if reported
            .insert(id.to_owned(), (api.to_owned(), cli.to_owned()))
            .is_some()
        {
            return Err(format!(
                "CAPABILITY [duplicate-cli-entry]: `{id}` reported more than once"
            ));
        }
    }

    for (id, (exp_api, exp_cli)) in &expected {
        let Some((got_api, got_cli)) = reported.get(id) else {
            return Err(format!(
                "CAPABILITY [missing-from-cli]: active capability `{id}` missing from `fabric capabilities --json`"
            ));
        };
        if got_api != exp_api {
            return Err(format!(
                "CAPABILITY [api-surface-mismatch]: `{id}` registry=`{exp_api}` cli=`{got_api}`"
            ));
        }
        if got_cli != exp_cli {
            return Err(format!(
                "CAPABILITY [cli-command-mismatch]: `{id}` registry=`{exp_cli}` cli=`{got_cli}`"
            ));
        }
    }
    for id in reported.keys() {
        if !expected.contains_key(id) {
            return Err(format!(
                "CAPABILITY [undeclared-cli-entry]: `{id}` reported by CLI but absent from active capabilities.toml"
            ));
        }
    }
    Ok(())
}

fn check_wave11_hexagonal_gates(root: &Path, metadata: &serde_json::Value) -> Result<(), String> {
    check_ports_no_std_metadata(root, metadata)?;
    check_app_deps_metadata(root, metadata)?;
    check_core_arrow_free(root)?;

    let caps_raw = fs::read_to_string(root.join("docs/architecture/capabilities.toml"))
        .map_err(|e| format!("missing docs/architecture/capabilities.toml: {e}"))?;
    let caps_val: toml::Value = toml::from_str(&caps_raw)
        .map_err(|e| format!("invalid docs/architecture/capabilities.toml: {e}"))?;
    let caps_table = caps_val
        .get("capabilities")
        .and_then(toml::Value::as_table)
        .ok_or("docs/architecture/capabilities.toml missing [capabilities] table")?;
    let cli_json = super::output(
        "cargo",
        &[
            "run",
            "--locked",
            "--offline",
            "--quiet",
            "-p",
            "fabric-cli",
            "--bin",
            "fabric",
            "--",
            "capabilities",
            "--json",
        ],
        root,
    )?;
    verify_capabilities_cli_parity(caps_table, &cli_json)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn profile_graph_rejects_unreviewed_transitive_dependency() {
        assert!(
            super::check_profile_graph("fabric-ops", "fabric-ops v1\n", &["fabric-ops"]).is_ok()
        );
        assert!(
            super::check_profile_graph("fabric-ops", "fabric-ops v1\ntokio v1\n", &["fabric-ops"])
                .is_err()
        );
        assert!(super::check_profile_graph("fabric-ops", "", &["fabric-ops"]).is_err());
        assert!(
            super::check_profile_graph(
                "fabric-query-contract",
                "fabric-query-contract v1\nserde v1\n",
                super::PORTABLE_QUERY_ALLOW
            )
            .is_ok()
        );
        for forbidden in ["fabric", "tokio", "rusqlite", "schemars"] {
            let graph = format!("fabric-query-contract v1\n{forbidden} v1\n");
            assert!(
                super::check_profile_graph(
                    "fabric-query-contract",
                    &graph,
                    super::PORTABLE_QUERY_ALLOW
                )
                .is_err()
            );
        }
    }
    #[test]
    fn optional_metadata_rejects_dependency_and_default_drift() {
        let policy: super::Policy =
            toml::from_str(include_str!("../../verification/architecture.toml")).unwrap();
        let mut metadata = serde_json::json!({
            "packages": [
                {"id":"core", "name":"fabric-app-core", "dependencies":[{"name":"serde"}]},
                {"id":"dom", "name":"fabric-ui-dom", "dependencies":[{"name":"leptos"}]},
                {"id":"parity", "name":"fabric-app-parity", "dependencies":[]},
                {"id":"wasm", "name":"fabric-app-wasm", "dependencies":[{"name":"fabric-app-core"}, {"name":"serde_json"}]}
            ],
            "workspace_members":["core", "dom", "parity", "wasm"],
            "workspace_default_members":["core"]
        });
        let members = [
            "fabric-app-core",
            "fabric-ui-dom",
            "fabric-app-parity",
            "fabric-app-wasm",
        ];
        assert!(
            super::check_optional_metadata(&metadata, &policy, &members, &["fabric-app-core"])
                .is_ok()
        );
        metadata["workspace_default_members"] = serde_json::json!(["core", "dom"]);
        assert!(
            super::check_optional_metadata(&metadata, &policy, &members, &["fabric-app-core"])
                .is_err()
        );
        metadata["workspace_default_members"] = serde_json::json!(["core"]);
        metadata["packages"][0]["dependencies"] = serde_json::json!([{"name":"tokio"}]);
        assert!(
            super::check_optional_metadata(&metadata, &policy, &members, &["fabric-app-core"])
                .is_err()
        );
        metadata["packages"][0]["dependencies"] = serde_json::json!([]);
        metadata["packages"][3]["dependencies"] = serde_json::json!([{ "name": "tokio" }]);
        assert!(
            super::check_optional_metadata(&metadata, &policy, &members, &["fabric-app-core"])
                .is_err()
        );
        metadata["packages"][3]["dependencies"] = serde_json::json!([]);
        metadata["workspace_members"] = serde_json::json!(["core", "dom"]);
        assert!(
            super::check_optional_metadata(&metadata, &policy, &members, &["fabric-app-core"])
                .is_err()
        );
    }
    #[test]
    fn rejects_verification_escapes_not_comments() {
        assert!(super::audit("fn a(){ assume(false); }".parse().unwrap()).is_err());
        assert!(super::audit("// assume(false)\nfn a(){}".parse().unwrap()).is_ok());
        assert!(super::audit("#[verifier::external_body] fn a(){}".parse().unwrap()).is_err());
        assert!(super::audit("pub struct State { pub used: usize }".parse().unwrap()).is_err());
        assert!(super::audit("pub struct State(pub usize);".parse().unwrap()).is_err());
        assert!(super::audit("pub struct State { used: usize } impl State { pub fn used(&self) -> usize { self.used } }".parse().unwrap()).is_ok());
    }
    #[test]
    fn model_agnostic_inner_crate_guard_rejects_vendor_symbols() {
        let dir = crate::evidence::non_tmp_tempdir().unwrap();
        let core_src = dir.path().join("fabric-core/src");
        std::fs::create_dir_all(&core_src).unwrap();
        std::fs::write(
            core_src.join("ok.rs"),
            "pub const METRIC: &str = \"foundry.tflops\";\n",
        )
        .unwrap();
        assert!(super::check_model_agnostic_inner_crates(dir.path()).is_ok());
        std::fs::write(
            core_src.join("bad.rs"),
            "pub const MODEL: &str = \"Qwen4\";\n",
        )
        .unwrap();
        let err = super::check_model_agnostic_inner_crates(dir.path()).unwrap_err();
        assert!(err.contains("model-agnostic inner-crate violation"));
    }

    #[test]
    fn app_layer_guard_rejects_adapter_dependency() {
        let dir = crate::evidence::non_tmp_tempdir().unwrap();
        let app_src = dir.path().join("fabric-app/src");
        std::fs::create_dir_all(&app_src).unwrap();
        std::fs::write(app_src.join("lib.rs"), "#![forbid(unsafe_code)]\n").unwrap();
        let ok_meta = serde_json::json!({
            "packages": [
                {
                    "name": "fabric-app",
                    "dependencies": [
                        {"name": "admission-kernel", "kind": null},
                        {"name": "fabric-core", "kind": null},
                        {"name": "fabric-ports", "kind": null}
                    ]
                }
            ]
        });
        assert!(super::check_app_deps_metadata(dir.path(), &ok_meta).is_ok());

        let bad_meta = serde_json::json!({
            "packages": [
                {
                    "name": "fabric-app",
                    "dependencies": [
                        {"name": "fabric-core", "kind": null},
                        {"name": "fabric-store", "kind": null}
                    ]
                }
            ]
        });
        let err = super::check_app_deps_metadata(dir.path(), &bad_meta).unwrap_err();
        assert!(err.contains("FORBIDDEN [app-depends-outside-core-and-ports]"));
    }

    #[test]
    fn ports_no_std_guard_rejects_missing_no_std_or_runtime_dep() {
        let dir = crate::evidence::non_tmp_tempdir().unwrap();
        let ports_src = dir.path().join("fabric-ports/src");
        std::fs::create_dir_all(&ports_src).unwrap();
        std::fs::write(ports_src.join("lib.rs"), "#![forbid(unsafe_code)]\n").unwrap();
        let meta = serde_json::json!({
            "packages": [
                {"name": "fabric-ports", "dependencies": []}
            ]
        });
        assert!(
            super::check_ports_no_std_metadata(dir.path(), &meta)
                .unwrap_err()
                .contains("FORBIDDEN [ports-not-no-std]")
        );
        std::fs::write(
            ports_src.join("lib.rs"),
            "#![no_std]\n#![forbid(unsafe_code)]\n",
        )
        .unwrap();
        assert!(super::check_ports_no_std_metadata(dir.path(), &meta).is_ok());
        let bad_meta = serde_json::json!({
            "packages": [
                {"name": "fabric-ports", "dependencies": [{"name": "serde", "kind": null}]}
            ]
        });
        assert!(
            super::check_ports_no_std_metadata(dir.path(), &bad_meta)
                .unwrap_err()
                .contains("FORBIDDEN [ports-unallowlisted-dep]")
        );
    }

    #[test]
    fn capabilities_parity_guard_rejects_missing_or_mismatched_cli_surface() {
        let toml_val: toml::Value = toml::from_str(
            r#"
[capabilities.fast-ddsketch]
owner = "fabric-core::fast_sketch::FastDDSketch"
layer = "core"
status = "active"
api_surface = "fabric_app::FabricApp::summarize_quantiles"
cli_command = "fabric query"
"#,
        )
        .unwrap();
        let caps = toml_val["capabilities"].as_table().unwrap();
        let ok_json = r#"{"payload":{"capabilities":[{"id":"fast-ddsketch","api_surface":"fabric_app::FabricApp::summarize_quantiles","cli_command":"fabric query"}]}}"#;
        assert!(super::verify_capabilities_cli_parity(caps, ok_json).is_ok());

        let missing_json = r#"{"payload":{"capabilities":[]}}"#;
        assert!(
            super::verify_capabilities_cli_parity(caps, missing_json)
                .unwrap_err()
                .contains("CAPABILITY [missing-from-cli]")
        );

        let mismatch_json = r#"{"payload":{"capabilities":[{"id":"fast-ddsketch","api_surface":"wrong","cli_command":"fabric query"}]}}"#;
        assert!(
            super::verify_capabilities_cli_parity(caps, mismatch_json)
                .unwrap_err()
                .contains("CAPABILITY [api-surface-mismatch]")
        );
    }
}
