//! Wikidata lookups against a local server; no real service is contacted.

use std::sync::{Arc, Mutex};

use juttusihti_ai::places::Wikidata;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serves `replies` in order (the last one repeats) and records each request head.
async fn serve(replies: Vec<(u16, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match sock.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let idx = {
                let mut l = log.lock().unwrap();
                l.push(String::from_utf8_lossy(&buf).to_string());
                l.len() - 1
            };
            let (status, body) = replies[idx.min(replies.len() - 1)];
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    (base, seen)
}

#[tokio::test]
async fn search_sends_one_polite_request() {
    let (base, seen) = serve(vec![(200, r#"{"search":[{"id":"Q485"},{"id":"Q7"}]}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    assert_eq!(w.search("Oulu", "fi").await.unwrap(), vec!["Q485".to_string(), "Q7".to_string()]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let head = seen[0].to_ascii_lowercase();
    let request_line = head.lines().next().unwrap();
    for part in
        ["action=wbsearchentities", "search=oulu", "language=fi", "type=item", "limit=10", "format=json", "maxlag=5"]
    {
        assert!(request_line.contains(part), "{part} missing in {request_line}");
    }
    let ua = format!("user-agent: juttusihti/{} (https://github.com/tero-k/juttusihti)", env!("CARGO_PKG_VERSION"));
    assert!(head.contains(&ua), "{head}");
    assert!(head.contains("accept-encoding: gzip"), "{head}");
}

const ENTITIES: &str = r#"{"entities":{
 "Q1":{"labels":{"fi":{"language":"fi","value":"Oulu"},"en":{"language":"en","value":"Oulu EN"}},
  "claims":{
   "P625":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"latitude":65.01,"longitude":25.47}}}}],
   "P17":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q33"}}}}],
   "P31":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q515"}}}},{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q486972"}}}}],
   "P1082":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"amount":"+200000"}}}},
            {"rank":"preferred","mainsnak":{"datavalue":{"value":{"amount":"+210000"}}}},
            {"rank":"deprecated","mainsnak":{"datavalue":{"value":{"amount":"+999999"}}}}]}},
 "Q2":{"labels":{"en":{"language":"en","value":"Only English"}},"claims":{}}}}"#;

#[tokio::test]
async fn candidates_batch_ids_and_parse_claims() {
    let (base, seen) = serve(vec![(200, ENTITIES)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    let c = w.candidates(&["Q1".into(), "Q2".into()], "fi").await.unwrap();
    {
        let seen = seen.lock().unwrap();
        let line = seen[0].lines().next().unwrap();
        assert!(line.contains("ids=Q1%7CQ2") || line.contains("ids=Q1|Q2"), "{line}");
        assert!(line.contains("props=claims%7Clabels") || line.contains("props=claims|labels"), "{line}");
        assert!(line.contains("languages=fi%7Cen") || line.contains("languages=fi|en"), "{line}");
        assert!(line.contains("action=wbgetentities") && line.contains("maxlag=5"), "{line}");
    }
    assert_eq!(c.len(), 2);
    assert_eq!(c[0].qid, "Q1");
    assert_eq!(c[0].label.as_deref(), Some("Oulu"));
    assert_eq!(c[0].coordinates, Some((65.01, 25.47)));
    assert_eq!(c[0].countries, vec!["Q33".to_string()]);
    assert_eq!(c[0].types, vec!["Q515".to_string(), "Q486972".to_string()]);
    assert_eq!(c[0].population, Some(210_000.0));
    assert_eq!(c[1].label.as_deref(), Some("Only English"));
    assert_eq!(c[1].coordinates, None);
    assert_eq!(c[1].population, None);
}

#[tokio::test]
async fn no_ids_means_no_request() {
    let (base, seen) = serve(vec![(200, "{}")]).await;
    let w = Wikidata::with_base(&base).unwrap();
    assert!(w.candidates(&[], "fi").await.unwrap().is_empty());
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn backs_off_on_maxlag_and_ratelimited_then_gives_up() {
    let (base, seen) = serve(vec![
        (200, r#"{"error":{"code":"maxlag"}}"#),
        (200, r#"{"error":{"code":"ratelimited"}}"#),
        (503, ""),
        (200, r#"{"search":[{"id":"Q1"}]}"#),
    ])
    .await;
    let w = Wikidata::with_base(&base).unwrap();
    assert_eq!(w.search("x", "en").await.unwrap(), vec!["Q1".to_string()]);
    assert_eq!(seen.lock().unwrap().len(), 4);

    let (base, seen) = serve(vec![(200, r#"{"error":{"code":"maxlag"}}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    let err = w.search("x", "en").await.unwrap_err();
    assert_eq!(seen.lock().unwrap().len(), 4, "{err}");
    assert!(!err.contains("127.0.0.1"), "{err}");
}

#[tokio::test]
async fn other_errors_are_not_retried_and_hide_the_address() {
    let (base, seen) = serve(vec![(200, r#"{"error":{"code":"badvalue"}}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    let err = w.search("x", "en").await.unwrap_err();
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(!err.contains("127.0.0.1"), "{err}");
    let dead = Wikidata::with_base("http://127.0.0.1:1").unwrap();
    assert!(!dead.search("x", "en").await.unwrap_err().contains("127.0.0.1"));
}

#[tokio::test]
async fn english_searches_ask_for_english_labels_once() {
    let (base, seen) = serve(vec![(200, r#"{"entities":{}}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    w.candidates(&["Q1".into()], "en").await.unwrap();
    let seen = seen.lock().unwrap();
    let line = seen[0].lines().next().unwrap();
    assert!(line.contains("languages=en&") || line.contains("languages=en "), "{line}");
}
