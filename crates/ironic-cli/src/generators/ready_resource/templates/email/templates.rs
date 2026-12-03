//! Email templates. Each returns a subject plus text and HTML bodies.

/// A rendered message.
#[derive(Clone, Debug)]
pub struct Rendered {
    /// Subject line.
    pub subject: String,
    /// Plain-text body.
    pub text: String,
    /// HTML body.
    pub html: String,
}

/// The welcome message for a new account.
#[must_use]
pub fn welcome(name: &str) -> Rendered {
    let name = name.trim();
    let html_name = escape_html(name);
    Rendered {
        subject: "Welcome aboard".to_owned(),
        text: format!("Hi {name},\n\nThanks for signing up. We're glad you're here.\n"),
        html: format!(
            "<!doctype html><html><body>\
             <p>Hi {html_name},</p>\
             <p>Thanks for signing up. We&#39;re glad you&#39;re here.</p>\
             </body></html>"
        ),
    }
}

/// Escapes text for HTML element content and attribute values.
#[must_use]
pub fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}
