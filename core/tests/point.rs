//! A driver plugged in through the extension point by a module that is not
//! built against this plugin.

use std::sync::Arc;

use laterite_admin::routes::RouteCtx;
use laterite_core::extension::{Extension, ExtensionCx, ExtensionError, ExtensionReg, Signal};
use laterite_core::serde_json::{json, Value};
use laterite_core::strata::async_trait;
use laterite_core::testing::connect_test;
use laterite_core::{Events, Module, ModuleId, Registry, Text};
use rainmill_semaphore::{
    messages_to, register, save_template, Config, Purpose, Reports, Semaphore, SemaphoreModule,
    SendFailure, POINT,
};

struct Chat;

#[async_trait]
impl Extension for Chat {
    async fn call(
        &self,
        _cx: &ExtensionCx<'_>,
        action: &str,
        input: Value,
    ) -> Result<Value, ExtensionError> {
        if action != "send" {
            return Err(ExtensionError::Unsupported);
        }
        if input["to"].as_str().is_some_and(|to| to.ends_with("0000")) {
            return Err(ExtensionError::refused("recipient", "Not on Acme Chat."));
        }
        assert_eq!(input["reference"], "order_shipped");
        assert_eq!(input["values"][0], "A-1041");
        assert_eq!(input["purpose"], "transactional");
        Ok(json!({ "provider_id": "chat-7" }))
    }
}

#[tokio::test]
async fn a_plugged_in_driver_sends_and_reports() {
    let mut migrations = laterite_admin::builtin_migrations();
    migrations.push(SemaphoreModule.migrations());
    let (db, _guard) = connect_test(&migrations).await;
    let mut registry = Registry::new();
    registry.set_owner(ModuleId::new("acme.chat"));
    registry.add(ExtensionReg::new(
        POINT,
        "acme.chat",
        Text::dynamic("Acme Chat"),
        Arc::new(Chat),
    ));
    registry.set_owner(ModuleId::new("rainmill.semaphore"));
    SemaphoreModule.register(&mut registry);
    let events = Events::builder(db.clone())
        .listen::<Signal>(Reports)
        .build()
        .unwrap();
    let ctx = RouteCtx::builder(db.clone())
        .contributions(Arc::new(registry))
        .build();
    let semaphore = Semaphore::with_config(&ctx, Config::default());
    save_template(
        &db,
        "acme.shipped",
        "Order shipped",
        "Order {{1}} shipped.",
        "en",
        Purpose::Transactional,
    )
    .await
    .unwrap();
    register(
        &db,
        "acme.shipped",
        "acme.chat",
        "order_shipped",
        None,
        "approved",
    )
    .await
    .unwrap();

    let sent = semaphore
        .send("acme.shipped", "+919812345678", &["A-1041".to_string()])
        .await
        .unwrap();
    assert_eq!(
        (sent.driver.as_str(), sent.provider_id.as_deref()),
        ("acme.chat", Some("chat-7"))
    );

    // Its refusal code says the number is the trouble.
    let refused = semaphore
        .send("acme.shipped", "+919800000000", &["A-1041".to_string()])
        .await;
    assert!(matches!(refused, Err(SendFailure::Recipient(_))));

    // Its later word reaches the log.
    events
        .emit(&Signal::new(
            POINT,
            "acme.chat",
            "failed",
            json!({ "provider_id": "chat-7", "reason": "expired" }),
        ))
        .await;
    let log = messages_to(&db, "+919812345678").await.unwrap();
    assert_eq!(log[0].status, "failed");
    assert_eq!(log[0].error.as_deref(), Some("expired"));
}
