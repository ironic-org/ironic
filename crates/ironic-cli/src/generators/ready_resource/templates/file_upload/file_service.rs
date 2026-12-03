//! Stores uploaded files.

use std::sync::Arc;

use ironic::prelude::*;
use ironic::services::storage::{LocalStorage, Storage, StorageError};
use serde::{Deserialize, Serialize};

/// Default upload limit: 10 MiB.
pub const DEFAULT_MAX_BYTES: usize = 10 * 1024 * 1024;

/// Metadata about a stored file.
#[derive(Clone, Debug, Deserialize, Serialize, OpenApiSchema)]
pub struct StoredFile {
    /// File name (its storage key).
    pub name: String,
    /// Size in bytes.
    pub size: usize,
}

/// Saves, reads, and deletes files.
pub struct FileService {
    storage: Arc<dyn Storage>,
    max_bytes: usize,
}

impl FileService {
    /// Registers the service, configured from the environment.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self::from_env())
    }

    /// Stores files under `UPLOAD_DIR` (default `./var/uploads`), up to
    /// `UPLOAD_MAX_BYTES` each.
    #[must_use]
    pub fn from_env() -> Self {
        let dir = std::env::var("UPLOAD_DIR").unwrap_or_else(|_| "./var/uploads".to_owned());
        let max_bytes = std::env::var("UPLOAD_MAX_BYTES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_MAX_BYTES);
        Self::new(LocalStorage::new(dir), max_bytes)
    }

    /// Creates a service over any storage backend.
    #[must_use]
    pub fn new(storage: impl Storage, max_bytes: usize) -> Self {
        Self {
            storage: Arc::new(storage),
            max_bytes,
        }
    }

    /// Saves a file, replacing any file with the same name.
    ///
    /// # Errors
    ///
    /// `413 FILE_TOO_LARGE`, `400 FILE_INVALID_NAME`, or `500` if storage fails.
    pub async fn save(&self, name: &str, bytes: Vec<u8>) -> Result<StoredFile, HttpError> {
        if bytes.len() > self.max_bytes {
            return Err(HttpError::new(
                ironic::HttpStatus::PAYLOAD_TOO_LARGE,
                "FILE_TOO_LARGE",
                format!("Files may be at most {} bytes", self.max_bytes),
            ));
        }
        let size = bytes.len();
        self.storage.put(name, bytes).await.map_err(to_http_error)?;
        Ok(StoredFile {
            name: name.to_owned(),
            size,
        })
    }

    /// Reads a file.
    ///
    /// # Errors
    ///
    /// `404 FILE_NOT_FOUND`, `400 FILE_INVALID_NAME`, or `500`.
    pub async fn read(&self, name: &str) -> Result<Vec<u8>, HttpError> {
        self.storage
            .get(name)
            .await
            .map_err(to_http_error)?
            .ok_or_else(not_found)
    }

    /// Deletes a file.
    ///
    /// # Errors
    ///
    /// `404 FILE_NOT_FOUND`, `400 FILE_INVALID_NAME`, or `500`.
    pub async fn delete(&self, name: &str) -> Result<(), HttpError> {
        if self.storage.delete(name).await.map_err(to_http_error)? {
            Ok(())
        } else {
            Err(not_found())
        }
    }

    /// Lists stored file names.
    ///
    /// # Errors
    ///
    /// Returns `500` if storage fails.
    pub async fn list(&self) -> Result<Vec<String>, HttpError> {
        self.storage.list("").await.map_err(to_http_error)
    }
}

fn not_found() -> HttpError {
    HttpError::not_found("FILE_NOT_FOUND", "File not found")
}

fn to_http_error(error: StorageError) -> HttpError {
    match error {
        StorageError::InvalidKey(message) => HttpError::bad_request("FILE_INVALID_NAME", message),
        other => HttpError::internal("FILE_STORAGE_ERROR", other.to_string()),
    }
}
