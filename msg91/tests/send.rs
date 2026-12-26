//! The driver against a stand-in for MSG91: what it sends, and what it makes
//! of each answer.

use std::collections::BTreeMap;

use laterite_admin::axum::http::HeaderMap;
use laterite_admin::axum::routing::post;
use laterite_admin::axum::{Json, Router};
use laterite_core::parameters::Parameters;
use laterite_core::queue::{JobReg, Queue, Services};
use laterite_core::testing::connect_test;
use laterite_core::{Cache, Events};
use rainmill_semaphore::{DriverCx, Outgoing, Purpose, SendError, TextDriver};
use rainmill_semaphore_msg91::Msg91;
use serde_json::{json, Value};

async fn flow(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    let key = headers.get("authkey").and_then(|k| k.to_str().ok());
    if key != Some("k-1") {
        return Json(json!({ "type": "error", "message": "Authentication failure" }));
    }
    let to = body["recipients"][0]["mobiles"]
        .as_str()
        .unwrap_or_default();
    if to.ends_with("0000") {
        return Json(json!({ "type": "error", "message": "Invalid mobile number" }));
    }
    assert_eq!(body["template_id"], "t-1");
    assert_eq!(body["recipients"][0]["VAR1"], "482913");
    Json(json!({ "type": "success", "message": "req-77" }))
}

#[tokio::test]
async fn it_sends_and_tells_a_bad_number_from_a_bad_account() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        laterite_admin::axum::serve(listener, Router::new().route("/flow", post(flow)))
            .await
            .unwrap();
    });
    let driver = Msg91::at(format!("http://{address}/flow"));
    let (db, _guard) = connect_test(&[]).await;
    let queue = Queue::inline(
        Vec::<JobReg>::new(),
        Services {
            db: db.clone(),
            events: Events::new(db.clone()),
            cache: Cache::local(),
            parameters: Parameters::new(db.clone()),
        },
    );
    let values = ["482913".to_string()];
    let message = |to: &'static str| {
        Outgoing::new(
            to,
            "482913 is your code.",
            "rainmill.semaphore.code",
            &values,
        )
        .reference("t-1")
        .purpose(Purpose::Code)
    };
    let settings = |key: &str| BTreeMap::from([("auth_key".to_string(), key.to_string())]);

    let good = settings("k-1");
    let cx = DriverCx::new(&db, &good, &queue);
    let sent = driver.send(&cx, &message("+919812345678")).await.unwrap();
    assert_eq!(sent.provider_id.as_deref(), Some("req-77"));
    assert!(matches!(
        driver.send(&cx, &message("+919800000000")).await,
        Err(SendError::Recipient(_))
    ));

    let wrong = settings("nope");
    let cx = DriverCx::new(&db, &wrong, &queue);
    assert!(matches!(
        driver.send(&cx, &message("+919812345678")).await,
        Err(SendError::Unavailable(why)) if why.contains("Authentication")
    ));

    let none = BTreeMap::new();
    let cx = DriverCx::new(&db, &none, &queue);
    assert!(matches!(
        driver.send(&cx, &message("+919812345678")).await,
        Err(SendError::NotConfigured)
    ));
}
