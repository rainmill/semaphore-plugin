//! Drivers: one per provider, each behind the same few methods, so the
//! application sends by template and never names a provider.

use std::collections::BTreeMap;
use std::sync::Arc;

use laterite_admin::form::FormField;
use laterite_core::strata::async_trait;
use laterite_core::{t, Db, Registry, Text};

use crate::MODULE_ID;

/// What a message is for, which decides what a provider allows and charges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Purpose {
    /// A one-time code.
    Code,
    /// Something the person asked for or must be told: a receipt, a reminder.
    #[default]
    Transactional,
    /// Marketing.
    Promotional,
}

impl Purpose {
    /// The purpose as it is stored: `code`, `transactional`, `promotional`.
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Code => "code",
            Purpose::Transactional => "transactional",
            Purpose::Promotional => "promotional",
        }
    }

    pub(crate) fn read(text: &str) -> Purpose {
        match text {
            "code" => Purpose::Code,
            "promotional" => Purpose::Promotional,
            _ => Purpose::Transactional,
        }
    }
}

/// One message, as a driver is asked to send it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Outgoing<'a> {
    /// The number, in E.164: `+919812345678`.
    pub to: &'a str,
    /// The wording with its values filled in.
    pub body: &'a str,
    /// The template's own code.
    pub template: &'a str,
    /// The values, in the order the template's placeholders number them.
    pub values: &'a [String],
    /// The provider's name or id for the template, where one is registered.
    pub reference: Option<&'a str>,
    /// The sender registered for it, where the provider has one.
    pub sender: Option<&'a str>,
    /// The template's language, such as `en`.
    pub language: &'a str,
    /// What the message is for.
    pub purpose: Purpose,
}

impl<'a> Outgoing<'a> {
    /// The message `body`, made from `template` with `values`, for `to`:
    /// in English, transactional, with nothing registered.
    pub fn new(to: &'a str, body: &'a str, template: &'a str, values: &'a [String]) -> Self {
        Self {
            to,
            body,
            template,
            values,
            reference: None,
            sender: None,
            language: "en",
            purpose: Purpose::default(),
        }
    }

    /// With the provider's name or id for the template.
    pub fn reference(mut self, reference: &'a str) -> Self {
        self.reference = Some(reference);
        self
    }

    /// With the sender registered for it.
    pub fn sender(mut self, sender: &'a str) -> Self {
        self.sender = Some(sender);
        self
    }

    /// In `language`.
    pub fn language(mut self, language: &'a str) -> Self {
        self.language = language;
        self
    }

    /// For `purpose`.
    pub fn purpose(mut self, purpose: Purpose) -> Self {
        self.purpose = purpose;
        self
    }
}

/// What a driver answers for a message it handed to its provider.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sent {
    /// The provider's id for the message, which a delivery report names.
    pub provider_id: Option<String>,
}

impl Sent {
    /// A message the provider knows as `id`.
    pub fn with_id(id: impl Into<String>) -> Self {
        Self {
            provider_id: Some(id.into()),
        }
    }
}

/// Why a driver did not send.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SendError {
    /// The number is the trouble: not a number, not on this channel, opted
    /// out. Another driver may still reach it.
    #[error("the recipient cannot be reached this way: {0}")]
    Recipient(String),
    /// The provider or our standing with it is the trouble: an outage, an
    /// unpaid bill, a rejected template, a rate limit. The next driver is
    /// tried and this one's credential is marked.
    #[error("the provider did not take the message: {0}")]
    Unavailable(String),
    /// The driver has no usable credential.
    #[error("the driver is not set up")]
    NotConfigured,
}

/// What a driver is given with each send.
#[non_exhaustive]
pub struct DriverCx<'a> {
    /// The database.
    pub db: &'a Db,
    /// The driver's credential fields, by name, as the vault holds them.
    pub settings: &'a BTreeMap<String, String>,
    /// The queue, for a driver whose provider is called from a job.
    pub queue: &'a laterite_core::Queue,
}

impl<'a> DriverCx<'a> {
    /// A send's context: what a test hands a driver it calls directly.
    pub fn new(
        db: &'a Db,
        settings: &'a BTreeMap<String, String>,
        queue: &'a laterite_core::Queue,
    ) -> Self {
        Self {
            db,
            settings,
            queue,
        }
    }
}

/// A provider behind the common interface.
#[async_trait]
pub trait TextDriver: Send + Sync + 'static {
    /// The driver's code, a dotted `vendor.name`.
    fn code(&self) -> &str;

    /// What an administrator calls it.
    fn label(&self) -> Text;

    /// The credential fields the driver needs, kept in the vault. None for
    /// a driver that needs no credential.
    fn settings(&self) -> Vec<FormField> {
        Vec::new()
    }

    /// Whether the provider sends only templates registered with it. A
    /// template with no registration for such a driver is not offered to it.
    fn needs_registration(&self) -> bool {
        true
    }

    /// Whether the provider reports a message it delivered. A code sent
    /// through such a driver and not reported delivered in time goes again
    /// through the next driver; one through a driver that never reports is
    /// left to the person to ask again.
    fn reports_delivery(&self) -> bool {
        false
    }

    /// Hands one message to the provider.
    async fn send(&self, cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError>;
}

/// A registered driver.
#[derive(Clone)]
#[non_exhaustive]
pub struct DriverReg {
    /// The driver.
    pub driver: Arc<dyn TextDriver>,
}

/// The vault slot a driver's credential is read from.
pub fn slot_of(driver: &str) -> String {
    format!("{MODULE_ID}.{driver}")
}

/// Registers a driver, with the vault credential its settings are kept as.
pub fn driver(registry: &mut Registry, driver: Arc<dyn TextDriver>) {
    let fields = driver.settings();
    if !fields.is_empty() {
        let slot = slot_of(driver.code());
        let mut kind = rainmill_vault::KindReg::new(slot.clone(), driver.label());
        for field in fields {
            kind = kind.field(field);
        }
        registry.add(kind);
        registry.add(
            rainmill_vault::SlotReg::single(slot.clone(), slot)
                .label(driver.label())
                .reason(t!("Sends text messages and codes through this provider.")),
        );
    }
    registry.add(DriverReg { driver });
}

/// The driver that sends nowhere: the message is kept in the log, where a
/// developer reads it. Used while the sandbox is on.
pub(crate) struct LogDriver;

/// The log driver's code.
pub const LOG: &str = "log";

#[async_trait]
impl TextDriver for LogDriver {
    fn code(&self) -> &str {
        LOG
    }
    fn label(&self) -> Text {
        t!("Log only")
    }
    fn needs_registration(&self) -> bool {
        false
    }
    async fn send(&self, _cx: &DriverCx<'_>, _message: &Outgoing<'_>) -> Result<Sent, SendError> {
        Ok(Sent::default())
    }
}
