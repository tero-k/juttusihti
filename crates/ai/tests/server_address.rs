use juttusihti_ai::server_address::check;

#[tokio::test]
async fn localhost_resolves_and_is_home() {
    assert!(check("http://localhost:11434").await.unwrap().home);
}
