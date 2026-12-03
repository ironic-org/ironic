//! HTTP routes for files.

use std::sync::Arc;

use ironic::prelude::*;
use ironic::{HeaderValue, HttpStatus, Response};

use super::file_service::{FileService, StoredFile};

/// `/files` routes.
#[controller("/files")]
#[derive(Injectable)]
pub struct FileController {
    files: Arc<FileService>,
}

#[routes]
impl FileController {
    /// Lists stored file names.
    #[get]
    async fn list(&self) -> Result<Json<Vec<String>>, HttpError> {
        self.files.list().await.map(Json)
    }

    /// Uploads the request body as `name`.
    #[put("/:name")]
    async fn upload(
        &self,
        #[param] name: String,
        #[raw_body] bytes: Vec<u8>,
    ) -> Result<Json<StoredFile>, HttpError> {
        self.files.save(&name, bytes).await.map(Json)
    }

    /// Downloads a file.
    #[get("/:name")]
    async fn download(&self, #[param] name: String) -> Result<Response, HttpError> {
        let bytes = self.files.read(&name).await?;
        let mut response = Response::bytes(HttpStatus::OK, bytes);
        let headers = response.headers_mut();
        headers.insert(
            "content-type",
            HeaderValue::from_static("application/octet-stream"),
        );
        // Never let a browser render uploads inline (stored XSS).
        headers.insert(
            "content-disposition",
            HeaderValue::from_static("attachment"),
        );
        headers.insert(
            "x-content-type-options",
            HeaderValue::from_static("nosniff"),
        );
        Ok(response)
    }

    /// Deletes a file.
    #[delete("/:name")]
    async fn remove(&self, #[param] name: String) -> Result<Response, HttpError> {
        self.files.delete(&name).await?;
        Ok(Response::empty(HttpStatus::NO_CONTENT))
    }
}
