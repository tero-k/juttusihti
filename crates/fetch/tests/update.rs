//! The release lookup against a local scripted server: no real network.

use std::sync::{Arc, Mutex};

use juttusihti_fetch::update::{UpdateError, Version, latest_release};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serves one response to every request; returns the URL and the requests seen (lowercased).
async fn serve(status: u16, body: Vec<u8>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/repos/x/y/releases/latest", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let (log, body) = (log.clone(), body.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let len = sock.read(&mut buf).await.unwrap_or(0);
                log.lock().unwrap().push(String::from_utf8_lossy(&buf[..len]).to_lowercase());
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn reads_the_latest_release() {
    let body = br#"{"tag_name":"v0.9.0","name":"Juttusihti 0.9.0","draft":false,"prerelease":false}"#;
    let (url, seen) = serve(200, body.to_vec()).await;
    let r = latest_release(&url).await.unwrap();
    assert_eq!(r.version, Version::new(0, 9, 0));
    assert!(r.url.ends_with("/releases/tag/v0.9.0"), "{}", r.url);
    let reqs = seen.lock().unwrap().clone();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].starts_with("get /repos/x/y/releases/latest"));
    assert!(reqs[0].contains("user-agent: juttusihti/"), "{}", reqs[0]);
    assert!(reqs[0].contains("accept: application/vnd.github+json"), "{}", reqs[0]);
    assert!(!reqs[0].contains("authorization"), "sends no credentials");
}

#[tokio::test]
async fn reports_http_errors() {
    // No release published yet, or rate limited.
    for status in [404, 403] {
        let (url, _) = serve(status, br#"{"message":"Not Found"}"#.to_vec()).await;
        let err = latest_release(&url).await.unwrap_err();
        assert!(matches!(err, UpdateError::Status(s) if s.as_u16() == status), "{err}");
    }
}

#[tokio::test]
async fn refuses_oversized_and_malformed_responses() {
    let (url, _) = serve(200, vec![b' '; 600 * 1024]).await;
    assert!(matches!(latest_release(&url).await, Err(UpdateError::TooLarge(_))));
    let (url, _) = serve(200, b"<html>captive portal</html>".to_vec()).await;
    assert!(matches!(latest_release(&url).await, Err(UpdateError::Format(_))));
}

#[tokio::test]
async fn reports_connection_failures() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    drop(listener);
    assert!(matches!(latest_release(&url).await, Err(UpdateError::Http(_))));
}
