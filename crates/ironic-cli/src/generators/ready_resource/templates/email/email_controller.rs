//! Template previews. There is deliberately no "send any email" route: an
//! open endpoint like that turns your server into a spam relay. Send mail
//! from your own services with [`super::EmailService`].

use ironic::prelude::*;
use ironic::{HeaderValue, HttpStatus, Response};
use serde::{Deserialize, Serialize};

use super::templates;

/// Query for template previews.
#[derive(Debug, Default, Deserialize, Serialize, OpenApiSchema)]
pub struct PreviewQuery {
    /// Name to render.
    pub name: Option<String>,
}

/// `/email` routes.
#[controller("/email")]
#[derive(Injectable)]
pub struct EmailController;

#[routes]
impl EmailController {
    /// Renders the welcome email as HTML.
    #[get("/preview/welcome")]
    async fn preview_welcome(&self, #[query] query: PreviewQuery) -> Result<Response, HttpError> {
        let rendered = templates::welcome(query.name.as_deref().unwrap_or("there"));
        let mut response = Response::bytes(HttpStatus::OK, rendered.html);
        response.headers_mut().insert(
            "content-type",
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        Ok(response)
    }
}
