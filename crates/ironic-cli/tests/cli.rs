//! End-to-end contracts for command parsing and deterministic generation.

use std::{fs, process::Command};

use clap::Parser;
use ironic::{
    CliError,
    cli::{Cli, Command as CliCommand, Generator},
    generators::{
        GenerationReport, generate_controller, generate_decorator, generate_filter,
        generate_gateway, generate_guard, generate_interceptor, generate_middleware,
        generate_module, generate_pipe, generate_provider, generate_ready_resource,
        generate_ready_resource_basic, generate_ready_resource_email,
        generate_ready_resource_file_upload, generate_ready_resource_jwt,
        generate_ready_resource_oauth, generate_repository, generate_resource, generate_service,
        project,
    },
};

#[test]
fn parses_primary_commands_and_generator_aliases() {
    assert!(matches!(
        Cli::try_parse_from(["ironic", "new", "demo"])
            .unwrap()
            .command,
        CliCommand::New(_)
    ));
    assert!(matches!(
        Cli::try_parse_from(["ironic", "g", "co", "users"])
            .unwrap()
            .command,
        CliCommand::Generate(arguments)
            if matches!(arguments.generator, Generator::Controller(_))
    ));
    assert!(matches!(
        Cli::try_parse_from(["ironic", "build", "--", "--release"])
            .unwrap()
            .command,
        CliCommand::Build(arguments) if arguments.cargo_args == ["--release"]
    ));
}

#[test]
fn rejects_names_that_cannot_form_rust_identifiers() {
    let temporary = tempfile::tempdir().unwrap();
    assert!(generate_module(temporary.path(), "123").is_err());
    assert!(generate_module(temporary.path(), "mod").is_err());
}

#[test]
fn derives_a_project_name_from_the_current_directory() {
    let directory = std::path::Path::new("parent").join("test_ironic");
    assert_eq!(
        project::name_from_directory(&directory).unwrap(),
        "test-ironic"
    );
}

#[test]
fn removes_cargo_unsafe_punctuation_from_project_names() {
    let name = project::directory_name("my.api project").unwrap();
    assert_eq!(name, "my-api-project");
}

#[test]
fn creates_a_project_inside_an_existing_directory() {
    let temporary = tempfile::tempdir().unwrap();
    let destination = temporary.path().join("existing_project");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("README.md"), "# Existing notes\n").unwrap();

    project::create(
        &destination,
        "existing_project",
        Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))),
    )
    .unwrap();

    assert!(destination.join("Cargo.toml").is_file());
    assert!(destination.join("src/main.rs").is_file());
    assert_eq!(
        fs::read_to_string(destination.join("README.md")).unwrap(),
        "# Existing notes\n"
    );
}

#[test]
fn checks_all_generated_paths_before_writing_into_an_existing_directory() {
    let temporary = tempfile::tempdir().unwrap();
    let destination = temporary.path().join("existing-project");
    fs::create_dir_all(destination.join("src")).unwrap();
    fs::write(destination.join("src/main.rs"), "fn main() {}\n").unwrap();

    assert!(
        project::create(
            &destination,
            "existing-project",
            Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))),
        )
        .is_err()
    );
    assert!(!destination.join("Cargo.toml").exists());
    assert_eq!(
        fs::read_to_string(destination.join("src/main.rs")).unwrap(),
        "fn main() {}\n"
    );
}

#[test]
fn generators_are_idempotent_and_register_rust_modules() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        root.join("src/app.rs"),
        "use ironic::prelude::*;\n#[derive(Module)]\n#[module()]\nstruct AppModule;\n",
    )
    .unwrap();

    generate_module(root, "users").unwrap();
    generate_controller(root, "users").unwrap();
    generate_service(root, "users").unwrap();
    let second = generate_service(root, "users").unwrap();

    assert!(!second.unchanged.is_empty());
    let registry = fs::read_to_string(root.join("src/modules/mod.rs")).unwrap();
    assert_eq!(registry.matches("pub mod users;").count(), 1);
    let module = fs::read_to_string(root.join("src/modules/users/mod.rs")).unwrap();
    assert_eq!(module.matches("pub mod services;").count(), 1);
    assert_eq!(module.matches("pub mod controller;").count(), 1);
    let services_mod = fs::read_to_string(root.join("src/modules/users/services/mod.rs")).unwrap();
    assert_eq!(services_mod.matches("pub mod users_service;").count(), 1);
    let controller_mod =
        fs::read_to_string(root.join("src/modules/users/controller/mod.rs")).unwrap();
    assert_eq!(
        controller_mod.matches("pub mod users_controller;").count(),
        1
    );
    let main = fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert_eq!(main.matches("mod modules;").count(), 1);
    let app = fs::read_to_string(root.join("src/app.rs")).unwrap();
    assert_eq!(app.matches("crate::modules::users::UsersModule").count(), 1);
}

#[test]
fn unsafe_source_edits_produce_manual_instructions() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "this is not rust").unwrap();

    let report = generate_module(root, "users").unwrap();

    assert!(
        report
            .manual_instructions
            .iter()
            .any(|instruction| instruction.contains("mod modules"))
    );
    assert_eq!(
        fs::read_to_string(root.join("src/main.rs")).unwrap(),
        "this is not rust"
    );
}

/// Every ironic feature the ready resources use. Each generated project is
/// given all of them up front, so the projects build ironic identically and
/// share one target directory instead of compiling it once per variant.
const READY_RESOURCE_FEATURES: &str =
    r#"features = ["jwt", "mailer-smtp", "oauth", "sessions", "storage"]"#;

fn new_project(destination: &std::path::Path, name: &str) {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    project::create(destination, name, Some(workspace)).unwrap();
    let manifest = destination.join("Cargo.toml");
    let content = fs::read_to_string(&manifest).unwrap();
    let content = content.replacen(" }\n", &format!(", {READY_RESOURCE_FEATURES} }}\n"), 1);
    assert!(content.contains(READY_RESOURCE_FEATURES), "{content}");
    fs::write(manifest, content).unwrap();
}

fn assert_cargo_passes(project: &std::path::Path, target: &std::path::Path, command: &[&str]) {
    let (subcommand, rest) = command.split_first().unwrap();
    let status = Command::new("cargo")
        .arg(subcommand)
        .arg("--manifest-path")
        .arg(project.join("Cargo.toml"))
        .args(rest)
        .env("CARGO_TARGET_DIR", target)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "`cargo {}` failed for {}",
        command.join(" "),
        project.display()
    );
}

/// Generates every component into fresh projects and checks that each
/// passes `cargo test` and `cargo clippy -D warnings`.
#[test]
fn generated_projects_build_and_pass_their_tests() {
    type Generate = fn(&std::path::Path, &str) -> Result<GenerationReport, CliError>;
    type GenerateVariant = fn(&std::path::Path) -> Result<GenerationReport, CliError>;
    let temporary = tempfile::tempdir().unwrap();
    let target = temporary.path().join("target");

    // One project with every basic generator plus the full auth module,
    // email, and file uploads.
    let destination = temporary.path().join("sample-api");
    new_project(&destination, "sample-api");
    let first = generate_resource(&destination, "products").unwrap();
    let second = generate_resource(&destination, "products").unwrap();
    assert!(!first.created.is_empty());
    assert!(second.created.is_empty());
    let generators: [(Generate, &str); 12] = [
        (generate_module, "billing"),
        (generate_controller, "billing"),
        (generate_service, "billing"),
        (generate_repository, "billing"),
        (generate_decorator, "current_user"),
        (generate_filter, "http_errors"),
        (generate_gateway, "chat"),
        (generate_guard, "admin"),
        (generate_interceptor, "timing"),
        (generate_middleware, "request_id"),
        (generate_pipe, "trim"),
        (generate_provider, "clock"),
    ];
    for (generate, name) in generators {
        generate(&destination, name).unwrap();
    }
    generate_ready_resource(&destination, "auth").unwrap();
    generate_ready_resource_email(&destination).unwrap();
    generate_ready_resource_file_upload(&destination).unwrap();
    // Regenerating is a no-op.
    assert!(
        generate_ready_resource_email(&destination)
            .unwrap()
            .created
            .is_empty()
    );

    let app = fs::read_to_string(destination.join("src/app.rs")).unwrap();
    for module in [
        "products::ProductsModule",
        "billing::BillingModule",
        "auth::AuthModule",
        "email::EmailModule",
        "file_upload::FileUploadModule",
    ] {
        assert_eq!(app.matches(&format!("crate::modules::{module}")).count(), 1);
    }
    assert_cargo_passes(&destination, &target, &["test"]);
    assert_cargo_passes(
        &destination,
        &target,
        &["clippy", "--all-targets", "--", "-D", "warnings"],
    );

    // The other auth variants all live in `src/modules/auth`, so each gets
    // its own project.
    let variants: [(GenerateVariant, &str); 3] = [
        (generate_ready_resource_basic, "auth-basic"),
        (generate_ready_resource_jwt, "auth-jwt"),
        (generate_ready_resource_oauth, "auth-oauth"),
    ];
    for (generate, name) in variants {
        let destination = temporary.path().join(name);
        new_project(&destination, name);
        generate(&destination).unwrap();
        assert_cargo_passes(&destination, &target, &["test"]);
        assert_cargo_passes(
            &destination,
            &target,
            &["clippy", "--all-targets", "--", "-D", "warnings"],
        );
    }
}

#[test]
fn resource_is_http_even_when_the_manifest_mentions_grpc_or_graphql() {
    let temporary = tempfile::tempdir().unwrap();
    let destination = temporary.path().join("svc");
    project::create(&destination, "svc", None).unwrap();
    let manifest = destination.join("Cargo.toml");
    let mut content = fs::read_to_string(&manifest).unwrap();
    content.push_str("\n[features]\ngrpc = []\ngraphql = []\n");
    fs::write(&manifest, content).unwrap();

    generate_resource(&destination, "orders").unwrap();

    let module = destination.join("src/modules/orders");
    assert!(module.join("controller/orders_controller.rs").is_file());
    assert!(!module.join("orders_grpc.rs").exists());
    let source = fs::read_to_string(module.join("mod.rs")).unwrap();
    assert!(!source.contains("tonic") && !source.contains("async_graphql"));
}

#[test]
fn route_and_graph_inspectors_are_deterministic() {
    let temporary = tempfile::tempdir().unwrap();
    let source = temporary.path().join("src");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("app.rs"),
        r#"
#[derive(Module)]
#[module(imports = [UsersModule], providers = [AppService], controllers = [])]
struct AppModule;

#[derive(Injectable)]
struct AppService { repository: std::sync::Arc<Repository> }

#[controller("/users")]
struct UsersController;

#[routes]
impl UsersController {
    #[get("/:id")]
    async fn find(&self) -> Result<(), HttpError> { Ok(()) }
}
"#,
    )
    .unwrap();

    let mut routes = Vec::new();
    ironic::run_with(
        Cli::try_parse_from(["ironic", "routes", temporary.path().to_str().unwrap()]).unwrap(),
        &mut routes,
    )
    .unwrap();
    assert!(
        String::from_utf8(routes)
            .unwrap()
            .contains("GET     /users/:id")
    );

    let mut graph = Vec::new();
    ironic::run_with(
        Cli::try_parse_from(["ironic", "graph", temporary.path().to_str().unwrap()]).unwrap(),
        &mut graph,
    )
    .unwrap();
    let graph = String::from_utf8(graph).unwrap();
    assert!(graph.contains("\"AppModule\" -> \"UsersModule\" [label=\"imports\"]"));
    assert!(graph.contains("\"AppService\" -> \"std::sync::Arc<Repository>\""));
}
