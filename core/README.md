# Semaphore: the text message plugin

Text messages and phone codes for a [Laterite](https://github.com/lateritecmf/core) application, with the provider behind one interface so it can be changed without touching the application.

- **Templates:** a message is a named template with numbered placeholders. Each provider that may send it is recorded with the template's name or id there.
- **Drivers:** one per provider. A message is offered to each driver of the chain until one takes it; a driver whose provider is the trouble is passed over.
- **Phone codes:** a six-digit code kept as a salted digest, good for ten minutes and five tries, resent after a wait that doubles, through the next driver of the chain. A number gets five codes an hour; one address asks for ten, whatever the numbers. A code its provider has not reported delivered within `fallback_seconds` goes, unchanged, through the next driver.
- **A log** of every attempt, with the driver, the status and why it failed.

## Send

```rust
let semaphore = Semaphore::new(&ctx);
semaphore.send("acme.order_shipped", "+919812345678", &["A-1041".into()]).await?;

let template = rainmill_semaphore::template(&db, "acme.order_shipped").await?.unwrap();
semaphore.send_template(&template, "+919812345678", &values, Some("msg91")).await?;

let started = semaphore.start_code("+919812345678", "sign_in").await?;
let from_request = semaphore.start_code_from("+919812345678", "sign_in", Some(ip)).await?;
let again = semaphore.resend_code(&started.token).await?;
let phone = semaphore.check_code(&started.token, "482913").await?;
```

`Semaphore::installed()` gives the running application's service to code that holds no route context.

## Templates

```rust
save_template(&db, "acme.order_shipped", "Order shipped", "Your order {{1}} is on its way.", "en", Purpose::Transactional).await?;
register(&db, "acme.order_shipped", "acme.sms", "1107160000000012345", Some("ACMEIN"), "approved").await?;
```

Phone codes use the template `rainmill.semaphore.code`: `{{1}}` is the code and `{{2}}` the minutes it lasts.

## In the admin

Settings, **Text Messages**:

| Screen | Holds |
|---|---|
| Templates | Each template's code, wording, purpose and language, and the providers that know it with their name for it |
| Message log | Every attempt: the number, the template, the provider, the status and why it failed |
| Send a test | From a template's form: a number, its values and a provider, sent at once with the outcome shown |

| Permission | Allows |
|---|---|
| `rainmill.semaphore.templates` | Changing templates and their providers |
| `rainmill.semaphore.messages` | Reading the message log |
| `rainmill.semaphore.test` | Sending a template to a number from Send a test |

## Add a provider

```rust
struct Sms;

#[async_trait]
impl TextDriver for Sms {
    fn code(&self) -> &str { "acme.sms" }
    fn label(&self) -> Text { t!("Acme SMS") }
    fn settings(&self) -> Vec<FormField> {
        vec![FormField::of("api_key", t!("API key"), "sensitive").required()]
    }
    async fn send(&self, cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError> {
        let id = call(cx.settings.get("api_key"), message.to, message.reference, message.values).await?;
        Ok(Sent::with_id(id))
    }
}

rainmill_semaphore::driver(registry, Arc::new(Sms));
```

| `SendError` | Means | What happens |
|---|---|---|
| `Recipient(reason)` | The number cannot be reached on this channel | The next driver is tried; the credential is left in good standing |
| `Unavailable(reason)` | The provider or our standing with it is the trouble | The next driver is tried; the credential is marked failing in the vault |
| `NotConfigured` | No usable credential | The next driver is tried |

A driver's credential is a vault slot `rainmill.semaphore.<driver code>`.

## Plug in from another plugin

A plugin that is not built against Semaphore offers a driver through the extension point `rainmill.semaphore.driver`:

```rust
registry.add(
    ExtensionReg::new("rainmill.semaphore.driver", "acme.chat", t!("Acme Chat"), Arc::new(Chat))
        .about(json!({ "needs_registration": true, "reports_delivery": true })),
);
```

| Action | Takes | Answers |
|---|---|---|
| `send` | `to`, `body`, `template`, `values`, `reference`, `sender`, `language`, `purpose` | `{ "provider_id": "..." }` |

| Refusal code | Means |
|---|---|
| `recipient` | The number cannot be reached on this channel |
| `not_configured` | No usable credential |

Any other error is the provider's trouble, and the next driver is tried.

| Signal | Data | Does |
|---|---|---|
| `delivered` | `provider_id` | Marks the message delivered in the log, which stops a code going on to the next driver |
| `failed` | `provider_id`, `reason` | Marks it failed, with the reason |

## Configuration

```toml
[plugins.rainmill.semaphore]
chain = ["rainmill.whatsapp", "acme.sms"]   # the order drivers are tried in
sandbox = false                             # true: nothing leaves, every code is 000000
code_template = "rainmill.semaphore.code"
calling_codes = ["91"]                      # countries codes may go to; empty sends to any
fallback_seconds = 30                       # wait for a delivery report before the next driver; 0 never
```

## When a provider fails

A message moves to the next driver of the chain. A code a person did not receive is resent through the next driver when they ask again. When every driver fails, the send answers `SendFailure::Exhausted` naming each with its reason, and the caller tells the person.
