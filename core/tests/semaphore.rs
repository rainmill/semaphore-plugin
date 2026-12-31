//! Sending by template through a chain of drivers, and phone codes from the
//! first send to the code typed back. Imports only the public API.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use laterite_admin::routes::RouteCtx;
use laterite_core::strata::async_trait;
use laterite_core::testing::{connect_test, TestGuard};
use laterite_core::{t, Db, Module, ModuleId, Registry, Text};
use rainmill_semaphore::template_by_id;
use rainmill_semaphore::{
    driver, messages_to, register, save_template, CodeError, Config, DriverCx, Outgoing, Purpose,
    Semaphore, SemaphoreModule, SendError, SendFailure, Sent, TextDriver, CODE_TEMPLATE,
};

/// A chat provider: sends only templates registered with it, cannot reach a
/// number ending 0000, and can be switched off.
struct Chat {
    down: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl TextDriver for Chat {
    fn code(&self) -> &str {
        "acme.chat"
    }
    fn label(&self) -> Text {
        t!("Acme Chat")
    }
    fn reports_delivery(&self) -> bool {
        true
    }
    async fn send(&self, _cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(SendError::Unavailable("the bill is unpaid".to_string()));
        }
        if message.to.ends_with("0000") {
            return Err(SendError::Recipient("not on Acme Chat".to_string()));
        }
        self.seen.lock().unwrap().push(format!(
            "chat {} {} {}",
            message.reference.unwrap_or("-"),
            message.to,
            message.values.join(",")
        ));
        Ok(Sent::with_id("chat-1"))
    }
}

/// A text provider that takes anything.
struct Texts {
    seen: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl TextDriver for Texts {
    fn code(&self) -> &str {
        "acme.texts"
    }
    fn label(&self) -> Text {
        t!("Acme Texts")
    }
    async fn send(&self, _cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError> {
        self.seen.lock().unwrap().push(format!(
            "texts {} {} {}",
            message.sender.unwrap_or("-"),
            message.to,
            message.body
        ));
        Ok(Sent::default())
    }
}

struct World {
    db: Db,
    semaphore: Semaphore,
    down: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<String>>>,
    _guard: TestGuard,
}

async fn world(config: Config) -> World {
    let mut migrations = laterite_admin::builtin_migrations();
    migrations.push(SemaphoreModule.migrations());
    let (db, guard) = connect_test(&migrations).await;
    let down = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new();
    registry.set_owner(ModuleId::new("acme.app"));
    driver(
        &mut registry,
        Arc::new(Chat {
            down: down.clone(),
            seen: seen.clone(),
        }),
    );
    driver(&mut registry, Arc::new(Texts { seen: seen.clone() }));
    let ctx = RouteCtx::builder(db.clone())
        .contributions(Arc::new(registry))
        .build();
    save_template(
        &db,
        "acme.shipped",
        "Order shipped",
        "Your order {{1}} is on its way.",
        "en",
        Purpose::Transactional,
    )
    .await
    .unwrap();
    World {
        semaphore: Semaphore::with_config(&ctx, config),
        db,
        down,
        seen,
        _guard: guard,
    }
}

const ADA: &str = "+919812345678";

#[tokio::test]
async fn a_message_goes_through_the_first_driver_that_takes_it() {
    let w = world(Config::default()).await;
    let values = ["A-1041".to_string()];

    // Registered with nobody, nobody may send it.
    let unsent = w.semaphore.send("acme.shipped", ADA, &values).await;
    assert!(matches!(unsent, Err(SendFailure::Exhausted(tried)) if tried.is_empty()));
    register(
        &w.db,
        "acme.shipped",
        "acme.chat",
        "order_shipped",
        None,
        "approved",
    )
    .await
    .unwrap();
    register(
        &w.db,
        "acme.shipped",
        "acme.texts",
        "1107160000000012345",
        Some("ACMEIN"),
        "approved",
    )
    .await
    .unwrap();

    // The first of the chain takes it, with its own name for the template.
    let sent = w
        .semaphore
        .send("acme.shipped", "+91 98123-45678", &values)
        .await
        .unwrap();
    assert_eq!(sent.driver, "acme.chat");
    assert_eq!(sent.provider_id.as_deref(), Some("chat-1"));
    assert_eq!(
        w.seen.lock().unwrap()[0],
        format!("chat order_shipped {ADA} A-1041")
    );

    // Its provider in trouble, the next one takes it and the log says both.
    w.down.store(true, Ordering::SeqCst);
    let sent = w
        .semaphore
        .send("acme.shipped", ADA, &values)
        .await
        .unwrap();
    assert_eq!(sent.driver, "acme.texts");
    assert_eq!(
        w.seen.lock().unwrap()[1],
        format!("texts ACMEIN {ADA} Your order A-1041 is on its way.")
    );
    let log = messages_to(&w.db, ADA).await.unwrap();
    assert_eq!(log[0].driver, "acme.texts");
    assert_eq!(log[0].status, "sent");
    assert_eq!(
        (log[1].driver.as_str(), log[1].status.as_str()),
        ("acme.chat", "failed")
    );
    assert!(log[1].error.as_deref().unwrap().contains("unpaid"));

    // A number one channel cannot reach is reached by the other.
    w.down.store(false, Ordering::SeqCst);
    let sent = w
        .semaphore
        .send("acme.shipped", "+919800000000", &values)
        .await
        .unwrap();
    assert_eq!(sent.driver, "acme.texts");

    assert!(matches!(
        w.semaphore.send("acme.shipped", "98123", &values).await,
        Err(SendFailure::BadNumber(_))
    ));
    assert!(matches!(
        w.semaphore.send("acme.nothing", ADA, &values).await,
        Err(SendFailure::UnknownTemplate(_))
    ));
}

#[tokio::test]
async fn the_configured_chain_decides_the_order() {
    let config = Config {
        chain: vec!["acme.texts".to_string(), "acme.chat".to_string()],
        ..Config::default()
    };
    let w = world(config).await;
    for (driver, reference) in [("acme.chat", "order_shipped"), ("acme.texts", "1107")] {
        register(&w.db, "acme.shipped", driver, reference, None, "approved")
            .await
            .unwrap();
    }
    let sent = w
        .semaphore
        .send("acme.shipped", ADA, &["A-1".to_string()])
        .await
        .unwrap();
    assert_eq!(sent.driver, "acme.texts");
}

#[tokio::test]
async fn a_template_is_tried_through_one_named_provider() {
    let w = world(Config::default()).await;
    for (driver, reference) in [("acme.chat", "order_shipped"), ("acme.texts", "1107")] {
        register(&w.db, "acme.shipped", driver, reference, None, "approved")
            .await
            .unwrap();
    }
    let id = rainmill_semaphore::template(&w.db, "acme.shipped")
        .await
        .unwrap()
        .unwrap()
        .id;
    let template = template_by_id(&w.db, id).await.unwrap().unwrap();
    let values = ["A-7".to_string()];

    // The second of the chain, by name, though the first would take it.
    let sent = w
        .semaphore
        .send_template(&template, ADA, &values, Some("acme.texts"))
        .await
        .unwrap();
    assert_eq!(sent.driver, "acme.texts");

    // That provider down, nothing else is tried.
    w.down.store(true, Ordering::SeqCst);
    let failed = w
        .semaphore
        .send_template(&template, ADA, &values, Some("acme.chat"))
        .await;
    assert!(matches!(failed, Err(SendFailure::Exhausted(tried)) if tried.len() == 1));

    // Named by nobody, the chain decides.
    let sent = w
        .semaphore
        .send_template(&template, ADA, &values, None)
        .await
        .unwrap();
    assert_eq!(sent.driver, "acme.texts");
}

/// The code a driver was last asked to send.
fn last_code(seen: &Mutex<Vec<String>>) -> String {
    let line = seen.lock().unwrap().last().unwrap().clone();
    line.split(' ')
        .nth(3)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn a_code_is_sent_typed_back_and_used_once() {
    let w = world(Config::default()).await;
    SemaphoreModule
        .boot(&laterite_core::module::BootCx {
            db: &w.db,
            registry: &Registry::new(),
        })
        .await
        .unwrap();
    register(
        &w.db,
        CODE_TEMPLATE,
        "acme.chat",
        "login_code",
        None,
        "approved",
    )
    .await
    .unwrap();
    register(
        &w.db,
        CODE_TEMPLATE,
        "acme.texts",
        "1107",
        Some("ACMEIN"),
        "approved",
    )
    .await
    .unwrap();

    let started = w.semaphore.start_code(ADA, "sign_in").await.unwrap();
    assert_eq!(started.driver, "acme.chat");
    assert_eq!(started.hint, "+91 •••••• 5678");
    assert_eq!((started.expires_in, started.resend_in), (600, 30));
    let code = last_code(&w.seen);
    assert_eq!(code.len(), 6);

    // A wrong code leaves four tries, and asking again so soon is refused.
    let wrong = if code == "111111" { "222222" } else { "111111" };
    assert!(matches!(
        w.semaphore.check_code(&started.token, wrong).await,
        Err(CodeError::Wrong(4))
    ));
    assert!(matches!(
        w.semaphore.resend_code(&started.token).await,
        Err(CodeError::TooSoon(left)) if left > 0 && left <= 30
    ));

    // The right code proves the number, once.
    assert_eq!(
        w.semaphore.check_code(&started.token, &code).await.unwrap(),
        ADA
    );
    assert!(matches!(
        w.semaphore.check_code(&started.token, &code).await,
        Err(CodeError::Expired)
    ));
    assert!(matches!(
        w.semaphore.check_code("no-such-token", &code).await,
        Err(CodeError::Expired)
    ));
    assert!(matches!(
        w.semaphore.start_code("12345", "sign_in").await,
        Err(CodeError::BadNumber)
    ));
}

#[tokio::test]
async fn too_many_wrong_codes_spend_a_challenge_and_a_number_is_sent_only_so_many() {
    let w = world(Config {
        sandbox: true,
        ..Config::default()
    })
    .await;
    SemaphoreModule
        .boot(&laterite_core::module::BootCx {
            db: &w.db,
            registry: &Registry::new(),
        })
        .await
        .unwrap();

    // In the sandbox nothing leaves, and the code is the fixed one.
    let started = w.semaphore.start_code(ADA, "sign_in").await.unwrap();
    assert_eq!(started.driver, "log");
    assert!(w.seen.lock().unwrap().is_empty());
    for left in (1..=4).rev() {
        assert!(matches!(
            w.semaphore.check_code(&started.token, "999999").await,
            Err(CodeError::Wrong(n)) if n == left
        ));
    }
    assert!(matches!(
        w.semaphore.check_code(&started.token, "999999").await,
        Err(CodeError::Spent)
    ));
    // Spent, the right code no longer opens it.
    assert!(matches!(
        w.semaphore.check_code(&started.token, "000000").await,
        Err(CodeError::Spent)
    ));

    // A fresh one works, and the fifth an hour is the last.
    let fresh = w.semaphore.start_code(ADA, "sign_in").await.unwrap();
    assert_eq!(
        w.semaphore
            .check_code(&fresh.token, "000000")
            .await
            .unwrap(),
        ADA
    );
    for _ in 0..3 {
        w.semaphore.start_code(ADA, "sign_in").await.unwrap();
    }
    assert!(matches!(
        w.semaphore.start_code(ADA, "sign_in").await,
        Err(CodeError::TooSoon(_))
    ));
}

#[tokio::test]
async fn codes_go_only_to_allowed_countries_and_an_address_asks_for_only_so_many() {
    let w = world(Config {
        sandbox: true,
        calling_codes: vec!["91".to_string()],
        ..Config::default()
    })
    .await;
    SemaphoreModule
        .boot(&laterite_core::module::BootCx {
            db: &w.db,
            registry: &Registry::new(),
        })
        .await
        .unwrap();

    // A number outside the allowed countries is refused before anything is sent.
    assert!(matches!(
        w.semaphore.start_code("+14155550123", "sign_in").await,
        Err(CodeError::NotAllowed)
    ));
    assert!(messages_to(&w.db, "+14155550123").await.unwrap().is_empty());

    // One address, ten different numbers: the eleventh is turned away.
    for n in 0..rainmill_semaphore::MAX_FROM_ADDRESS {
        let number = format!("+9198000000{n:02}");
        w.semaphore
            .start_code_from(&number, "sign_in", Some("203.0.113.7"))
            .await
            .unwrap();
    }
    assert!(matches!(
        w.semaphore
            .start_code_from("+919800000099", "sign_in", Some("203.0.113.7"))
            .await,
        Err(CodeError::TooSoon(_))
    ));
    // Another address is not held to the first one's count.
    w.semaphore
        .start_code_from("+919800000099", "sign_in", Some("198.51.100.4"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_code_not_reported_delivered_goes_through_the_next_driver_unchanged() {
    let w = world(Config::default()).await;
    SemaphoreModule
        .boot(&laterite_core::module::BootCx {
            db: &w.db,
            registry: &Registry::new(),
        })
        .await
        .unwrap();
    register(
        &w.db,
        CODE_TEMPLATE,
        "acme.chat",
        "login_code",
        None,
        "approved",
    )
    .await
    .unwrap();
    register(
        &w.db,
        CODE_TEMPLATE,
        "acme.texts",
        "1107",
        Some("ACMEIN"),
        "approved",
    )
    .await
    .unwrap();

    let started = w.semaphore.start_code(ADA, "sign_in").await.unwrap();
    assert_eq!(started.driver, "acme.chat");
    let code = last_code(&w.seen);

    // Not reported delivered: the same code goes by text.
    w.semaphore
        .follow_up(&started.token, started.message_id)
        .await
        .unwrap();
    let texted = w.seen.lock().unwrap().last().unwrap().clone();
    assert!(texted.starts_with("texts ACMEIN"));
    assert!(texted.contains(&format!("{code} is your verification code")));
    // The first message's follow-up is spent: a second does nothing.
    let sent = w.seen.lock().unwrap().len();
    w.semaphore
        .follow_up(&started.token, started.message_id)
        .await
        .unwrap();
    assert_eq!(w.seen.lock().unwrap().len(), sent);
    // The code typed from either message proves the number.
    assert_eq!(
        w.semaphore.check_code(&started.token, &code).await.unwrap(),
        ADA
    );

    // Reported delivered in time: nothing more goes out.
    let again = w
        .semaphore
        .start_code("+919811111111", "sign_in")
        .await
        .unwrap();
    let log = messages_to(&w.db, "+919811111111").await.unwrap();
    rainmill_semaphore::report(
        &w.db,
        "acme.chat",
        log[0].provider_id.as_deref().unwrap(),
        "delivered",
        None,
    )
    .await
    .unwrap();
    let sent = w.seen.lock().unwrap().len();
    w.semaphore
        .follow_up(&again.token, again.message_id)
        .await
        .unwrap();
    assert_eq!(w.seen.lock().unwrap().len(), sent);
}
