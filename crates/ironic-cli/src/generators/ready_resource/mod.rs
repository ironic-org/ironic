//! Production-ready modules (`ironic generate ready-resource ...`).
//!
//! Each variant is a set of source files under `templates/`, built on
//! ironic's own features (`jwt`, `sessions`, `oauth`, `mailer-smtp`,
//! `storage`) so a generated module compiles and its tests pass without
//! extra crates. The generator writes the files, registers the module, and
//! enables the ironic features it needs in `Cargo.toml`.

use std::path::Path;

use crate::CliError;

use super::{
    GenerationReport,
    common::source::{ensure_items, ensure_module_import, write_generated},
};

/// One generated file: its name inside the module directory and contents.
type Template = (&'static str, &'static str);

macro_rules! templates {
    ($dir:literal: $($file:literal),+ $(,)?) => {
        [$(($file, include_str!(concat!("templates/", $dir, "/", $file)))),+]
    };
}

const COMMON: [Template; 2] = templates!("common": "dto.rs", "users.rs");

const AUTH_BASIC: [Template; 6] = templates!(
    "auth_basic": "mod.rs",
    "auth_controller.rs",
    "auth_service.rs",
    "session_guard.rs",
    "session_service.rs",
    "tests.rs",
);

const AUTH_JWT_PARTS: [Template; 6] = templates!(
    "auth_jwt": "auth_controller.rs",
    "auth_service.rs",
    "jwt_guard.rs",
    "roles.rs",
    "token_service.rs",
    "tests.rs",
);

const AUTH_JWT_MODULE: [Template; 1] = templates!("auth_jwt": "mod.rs");

const AUTH_OAUTH: [Template; 5] = templates!(
    "auth_oauth": "mod.rs",
    "oauth_controller.rs",
    "oauth_service.rs",
    "oauth_sessions.rs",
    "tests.rs",
);

const OAUTH_SERVICE: [Template; 1] = templates!("auth_oauth": "oauth_service.rs");

const AUTH_FULL: [Template; 3] = templates!(
    "auth_full": "mod.rs",
    "oauth_controller.rs",
    "oauth_tests.rs",
);

const EMAIL: [Template; 5] = templates!(
    "email": "mod.rs",
    "email_controller.rs",
    "email_service.rs",
    "templates.rs",
    "tests.rs",
);

const FILE_UPLOAD: [Template; 4] = templates!(
    "file_upload": "mod.rs",
    "file_controller.rs",
    "file_service.rs",
    "tests.rs",
);

/// What one variant generates.
struct Variant<'a> {
    /// Module directory under `src/modules`.
    dir: &'a str,
    /// Root module struct, without the `Module` suffix.
    pascal: &'static str,
    /// Template groups, written in order.
    files: &'a [&'static [Template]],
    /// ironic features the module needs.
    features: &'static [&'static str],
}

/// Generates the full authentication module: passwords, JWT access tokens,
/// roles (RBAC), and OAuth sign-in with GitHub and Google.
///
/// # Errors
///
/// Returns an error if a generated file conflicts with an existing file or
/// cannot be written.
pub fn generate_ready_resource(root: &Path, name: &str) -> Result<GenerationReport, CliError> {
    generate(
        root,
        &Variant {
            dir: name,
            pascal: "Auth",
            files: &[&COMMON, &AUTH_JWT_PARTS, &OAUTH_SERVICE, &AUTH_FULL],
            features: &["jwt", "oauth", "sessions"],
        },
    )
}

/// Generates a password + server-side session (cookie) auth module.
///
/// # Errors
///
/// Returns an error if a generated file conflicts with an existing file or
/// cannot be written.
pub fn generate_ready_resource_basic(root: &Path) -> Result<GenerationReport, CliError> {
    generate(
        root,
        &Variant {
            dir: "auth",
            pascal: "Auth",
            files: &[&COMMON, &AUTH_BASIC],
            features: &["sessions"],
        },
    )
}

/// Generates a password + JWT auth module with roles.
///
/// # Errors
///
/// Returns an error if a generated file conflicts with an existing file or
/// cannot be written.
pub fn generate_ready_resource_jwt(root: &Path) -> Result<GenerationReport, CliError> {
    generate(
        root,
        &Variant {
            dir: "auth",
            pascal: "Auth",
            files: &[&COMMON, &AUTH_JWT_PARTS, &AUTH_JWT_MODULE],
            features: &["jwt"],
        },
    )
}

/// Generates an OAuth sign-in module (GitHub and Google, PKCE).
///
/// # Errors
///
/// Returns an error if a generated file conflicts with an existing file or
/// cannot be written.
pub fn generate_ready_resource_oauth(root: &Path) -> Result<GenerationReport, CliError> {
    generate(
        root,
        &Variant {
            dir: "auth",
            pascal: "Auth",
            files: &[&AUTH_OAUTH],
            features: &["oauth", "sessions"],
        },
    )
}

/// Generates an email module (SMTP or logging mailer, templates).
///
/// # Errors
///
/// Returns an error if a generated file conflicts with an existing file or
/// cannot be written.
pub fn generate_ready_resource_email(root: &Path) -> Result<GenerationReport, CliError> {
    generate(
        root,
        &Variant {
            dir: "email",
            pascal: "Email",
            files: &[&EMAIL],
            features: &["mailer-smtp"],
        },
    )
}

/// Generates a file upload module backed by local storage.
///
/// # Errors
///
/// Returns an error if a generated file conflicts with an existing file or
/// cannot be written.
pub fn generate_ready_resource_file_upload(root: &Path) -> Result<GenerationReport, CliError> {
    generate(
        root,
        &Variant {
            dir: "file_upload",
            pascal: "FileUpload",
            files: &[&FILE_UPLOAD],
            features: &["storage"],
        },
    )
}

fn generate(root: &Path, variant: &Variant<'_>) -> Result<GenerationReport, CliError> {
    let module_dir = root.join("src/modules").join(variant.dir);
    let mut report = GenerationReport::default();
    for (file, contents) in variant.files.iter().flat_map(|group| group.iter()) {
        let path = module_dir.join(file);
        let changed = write_generated(&path, contents)?;
        super::record(&mut report, &path, changed);
    }
    register_module(root, variant.dir, variant.pascal, &mut report);
    super::resource::ensure_serde_dep(root, &mut report);
    ensure_ironic_features(root, variant.features, &mut report);
    Ok(report)
}

/// Registers a generated module: `pub mod` in `src/modules/mod.rs`, `mod modules;`
/// in `src/main.rs`, and the module in the root module's `imports`.
fn register_module(root: &Path, name: &str, pascal: &str, report: &mut GenerationReport) {
    let registry = root.join("src/modules/mod.rs");
    match ensure_items(&registry, &[&format!("pub mod {name};")]) {
        Ok(changed) => super::record(report, &registry, changed),
        Err(error) => report.manual_instructions.push(format!(
            "add `pub mod {name};` to {}: {error}",
            registry.display()
        )),
    }
    super::resource::ensure_main_registration(root, report);

    let app = root.join("src/app.rs");
    let import = format!("crate::modules::{name}::{pascal}Module");
    if !app.is_file() {
        report.manual_instructions.push(format!(
            "add `{import}` to your root module's `imports = [...]`"
        ));
        return;
    }
    match ensure_module_import(&app, &import) {
        Ok(changed) => super::record(report, &app, changed),
        Err(error) => report.manual_instructions.push(format!(
            "add `{import}` to `imports = [...]` in {}: {error}",
            app.display()
        )),
    }
}

/// Enables `features` on the `ironic` dependency in `Cargo.toml`.
fn ensure_ironic_features(root: &Path, features: &[&str], report: &mut GenerationReport) {
    let manifest = root.join("Cargo.toml");
    let manual = || {
        format!(
            "enable the ironic features {} in Cargo.toml",
            features
                .iter()
                .map(|feature| format!("`{feature}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let Ok(content) = std::fs::read_to_string(&manifest) else {
        report.manual_instructions.push(manual());
        return;
    };
    match add_ironic_features(&content, features) {
        Some(updated) if updated == content => {}
        Some(updated) => {
            if std::fs::write(&manifest, updated).is_ok() {
                super::record(report, &manifest, true);
            } else {
                report.manual_instructions.push(manual());
            }
        }
        None => report.manual_instructions.push(manual()),
    }
}

/// Returns `manifest` with `features` added to its single-line `ironic`
/// dependency, or `None` if there is no such line to edit.
fn add_ironic_features(manifest: &str, features: &[&str]) -> Option<String> {
    let mut found = false;
    let mut lines = Vec::new();
    for line in manifest.lines() {
        let Some(spec) = line
            .strip_prefix("ironic")
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix('='))
            .map(str::trim)
        else {
            lines.push(line.to_owned());
            continue;
        };
        found = true;
        lines.push(format!("ironic = {}", with_features(spec, features)?));
    }
    if !found {
        return None;
    }
    let mut updated = lines.join("\n");
    if manifest.ends_with('\n') {
        updated.push('\n');
    }
    Some(updated)
}

/// Adds `features` to an inline dependency spec (`"1.0"` or `{ ... }`).
fn with_features(spec: &str, features: &[&str]) -> Option<String> {
    let quote = |feature: &str| format!("\"{feature}\"");
    if spec.starts_with('"') {
        let list: Vec<String> = features.iter().map(|feature| quote(feature)).collect();
        return Some(format!(
            "{{ version = {spec}, features = [{}] }}",
            list.join(", ")
        ));
    }
    let inner = spec.strip_prefix('{')?.strip_suffix('}')?.trim();
    if let Some(start) = inner.find("features") {
        let open = start + inner[start..].find('[')?;
        let close = open + inner[open..].find(']')?;
        let mut list: Vec<String> = inner[open + 1..close]
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect();
        for feature in features {
            if !list.contains(&quote(feature)) {
                list.push(quote(feature));
            }
        }
        return Some(format!(
            "{{ {}[{}]{} }}",
            &inner[..open],
            list.join(", "),
            &inner[close + 1..]
        ));
    }
    let list: Vec<String> = features.iter().map(|feature| quote(feature)).collect();
    let separator = if inner.is_empty() { "" } else { ", " };
    Some(format!(
        "{{ {inner}{separator}features = [{}] }}",
        list.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::add_ironic_features;

    #[test]
    fn adds_features_to_each_dependency_form() {
        let cases = [
            (
                "[dependencies]\nironic = \"1.3\"\n",
                "[dependencies]\nironic = { version = \"1.3\", features = [\"jwt\"] }\n",
            ),
            (
                "[dependencies]\nironic = { path = \"../ironic\" }\n",
                "[dependencies]\nironic = { path = \"../ironic\", features = [\"jwt\"] }\n",
            ),
            (
                "[dependencies]\nironic = { workspace = true, features = [\"redis\"] }\n",
                "[dependencies]\nironic = { workspace = true, features = [\"redis\", \"jwt\"] }\n",
            ),
            (
                "[dependencies]\nironic = { version = \"1\", features = [\"jwt\"] }\n",
                "[dependencies]\nironic = { version = \"1\", features = [\"jwt\"] }\n",
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(add_ironic_features(input, &["jwt"]).unwrap(), expected);
        }
    }

    #[test]
    fn leaves_other_dependencies_alone() {
        let input = "[dependencies]\nironic-extra = \"1\"\nironic = \"1\"\n";
        let output = add_ironic_features(input, &["storage"]).unwrap();
        assert!(output.contains("ironic-extra = \"1\"\n"));
        assert!(output.contains("ironic = { version = \"1\", features = [\"storage\"] }"));
        assert!(add_ironic_features("[dependencies]\nserde = \"1\"\n", &["jwt"]).is_none());
    }
}
