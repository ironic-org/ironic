// Templates use `r#"..."#` uniformly, whether or not they contain quotes.
#![allow(clippy::needless_raw_string_hashes)]

use super::naming::Names;

pub(crate) fn module(pascal: &str) -> String {
    format!(
        // Only the module itself: each component generator adds its own
        // `pub mod ...;` line, so the shell never names files that do not exist.
        "use ironic::prelude::*;\n\n#[derive(Module)]\n#[module()]\npub struct {pascal}Module;\n"
    )
}

pub(crate) fn service(names: &Names) -> String {
    format!(
        "use ironic::prelude::*;\n\n/// Business logic for {1}. Add methods here.\n#[derive(Injectable)]\npub struct {0}Service;\n",
        names.pascal, names.kebab
    )
}

pub(crate) fn controller(names: &Names) -> String {
    format!(
        "use ironic::prelude::*;\n\n#[controller(\"/{}\")]\n#[derive(Injectable)]\npub struct {}Controller;\n\n#[routes]\nimpl {}Controller {{\n    #[get(\"/\")]\n    #[api(summary = \"List {}\", tag = \"{}\")]\n    #[resp(200, \"OK\")]\n    #[allow(clippy::unused_async)]\n    async fn list(&self) -> Result<&'static str, HttpError> {{\n        Ok(\"{} controller\")\n    }}\n}}\n",
        names.kebab, names.pascal, names.pascal, names.kebab, names.pascal, names.kebab
    )
}

pub(crate) fn resource_module(names: &Names) -> String {
    format!(
        "use ironic::prelude::*;\n\npub mod controller;\npub mod repositories;\npub mod services;\npub mod dto;\npub mod entities;\n\n#[cfg(test)]\nmod tests;\n\npub use controller::{}Controller;\npub use repositories::{}Repository;\npub use services::{}Service;\n\n#[derive(Module)]\n#[module(\n    providers = [{}Repository, {}Service],\n    controllers = [{}Controller],\n)]\npub struct {}Module;\n",
        names.pascal,
        names.pascal,
        names.pascal,
        names.pascal,
        names.pascal,
        names.pascal,
        names.pascal
    )
}

pub(crate) fn resource_controller(names: &Names) -> String {
    fill(
        r#"use std::sync::Arc;

use ironic::prelude::*;
use ironic::{HttpStatus, Response};

use super::super::dto::{Create__P__Dto, Update__P__Dto};
use super::super::entities::__P__;
use super::super::services::__P__Service;

#[controller("/__kebab__")]
#[derive(Injectable)]
pub struct __P__Controller {
    service: Arc<__P__Service>,
}

#[routes]
impl __P__Controller {
    #[get("/")]
    #[api(summary = "List all __kebab__", tag = "__P__")]
    #[resp(200, "OK")]
    async fn list(&self) -> Result<Json<Vec<__P__>>, HttpError> {
        Ok(Json(self.service.list()))
    }

    #[get("/:id")]
    #[api(summary = "Get one of __kebab__", tag = "__P__")]
    #[resp(200, "OK")]
    async fn get(&self, #[param] id: u64) -> Result<Json<__P__>, HttpError> {
        self.service.get(id).map(Json)
    }

    #[post("/")]
    #[api(summary = "Create one of __kebab__", tag = "__P__")]
    #[resp(201, "Created")]
    async fn create(&self, #[body] input: Create__P__Dto) -> Result<Response, HttpError> {
        let created = self.service.create(input)?;
        Response::json(HttpStatus::CREATED, &created)
    }

    #[patch("/:id")]
    #[api(summary = "Update one of __kebab__", tag = "__P__")]
    #[resp(200, "OK")]
    async fn update(
        &self,
        #[param] id: u64,
        #[body] input: Update__P__Dto,
    ) -> Result<Json<__P__>, HttpError> {
        self.service.update(id, input).map(Json)
    }

    #[delete("/:id")]
    #[api(summary = "Delete one of __kebab__", tag = "__P__")]
    #[resp(204, "No Content")]
    async fn remove(&self, #[param] id: u64) -> Result<Response, HttpError> {
        self.service.remove(id)?;
        Ok(Response::empty(HttpStatus::NO_CONTENT))
    }
}
"#,
        names,
    )
}

pub(crate) fn controller_mod(names: &Names) -> String {
    format!(
        "pub mod {0}_controller;\npub use {0}_controller::{1}Controller;\n",
        names.snake, names.pascal
    )
}

pub(crate) fn services_mod(names: &Names) -> String {
    format!(
        "pub mod {0}_service;\npub use {0}_service::{1}Service;\n",
        names.snake, names.pascal
    )
}

pub(crate) fn dto_mod(names: &Names) -> String {
    format!(
        "pub mod create_{0}_dto;\npub mod update_{0}_dto;\npub use create_{0}_dto::Create{1}Dto;\npub use update_{0}_dto::Update{1}Dto;\n",
        names.snake, names.pascal
    )
}

pub(crate) fn entities_mod(names: &Names) -> String {
    format!(
        "pub mod {0};\npub use {0}::{1};\n",
        names.snake, names.pascal
    )
}

pub(crate) fn create_dto(names: &Names) -> String {
    fill(
        r#"use ironic::prelude::*;
use ironic::serde::{Deserialize, Serialize};

/// Body of `POST /__kebab__`.
#[derive(Debug, Clone, Serialize, Deserialize, OpenApiSchema)]
pub struct Create__P__Dto {
    pub name: String,
}
"#,
        names,
    )
}

pub(crate) fn update_dto(names: &Names) -> String {
    fill(
        r#"use ironic::prelude::*;
use ironic::serde::{Deserialize, Serialize};

/// Body of `PATCH /__kebab__/:id`; absent fields are left unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, OpenApiSchema)]
pub struct Update__P__Dto {
    pub name: Option<String>,
}
"#,
        names,
    )
}

pub(crate) fn entity(names: &Names) -> String {
    fill(
        r#"use ironic::prelude::*;
use ironic::serde::{Deserialize, Serialize};

/// A stored record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, OpenApiSchema)]
pub struct __P__ {
    pub id: u64,
    pub name: String,
}
"#,
        names,
    )
}

pub(crate) fn decorator(names: &Names) -> String {
    format!(
        "use ironic::{{ExtractFuture, ParameterExtractor, RequestContext, create_param_decorator}};\n\nstruct {0};\n\nimpl ParameterExtractor for {0} {{\n    fn extract<'a>(&'a self, _context: &'a mut RequestContext) -> ExtractFuture<'a> {{\n        Box::pin(async move {{\n            Ok(Box::new(String::new()) as ironic::ExtractedValue)\n        }})\n    }}\n\n    fn description(&self) -> &'static str {{\n        \"{1}\"\n    }}\n}}\n\ncreate_param_decorator!({1}, {0});\n",
        names.pascal, names.snake
    )
}

pub(crate) fn filter(names: &Names) -> String {
    format!(
        "use ironic::{{ExceptionFilter, FilterContext, Response, HttpError, HttpStatus}};\n\npub struct {0}Filter;\n\nimpl ExceptionFilter for {0}Filter {{\n    fn catch(&self, error: &HttpError, _ctx: &FilterContext) -> Result<Response, HttpError> {{\n        Err(HttpError::bad_request(\"UNHANDLED\", error.message()))\n    }}\n}}\n",
        names.pascal
    )
}

pub(crate) fn gateway(names: &Names) -> String {
    format!(
        "use ironic::{{web_socket_gateway, subscribe_message, HttpError}};\n\n#[web_socket_gateway(\"/{1}\")]\npub struct {0}Gateway;\n\n#[routes]\nimpl {0}Gateway {{\n    #[subscribe_message(\"message\")]\n    #[allow(clippy::unused_async)]\n    async fn on_message(&self, payload: String) -> Result<String, HttpError> {{\n        Ok(format!(\"Echo: {{}}\", payload))\n    }}\n}}\n",
        names.pascal, names.kebab
    )
}

pub(crate) fn guard(names: &Names) -> String {
    format!(
        "use ironic::{{Guard, GuardDecision, GuardFuture, RequestContext, HttpError}};\n\npub struct {0}Guard;\n\nimpl Guard for {0}Guard {{\n    fn can_activate<'a>(&'a self, _context: &'a mut RequestContext) -> GuardFuture<'a> {{\n        Box::pin(async move {{ Ok(GuardDecision::Allow) }})\n    }}\n}}\n",
        names.pascal
    )
}

pub(crate) fn interceptor(names: &Names) -> String {
    format!(
        "use ironic::{{Interceptor, InterceptorNext, PipelineFuture, RequestContext, HttpError}};\n\npub struct {0}Interceptor;\n\nimpl Interceptor for {0}Interceptor {{\n    fn intercept<'a>(&'a self, context: &'a mut RequestContext, next: InterceptorNext<'a>) -> PipelineFuture<'a> {{\n        Box::pin(async move {{ next.run(context).await }})\n    }}\n}}\n",
        names.pascal
    )
}

pub(crate) fn middleware(names: &Names) -> String {
    format!(
        "use ironic::{{Middleware, MiddlewareNext, PipelineFuture, RequestContext, HttpError}};\n\npub struct {0}Middleware;\n\nimpl Middleware for {0}Middleware {{\n    fn handle<'a>(&'a self, context: &'a mut RequestContext, next: MiddlewareNext<'a>) -> PipelineFuture<'a> {{\n        Box::pin(async move {{ next.run(context).await }})\n    }}\n}}\n",
        names.pascal
    )
}

pub(crate) fn pipe(names: &Names) -> String {
    format!(
        "use ironic::{{ParameterPipe, PipeFuture, ExtractedValue, RequestContext, HttpError}};\n\npub struct {0}Pipe;\n\nimpl ParameterPipe for {0}Pipe {{\n    fn transform<'a>(&'a self, value: ExtractedValue, _context: &'a mut RequestContext) -> PipeFuture<'a> {{\n        Box::pin(async move {{ Ok(value) }})\n    }}\n\n    fn description(&self) -> &'static str {{\n        \"{1}\"\n    }}\n}}\n",
        names.pascal, names.snake
    )
}

pub(crate) fn provider(names: &Names) -> String {
    format!(
        "use ironic::prelude::*;\n\n/// An injectable {1} provider. Add methods here.\n#[derive(Injectable)]\npub struct {0}Provider;\n",
        names.pascal, names.kebab
    )
}

pub(crate) fn repository_mod(names: &Names) -> String {
    format!(
        "pub mod {0}_repository;\npub use {0}_repository::{1}Repository;\n",
        names.snake, names.pascal
    )
}

pub(crate) fn repository(names: &Names) -> String {
    format!(
        "use ironic::prelude::*;\n\n/// Data access for {1}. Add methods here.\n#[derive(Injectable)]\npub struct {0}Repository;\n",
        names.pascal, names.kebab
    )
}

pub(crate) fn resource_service(names: &Names) -> String {
    fill(
        r#"use std::sync::Arc;

use ironic::prelude::*;

use super::super::dto::{Create__P__Dto, Update__P__Dto};
use super::super::entities::__P__;
use super::super::repositories::__P__Repository;

/// Business logic for __kebab__.
#[derive(Injectable)]
pub struct __P__Service {
    repository: Arc<__P__Repository>,
}

impl __P__Service {
    /// Returns every record.
    #[must_use]
    pub fn list(&self) -> Vec<__P__> {
        self.repository.all()
    }

    /// Returns one record.
    ///
    /// # Errors
    ///
    /// `404 __CODE___NOT_FOUND` if there is no record with `id`.
    pub fn get(&self, id: u64) -> Result<__P__, HttpError> {
        self.repository.find(id).ok_or_else(not_found)
    }

    /// Creates a record.
    ///
    /// # Errors
    ///
    /// `400 __CODE___INVALID` if the name is blank.
    pub fn create(&self, input: Create__P__Dto) -> Result<__P__, HttpError> {
        Ok(self.repository.insert(valid_name(input.name)?))
    }

    /// Changes the fields present in `input`.
    ///
    /// # Errors
    ///
    /// `404 __CODE___NOT_FOUND` or `400 __CODE___INVALID`.
    pub fn update(&self, id: u64, input: Update__P__Dto) -> Result<__P__, HttpError> {
        let name = input.name.map(valid_name).transpose()?;
        self.repository.update(id, name).ok_or_else(not_found)
    }

    /// Deletes a record.
    ///
    /// # Errors
    ///
    /// `404 __CODE___NOT_FOUND` if there is no record with `id`.
    pub fn remove(&self, id: u64) -> Result<(), HttpError> {
        if self.repository.delete(id) {
            Ok(())
        } else {
            Err(not_found())
        }
    }
}

fn valid_name(name: String) -> Result<String, HttpError> {
    let name = name.trim().to_owned();
    if name.is_empty() {
        Err(HttpError::bad_request("__CODE___INVALID", "name must not be blank"))
    } else {
        Ok(name)
    }
}

fn not_found() -> HttpError {
    HttpError::not_found("__CODE___NOT_FOUND", "__P__ not found")
}
"#,
        names,
    )
}

pub(crate) fn resource_repository(names: &Names) -> String {
    fill(
        r#"use std::sync::{PoisonError, RwLock};

use super::super::entities::__P__;

/// Stores __kebab__ in memory. Replace with your database.
#[derive(Default)]
pub struct __P__Repository {
    rows: RwLock<Vec<__P__>>,
}

impl __P__Repository {
    /// Registers the repository as a provider.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self::default())
    }

    /// Returns every record, oldest first.
    #[must_use]
    pub fn all(&self) -> Vec<__P__> {
        self.rows.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Finds a record by id.
    #[must_use]
    pub fn find(&self, id: u64) -> Option<__P__> {
        let rows = self.rows.read().unwrap_or_else(PoisonError::into_inner);
        rows.iter().find(|row| row.id == id).cloned()
    }

    /// Inserts a record and returns it with its new id.
    pub fn insert(&self, name: String) -> __P__ {
        let mut rows = self.rows.write().unwrap_or_else(PoisonError::into_inner);
        let id = rows.iter().map(|row| row.id).max().unwrap_or(0) + 1;
        let row = __P__ { id, name };
        rows.push(row.clone());
        row
    }

    /// Updates a record; `None` fields are left unchanged.
    pub fn update(&self, id: u64, name: Option<String>) -> Option<__P__> {
        let mut rows = self.rows.write().unwrap_or_else(PoisonError::into_inner);
        let row = rows.iter_mut().find(|row| row.id == id)?;
        if let Some(name) = name {
            row.name = name;
        }
        Some(row.clone())
    }

    /// Deletes a record and returns whether it existed.
    pub fn delete(&self, id: u64) -> bool {
        let mut rows = self.rows.write().unwrap_or_else(PoisonError::into_inner);
        let before = rows.len();
        rows.retain(|row| row.id != id);
        rows.len() != before
    }
}
"#,
        names,
    )
}

pub(crate) fn test_mod(_names: &Names) -> String {
    "/// Unit tests — service and business logic in isolation (no HTTP).\n#[cfg(test)]\nmod unit;\n/// Integration tests — full HTTP request/response through the framework.\n#[cfg(test)]\nmod integration;\n"
        .to_owned()
}

pub(crate) fn test_unit(names: &Names) -> String {
    fill(
        r#"//! Unit tests for `__P__Repository` — storage logic without HTTP.

use super::super::*;

#[test]
fn inserts_finds_updates_and_deletes() {
    let repository = __P__Repository::default();
    let created = repository.insert("first".to_owned());
    assert_eq!(created.id, 1);
    assert_eq!(repository.find(1), Some(created));

    let updated = repository.update(1, Some("renamed".to_owned())).unwrap();
    assert_eq!(updated.name, "renamed");
    assert!(repository.update(99, None).is_none());

    assert!(repository.delete(1));
    assert!(!repository.delete(1));
    assert!(repository.all().is_empty());
}
"#,
        names,
    )
}

pub(crate) fn test_integration(names: &Names) -> String {
    fill(
        r#"//! Integration tests for `__P__` — full HTTP request/response cycles.
//! Run with `cargo test`.

use ironic::TestApplication;

use super::super::*;
use super::super::dto::{Create__P__Dto, Update__P__Dto};
use super::super::entities::__P__;

async fn app() -> TestApplication {
    TestApplication::new::<__P__Module>()
        .await
        .expect("test application must initialise")
}

#[ironic::test]
async fn create_read_update_delete() {
    let app = app().await;
    app.get("/__kebab__").send().await.assert_json(&Vec::<__P__>::new());

    let created = app
        .post("/__kebab__")
        .json(&Create__P__Dto { name: "first".to_owned() })
        .send()
        .await;
    created.assert_status(201);
    let created: __P__ = created.json().unwrap();

    app.get(format!("/__kebab__/{}", created.id))
        .send()
        .await
        .assert_json(&created);

    let updated = app
        .patch(format!("/__kebab__/{}", created.id))
        .json(&Update__P__Dto { name: Some("renamed".to_owned()) })
        .send()
        .await;
    updated.assert_status(200);
    assert_eq!(updated.json::<__P__>().unwrap().name, "renamed");

    app.delete(format!("/__kebab__/{}", created.id))
        .send()
        .await
        .assert_status(204);
    app.get(format!("/__kebab__/{}", created.id))
        .send()
        .await
        .assert_error("__CODE___NOT_FOUND");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn rejects_blank_names_and_missing_ids() {
    let app = app().await;
    app.post("/__kebab__")
        .json(&Create__P__Dto { name: "  ".to_owned() })
        .send()
        .await
        .assert_error("__CODE___INVALID");
    app.get("/__kebab__/999").send().await.assert_status(404);
    app.delete("/__kebab__/999").send().await.assert_status(404);
    app.shutdown().await.unwrap();
}
"#,
        names,
    )
}

/// Substitutes `__P__` (`PascalCase`), `__kebab__`, and `__CODE__`
/// (`SCREAMING_SNAKE`, for error codes) in a resource template.
fn fill(template: &str, names: &Names) -> String {
    template
        .replace("__P__", &names.pascal)
        .replace("__kebab__", &names.kebab)
        .replace("__CODE__", &names.snake.to_uppercase())
}
