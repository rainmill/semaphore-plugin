//! The extension point: how a plugin that is not built against this one
//! offers a driver. See the README for the JSON each side sends.

use laterite_core::events::{EventCx, EventError, Listener};
use laterite_core::extension::{ExtensionCx, ExtensionError, ExtensionReg, Signal};
use laterite_core::serde_json::json;
use laterite_core::strata::async_trait;
use laterite_core::Text;
use serde::Deserialize;

use crate::driver::{DriverCx, Outgoing, SendError, Sent, TextDriver};
use crate::store;

/// The point a plugin registers an extension for to offer a driver.
pub const POINT: &str = "rainmill.semaphore.driver";

/// A driver another plugin plugged in.
pub(crate) struct Plugged(pub(crate) ExtensionReg);

#[derive(Deserialize, Default)]
#[serde(default)]
struct Answer {
    provider_id: Option<String>,
}

#[async_trait]
impl TextDriver for Plugged {
    fn code(&self) -> &str {
        &self.0.code
    }

    fn label(&self) -> Text {
        self.0.label.clone()
    }

    fn needs_registration(&self) -> bool {
        self.0.about["needs_registration"].as_bool().unwrap_or(true)
    }

    fn reports_delivery(&self) -> bool {
        self.0.about["reports_delivery"].as_bool().unwrap_or(false)
    }

    async fn send(&self, cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError> {
        let input = json!({
            "to": message.to,
            "body": message.body,
            "template": message.template,
            "values": message.values,
            "reference": message.reference,
            "sender": message.sender,
            "language": message.language,
            "purpose": message.purpose.as_str(),
        });
        let call = ExtensionCx::new(cx.db)
            .queue(cx.queue)
            .settings(cx.settings);
        match self.0.call_as::<_, Answer>(&call, "send", &input).await {
            Ok(answer) => Ok(Sent {
                provider_id: answer.provider_id,
            }),
            Err(ExtensionError::Refused { code, message }) => Err(match code.as_str() {
                "recipient" => SendError::Recipient(message),
                "not_configured" => SendError::NotConfigured,
                _ => SendError::Unavailable(message),
            }),
            Err(other) => Err(SendError::Unavailable(other.to_string())),
        }
    }
}

/// The listener that keeps a plugged-in driver's later word on a message
/// in the log. The module registers it; an application assembled by hand
/// adds it to its event bus.
pub struct Reports;

#[async_trait]
impl Listener<Signal> for Reports {
    async fn handle(&self, cx: &EventCx<'_>, signal: &Signal) -> Result<(), EventError> {
        if signal.point != POINT || !matches!(signal.name.as_str(), "delivered" | "failed") {
            return Ok(());
        }
        let Some(provider_id) = signal.data["provider_id"].as_str() else {
            return Ok(());
        };
        let reported = store::report(
            cx.db(),
            &signal.extension,
            provider_id,
            &signal.name,
            signal.data["reason"].as_str(),
        )
        .await;
        if let Err(e) = reported {
            tracing::warn!(error = %e, "a delivery report could not be kept in the log");
        }
        Ok(())
    }
}
