---
title: File Storage
description: Store uploads and generated files behind one interface — local disk in development, your object store in production.
---

# File Storage

The `Storage` trait stores bytes by key, such as `avatars/42.png`. Use
`LocalStorage` to keep files on disk, `InMemoryStorage` in tests, and your own
implementation for S3 or another object store.

Enable in `Cargo.toml`:

```toml
ironic = { features = ["storage"] }
```

## Usage

```rust
use ironic::services::storage::{LocalStorage, Storage};

let storage = LocalStorage::new("./var/uploads");   // created on first write

storage.put("avatars/42.png", bytes).await?;
let file: Option<Vec<u8>> = storage.get("avatars/42.png").await?;
let exists: bool = storage.exists("avatars/42.png").await?;
let keys: Vec<String> = storage.list("avatars/").await?;   // sorted
let deleted: bool = storage.delete("avatars/42.png").await?;
```

In a controller, inject it like any provider:

```rust
#[controller("/avatars")]
#[derive(Injectable)]
struct AvatarsController {
    storage: Arc<LocalStorage>,
}

#[routes]
impl AvatarsController {
    #[put("/:user_id")]
    async fn upload(&self, #[param] user_id: u64, #[raw_body] bytes: Vec<u8>) -> Result<(), HttpError> {
        self.storage
            .put(&format!("avatars/{user_id}.png"), bytes)
            .await
            .map_err(|e| HttpError::bad_request("UPLOAD_FAILED", e.to_string()))
    }
}
```

## Keys are safe by construction

Keys are relative `/`-separated paths. These are rejected with
`IRONIC_STORAGE_INVALID_KEY`, so a key built from user input can never reach
outside the storage root:

- empty keys, keys over 1024 bytes, or a leading `/`
- `.` or `..` segments, or empty segments (`a//b`, trailing `/`)
- backslashes and control characters

Still prefer keys you generate (ids, UUIDs) over raw user file names.

## `LocalStorage` details

- Writes go to a temporary file in the same directory, which is then renamed
  into place, so readers never see a half-written file.
- Parent directories are created as needed.
- `list` walks the directory tree and skips temporary files.

## Your own backend

Implement the five methods of `Storage` over your object store's SDK:

```rust
use ironic::services::storage::{Storage, StorageError, StorageFuture, validate_key};

struct S3Storage { client: aws_sdk_s3::Client, bucket: String }

impl Storage for S3Storage {
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            validate_key(key)?;
            self.client.put_object().bucket(&self.bucket).key(key)
                .body(bytes.into()).send().await
                .map_err(|e| StorageError::Backend(e.to_string()))?;
            Ok(())
        })
    }
    // get, delete, exists, list …
}
```

Call `validate_key` in your implementation so every backend accepts the same keys.

For large uploads with multipart forms, see [Multipart](/docs/advanced/multipart)
and [S3 upload](/docs/advanced/s3-upload).
