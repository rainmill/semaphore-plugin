//! Semaphore's WhatsApp driver: a template registered with the driver under
//! an approved WhatsApp template's name is sent as that template message,
//! through the WhatsApp plugin's own account and queue.

#![warn(missing_docs)]

use std::sync::Arc;

use laterite_core::events::{EventCx, EventError, Listener};
use laterite_core::strata::async_trait;
use laterite_core::{t, Module, ModuleId, Registry, Text};
use rainmill_semaphore::{DriverCx, Outgoing, SendError, Sent, TextDriver};
use rainmill_whatsapp::{Message, MessageFailed, WhatsAppError};

/// The module this plugin registers.
pub const MODULE_ID: &str = "rainmill.semaphore_whatsapp";

/// The driver's code, which a registration and the chain name it by.
pub const DRIVER: &str = "rainmill.whatsapp";

/// The driver.
pub struct WhatsApp;

#[async_trait]
impl TextDriver for WhatsApp {
    fn code(&self) -> &str {
        DRIVER
    }

    fn label(&self) -> Text {
        t!("WhatsApp")
    }

    async fn send(&self, cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError> {
        let Some(name) = message.reference else {
            return Err(SendError::Unavailable(
                "no WhatsApp template is registered for this message".to_string(),
            ));
        };
        let known = rainmill_whatsapp::templates::named(cx.db, name, message.language)
            .await
            .map_err(|e| SendError::Unavailable(e.to_string()))?
            .ok_or_else(|| {
                SendError::Unavailable(format!(
                    "WhatsApp has no template `{name}` in `{}`; sync the templates",
                    message.language
                ))
            })?;
        // The WhatsApp template decides how many values it takes: a code's
        // template takes the code alone, whatever else the wording here names.
        let mut out = Message::template(name, message.language).to(message.to);
        for value in message.values.iter().take(known.body_params()) {
            out = out.param(value.clone());
        }
        if known.button_param() {
            // A copy-code button carries the code itself.
            let Some(first) = message.values.first() else {
                return Err(SendError::Unavailable(
                    "the WhatsApp template's button needs a value".to_string(),
                ));
            };
            out = out.button(first.clone());
        }
        match rainmill_whatsapp::send(cx.queue, cx.db, out).await {
            Ok(id) => Ok(Sent::with_id(id.to_string())),
            // The number is the one thing a refusal can be about that is the
            // recipient's; everything else is the template or the account.
            Err(WhatsAppError::Refused(why)) if why.contains("phone number") => {
                Err(SendError::Recipient(why))
            }
            Err(other) => Err(SendError::Unavailable(other.to_string())),
        }
    }
}

/// Marks a message the WhatsApp plugin gave up on as failed in Semaphore's
/// log, with Meta's reason.
struct GaveUp;

#[async_trait]
impl Listener<MessageFailed> for GaveUp {
    async fn handle(&self, cx: &EventCx<'_>, event: &MessageFailed) -> Result<(), EventError> {
        let reported = rainmill_semaphore::report(
            cx.db(),
            DRIVER,
            &event.id.to_string(),
            "failed",
            Some(&event.reason),
        )
        .await;
        if let Err(e) = reported {
            tracing::warn!(error = %e, "a failed WhatsApp message could not be marked in the log");
        }
        Ok(())
    }
}

/// The plugin as a module, for the application's module list.
pub fn module() -> Box<dyn Module> {
    Box::new(WhatsAppDriverModule)
}

/// The driver's module.
pub struct WhatsAppDriverModule;

/// What `plugin.yaml` declares: the id, the name and what the plugin needs.
fn manifest() -> &'static laterite_core::manifest::Manifest {
    laterite_core::manifest!()
}

#[async_trait]
impl Module for WhatsAppDriverModule {
    fn id(&self) -> ModuleId {
        manifest().id()
    }

    fn manifest(&self) -> Option<&'static laterite_core::manifest::Manifest> {
        Some(manifest())
    }

    fn register(&self, registry: &mut Registry) {
        rainmill_semaphore::driver(registry, Arc::new(WhatsApp));
        registry.listen::<MessageFailed>(GaveUp);
    }
}
