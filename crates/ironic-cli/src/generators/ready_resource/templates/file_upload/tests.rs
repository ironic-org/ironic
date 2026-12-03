//! End-to-end tests for file uploads.

use ironic::TestApplication;
use ironic::services::storage::{InMemoryStorage, LocalStorage};

use super::{FileService, FileUploadModule, file_service::StoredFile};

async fn app(service: FileService) -> TestApplication {
    TestApplication::builder::<FileUploadModule>()
        .override_value(service)
        .build()
        .await
        .expect("test application must initialise")
}

#[ironic::test]
async fn upload_download_list_and_delete() {
    let app = app(FileService::new(InMemoryStorage::default(), 1024)).await;

    let uploaded = app.put("/files/report.txt").body("hello").send().await;
    uploaded.assert_status(200);
    let stored: StoredFile = uploaded.json().unwrap();
    assert_eq!((stored.name.as_str(), stored.size), ("report.txt", 5));

    let download = app.get("/files/report.txt").send().await;
    download.assert_status(200);
    download.assert_header("content-disposition", "attachment");
    assert_eq!(download.body(), b"hello");

    app.get("/files").send().await.assert_json(&["report.txt"]);

    app.delete("/files/report.txt")
        .send()
        .await
        .assert_status(204);
    app.get("/files/report.txt")
        .send()
        .await
        .assert_error("FILE_NOT_FOUND");
    app.delete("/files/report.txt")
        .send()
        .await
        .assert_error("FILE_NOT_FOUND");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn rejects_oversized_files_and_unsafe_names() {
    let app = app(FileService::new(InMemoryStorage::default(), 4)).await;
    let response = app.put("/files/big.bin").body("12345").send().await;
    response.assert_status(413);
    response.assert_error("FILE_TOO_LARGE");
    app.put("/files/..")
        .body("x")
        .send()
        .await
        .assert_error("FILE_INVALID_NAME");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn stores_files_on_disk() {
    let dir = std::env::temp_dir().join(format!("uploads-test-{}", std::process::id()));
    let app = app(FileService::new(LocalStorage::new(&dir), 1024)).await;
    app.put("/files/a.txt")
        .body("on disk")
        .send()
        .await
        .assert_status(200);
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"on disk");
    app.shutdown().await.unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
