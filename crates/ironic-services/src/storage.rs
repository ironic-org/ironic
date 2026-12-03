//! File storage behind a swappable backend.
//!
//! Application code depends on `Arc<dyn Storage>` and addresses files by key,
//! such as `avatars/42.png`. [`LocalStorage`] keeps files under a directory;
//! [`InMemoryStorage`] is for tests. Implement [`Storage`] for S3 or another
//! object store.
//!
//! Keys are `/`-separated relative paths. Empty segments, `.`, `..`, leading
//! `/`, backslashes, and control characters are rejected, so a key can never
//! reach outside the storage root.

use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use tokio::sync::RwLock;

/// A boxed asynchronous storage operation.
pub type StorageFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StorageError>> + Send + 'a>>;

/// A storage failure.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StorageError {
    /// The key is not a safe relative path.
    #[error("IRONIC_STORAGE_INVALID_KEY: {0}")]
    InvalidKey(String),
    /// The backend failed.
    #[error("IRONIC_STORAGE_BACKEND: {0}")]
    Backend(String),
}

impl From<std::io::Error> for StorageError {
    fn from(error: std::io::Error) -> Self {
        Self::Backend(error.to_string())
    }
}

const TEMP_MARKER: &str = ".ironic-tmp-";

/// Checks that `key` is a safe relative storage key.
///
/// # Errors
///
/// Returns [`StorageError::InvalidKey`] describing the first problem found.
pub fn validate_key(key: &str) -> Result<(), StorageError> {
    let invalid = |reason: &str| Err(StorageError::InvalidKey(format!("`{key}`: {reason}")));
    if key.is_empty() || key.len() > 1024 {
        return invalid("must be 1-1024 bytes");
    }
    if key.starts_with('/') {
        return invalid("must be relative");
    }
    if key.contains('\\') || key.chars().any(char::is_control) {
        return invalid("must not contain backslashes or control characters");
    }
    for segment in key.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return invalid("must not contain empty, `.`, or `..` segments");
        }
        if segment.contains(TEMP_MARKER) {
            return invalid("uses a reserved name");
        }
    }
    Ok(())
}

fn validate_prefix(prefix: &str) -> Result<(), StorageError> {
    if prefix.is_empty() {
        return Ok(());
    }
    validate_key(prefix.trim_end_matches('/'))
}

/// Stores and retrieves bytes by key.
pub trait Storage: Send + Sync + 'static {
    /// Writes `bytes` to `key`, replacing any existing file.
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> StorageFuture<'a, ()>;
    /// Reads `key`, or returns `None` if it does not exist.
    fn get<'a>(&'a self, key: &'a str) -> StorageFuture<'a, Option<Vec<u8>>>;
    /// Deletes `key` and returns whether it existed.
    fn delete<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool>;
    /// Returns whether `key` exists.
    fn exists<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool>;
    /// Returns every key that starts with `prefix`, sorted. An empty prefix lists everything.
    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<String>>;
}

impl<T: Storage + ?Sized> Storage for Arc<T> {
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> StorageFuture<'a, ()> {
        (**self).put(key, bytes)
    }
    fn get<'a>(&'a self, key: &'a str) -> StorageFuture<'a, Option<Vec<u8>>> {
        (**self).get(key)
    }
    fn delete<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool> {
        (**self).delete(key)
    }
    fn exists<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool> {
        (**self).exists(key)
    }
    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<String>> {
        (**self).list(prefix)
    }
}

/// A process-local storage backend for tests.
#[derive(Clone, Debug, Default)]
pub struct InMemoryStorage {
    files: Arc<RwLock<BTreeMap<String, Vec<u8>>>>,
}

impl Storage for InMemoryStorage {
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            validate_key(key)?;
            self.files.write().await.insert(key.to_owned(), bytes);
            Ok(())
        })
    }

    fn get<'a>(&'a self, key: &'a str) -> StorageFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            validate_key(key)?;
            Ok(self.files.read().await.get(key).cloned())
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            validate_key(key)?;
            Ok(self.files.write().await.remove(key).is_some())
        })
    }

    fn exists<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            validate_key(key)?;
            Ok(self.files.read().await.contains_key(key))
        })
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_prefix(prefix)?;
            Ok(self
                .files
                .read()
                .await
                .keys()
                .filter(|key| key.starts_with(prefix))
                .cloned()
                .collect())
        })
    }
}

/// Stores files under a root directory on the local file system.
///
/// Writes go to a temporary file that is then renamed into place, so readers
/// never see a half-written file. Directories are created as needed.
#[derive(Clone, Debug)]
pub struct LocalStorage {
    root: PathBuf,
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

impl LocalStorage {
    /// Uses `root` as the storage directory. It is created on first write.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, key: &str) -> Result<PathBuf, StorageError> {
        validate_key(key)?;
        Ok(key
            .split('/')
            .fold(self.root.clone(), |path, segment| path.join(segment)))
    }
}

fn not_found_as<T>(result: std::io::Result<T>, missing: T) -> Result<T, StorageError> {
    match result {
        Ok(value) => Ok(value),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(missing),
        Err(error) => Err(error.into()),
    }
}

async fn collect_files(root: &Path) -> Result<Vec<String>, StorageError> {
    let mut keys = Vec::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((directory, key_prefix)) = pending.pop() {
        let mut entries = match tokio::fs::read_dir(&directory).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        while let Some(entry) = entries.next_entry().await? {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.contains(TEMP_MARKER) {
                continue;
            }
            let key = format!("{key_prefix}{name}");
            let file_type = entry.file_type().await?;
            if file_type.is_dir() {
                pending.push((entry.path(), format!("{key}/")));
            } else if file_type.is_file() {
                keys.push(key);
            }
        }
    }
    keys.sort();
    Ok(keys)
}

impl Storage for LocalStorage {
    fn put<'a>(&'a self, key: &'a str, bytes: Vec<u8>) -> StorageFuture<'a, ()> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            let parent = path
                .parent()
                .ok_or_else(|| StorageError::InvalidKey(key.to_owned()))?;
            tokio::fs::create_dir_all(parent).await?;
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| StorageError::InvalidKey(key.to_owned()))?;
            let temp = parent.join(format!(
                ".{file_name}{TEMP_MARKER}{}-{}",
                std::process::id(),
                TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            if let Err(error) = tokio::fs::write(&temp, bytes).await {
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(error.into());
            }
            if let Err(error) = tokio::fs::rename(&temp, &path).await {
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(error.into());
            }
            Ok(())
        })
    }

    fn get<'a>(&'a self, key: &'a str) -> StorageFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            not_found_as(tokio::fs::read(path).await.map(Some), None)
        })
    }

    fn delete<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            not_found_as(tokio::fs::remove_file(path).await.map(|()| true), false)
        })
    }

    fn exists<'a>(&'a self, key: &'a str) -> StorageFuture<'a, bool> {
        Box::pin(async move {
            let path = self.path_for(key)?;
            not_found_as(
                tokio::fs::metadata(path).await.map(|meta| meta.is_file()),
                false,
            )
        })
    }

    fn list<'a>(&'a self, prefix: &'a str) -> StorageFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_prefix(prefix)?;
            let mut keys = collect_files(&self.root).await?;
            keys.retain(|key| key.starts_with(prefix));
            Ok(keys)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_keys_are_rejected() {
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "a/./b",
            "a\\b",
            "a\nb",
            "a/",
            "x.ironic-tmp-1",
        ] {
            assert!(validate_key(bad).is_err(), "{bad:?} should be rejected");
        }
        for good in ["a", "a/b.png", "avatars/2026/12/42.webp", "..hidden-ok"] {
            assert!(validate_key(good).is_ok(), "{good:?} should be accepted");
        }
    }

    async fn exercise(storage: &dyn Storage) {
        storage.put("docs/a.txt", b"one".to_vec()).await.unwrap();
        storage.put("docs/b/c.txt", b"two".to_vec()).await.unwrap();
        storage.put("other.txt", b"three".to_vec()).await.unwrap();
        storage.put("docs/a.txt", b"one-v2".to_vec()).await.unwrap();

        assert_eq!(storage.get("docs/a.txt").await.unwrap().unwrap(), b"one-v2");
        assert!(storage.get("missing.txt").await.unwrap().is_none());
        assert!(storage.exists("docs/b/c.txt").await.unwrap());
        assert!(!storage.exists("docs/b").await.unwrap());
        assert_eq!(
            storage.list("docs/").await.unwrap(),
            vec!["docs/a.txt".to_owned(), "docs/b/c.txt".to_owned()]
        );
        assert_eq!(storage.list("").await.unwrap().len(), 3);
        assert!(storage.delete("docs/a.txt").await.unwrap());
        assert!(!storage.delete("docs/a.txt").await.unwrap());
        assert!(storage.put("../escape", Vec::new()).await.is_err());
    }

    #[tokio::test]
    async fn in_memory_storage_behaves_like_a_file_store() {
        exercise(&InMemoryStorage::default()).await;
    }

    #[tokio::test]
    async fn local_storage_behaves_like_a_file_store() {
        let directory = tempfile::tempdir().unwrap();
        let storage = LocalStorage::new(directory.path().join("files"));
        exercise(&storage).await;
        assert!(
            storage
                .list("")
                .await
                .unwrap()
                .iter()
                .all(|key| !key.contains(TEMP_MARKER))
        );
    }
}
