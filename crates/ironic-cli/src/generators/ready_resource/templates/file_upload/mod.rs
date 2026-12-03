//! File uploads stored on local disk (or any `Storage` backend).
//!
//! Routes (all under `/files`):
//!
//! - `PUT /files/{name}` — upload the raw request body
//! - `GET /files/{name}` — download
//! - `DELETE /files/{name}` — delete
//! - `GET /files` — list stored names
//!
//! Configure with `UPLOAD_DIR` (default `./var/uploads`) and
//! `UPLOAD_MAX_BYTES` (default 10 MiB). These routes are public: add a guard
//! (for example the auth module's `JwtGuard`) before deploying. For S3 or
//! another object store, implement `ironic::services::storage::Storage` and
//! pass it to [`FileService::new`].

use ironic::prelude::*;

pub mod file_controller;
pub mod file_service;

#[cfg(test)]
mod tests;

pub use file_controller::FileController;
pub use file_service::FileService;

#[derive(Module)]
#[module(
    providers = [FileService],
    controllers = [FileController],
    exports = [FileService],
)]
pub struct FileUploadModule;
