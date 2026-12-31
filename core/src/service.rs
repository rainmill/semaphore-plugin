//! Sending: a template, a number and the values, tried through each driver
//! of the chain until one takes it.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use laterite_admin::routes::RouteCtx;
use laterite_core::sqlx;

use crate::driver::{
    slot_of, DriverCx, DriverReg, LogDriver, Outgoing, SendError, TextDriver, LOG,
};
use crate::store::{self, Template};
use crate::Config;

/// Why nothing was sent.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SendFailure {
    /// No template has that code.
    #[error("no template `{0}`")]
    UnknownTemplate(String),
    /// The number is not one a message can be sent to.
    #[error("`{0}` is not a phone number with its country code")]
    BadNumber(String),
    /// Every driver that could have sent it said the number cannot be
    /// reached.
    #[error("the number cannot be reached: {0}")]
    Recipient(String),
    /// No driver took the message. Each is named with why.
    #[error("no provider took the message: {}", describe(.0))]
    Exhausted(Vec<(String, String)>),
    /// The log or the templates could not be read or written.
    #[error(transparent)]
    Store(#[from] sqlx::Error),
}

fn describe(tried: &[(String, String)]) -> String {
    if tried.is_empty() {
        return "no driver is set up for this template".to_string();
    }
    tried
        .iter()
        .map(|(driver, why)| format!("{driver}: {why}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// A message a driver took.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Delivery {
    /// The driver that took it.
    pub driver: String,
    /// Its line in the message log.
    pub message_id: i64,
    /// The provider's id for it.
    pub provider_id: Option<String>,
}

/// A phone number as providers take it: a plus sign and 8 to 15 digits.
/// Spaces, hyphens and brackets are dropped; anything else is refused.
pub fn e164(number: &str) -> Option<String> {
    let kept: String = number
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '(' | ')'))
        .collect();
    let digits = kept.strip_prefix('+')?;
    ((8..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()))
        .then(|| format!("+{digits}"))
}

/// The plugin's service: sending by template, and phone codes.
#[derive(Clone)]
pub struct Semaphore {
    pub(crate) ctx: RouteCtx,
    pub(crate) config: Arc<Config>,
    drivers: Arc<Vec<Arc<dyn TextDriver>>>,
}

static INSTALLED: OnceLock<Semaphore> = OnceLock::new();

impl Semaphore {
    /// The service over `ctx`: the drivers modules registered, in the order
    /// the configuration's chain names them.
    pub fn new(ctx: &RouteCtx) -> Self {
        Self::with(ctx, crate::config())
    }

    pub(crate) fn with(ctx: &RouteCtx, config: Config) -> Self {
        let mut drivers: Vec<Arc<dyn TextDriver>> = ctx
            .contributions::<DriverReg>()
            .into_iter()
            .map(|reg| reg.driver.clone())
            .collect();
        // Drivers plugged in by plugins that are not built against this one.
        let registered = ctx.contributions::<laterite_core::extension::ExtensionReg>();
        for reg in laterite_core::extension::for_point(registered, crate::POINT) {
            if !drivers.iter().any(|d| d.code() == reg.code) {
                drivers.push(Arc::new(crate::point::Plugged(reg)));
            }
        }
        drivers.push(Arc::new(LogDriver));
        Self {
            ctx: ctx.clone(),
            config: Arc::new(config),
            drivers: Arc::new(drivers),
        }
    }

    /// The service the running application mounted, for code that holds no
    /// route context: a sign-in mechanism, a job.
    pub fn installed() -> Option<Semaphore> {
        INSTALLED.get().cloned()
    }

    pub(crate) fn install(self) {
        let _ = INSTALLED.set(self);
    }

    /// Whether the driver `code` reports what it delivered.
    pub(crate) fn reports_delivery(&self, code: &str) -> bool {
        self.drivers
            .iter()
            .any(|d| d.code() == code && d.reports_delivery())
    }

    /// Every driver installed, as its code and the name an administrator
    /// reads, the log driver left out.
    pub fn drivers(&self) -> Vec<(String, laterite_core::Text)> {
        self.drivers
            .iter()
            .filter(|d| d.code() != LOG)
            .map(|d| (d.code().to_string(), d.label()))
            .collect()
    }

    /// The drivers a message is offered to, in order. In the sandbox only
    /// the log takes messages; otherwise the chain the configuration names,
    /// or every registered driver when it names none.
    fn chain(&self) -> Vec<Arc<dyn TextDriver>> {
        let find = |code: &str| self.drivers.iter().find(|d| d.code() == code).cloned();
        if self.config.sandbox {
            return find(LOG).into_iter().collect();
        }
        if self.config.chain.is_empty() {
            return self
                .drivers
                .iter()
                .filter(|d| d.code() != LOG)
                .cloned()
                .collect();
        }
        self.config
            .chain
            .iter()
            .filter_map(|code| find(code))
            .collect()
    }

    /// A driver's credential fields from the vault, with the lease to
    /// report the use on. `None` when it has none attached.
    async fn settings(
        &self,
        driver: &dyn TextDriver,
    ) -> Option<(BTreeMap<String, String>, Option<rainmill_vault::Lease>)> {
        let fields = driver.settings();
        if fields.is_empty() {
            return Some((BTreeMap::new(), None));
        }
        let slot = slot_of(driver.code());
        let lease = rainmill_vault::lease(self.ctx.db(), self.ctx.crypt(), &slot)
            .await
            .ok()?;
        let settings = fields
            .iter()
            .filter_map(|f| Some((f.name.clone(), lease.field(&f.name)?.to_string())))
            .collect();
        Some((settings, Some(lease)))
    }

    /// Sends the template `code` to `to` with `values` in its placeholders.
    /// Each driver of the chain is tried until one takes it; one that says
    /// its provider is the trouble is passed over for the next.
    pub async fn send(
        &self,
        code: &str,
        to: &str,
        values: &[String],
    ) -> Result<Delivery, SendFailure> {
        let template = store::template(self.ctx.db(), code)
            .await?
            .ok_or_else(|| SendFailure::UnknownTemplate(code.to_string()))?;
        let to = e164(to).ok_or_else(|| SendFailure::BadNumber(to.to_string()))?;
        self.send_through(&template, &to, values, None).await
    }

    /// Sends `template` to `to`, through the driver `driver` alone when one
    /// is named, else through the chain: how an administrator tries a
    /// template and a provider out.
    pub async fn send_template(
        &self,
        template: &Template,
        to: &str,
        values: &[String],
        driver: Option<&str>,
    ) -> Result<Delivery, SendFailure> {
        let to = e164(to).ok_or_else(|| SendFailure::BadNumber(to.to_string()))?;
        self.send_on(template, &to, values, None, driver).await
    }

    /// [`send`](Self::send), starting after the driver `after` in the chain
    /// when one is named: the next way to reach a number the last did not.
    pub(crate) async fn send_through(
        &self,
        template: &Template,
        to: &str,
        values: &[String],
        after: Option<&str>,
    ) -> Result<Delivery, SendFailure> {
        self.send_on(template, to, values, after, None).await
    }

    async fn send_on(
        &self,
        template: &Template,
        to: &str,
        values: &[String],
        after: Option<&str>,
        only: Option<&str>,
    ) -> Result<Delivery, SendFailure> {
        let body = template.render(values);
        let chain = match only {
            Some(code) if !self.config.sandbox => self
                .drivers
                .iter()
                .filter(|d| d.code() == code)
                .cloned()
                .collect(),
            _ => self.chain(),
        };
        let start = after
            .and_then(|code| chain.iter().position(|d| d.code() == code))
            .map_or(0, |at| at + 1);
        let mut tried: Vec<(String, String)> = Vec::new();
        let mut unreachable: Option<String> = None;
        for driver in chain.iter().skip(start) {
            let registration = template.registered_with(driver.code());
            if driver.needs_registration() && registration.is_none() {
                continue;
            }
            let Some((settings, lease)) = self.settings(driver.as_ref()).await else {
                tried.push((driver.code().to_string(), "not set up".to_string()));
                continue;
            };
            let message = Outgoing {
                to,
                body: &body,
                template: &template.code,
                values,
                reference: registration.map(|r| r.reference.as_str()),
                sender: registration.and_then(|r| r.sender.as_deref()),
                language: &template.language,
                purpose: template.purpose,
            };
            let cx = DriverCx {
                db: self.ctx.db(),
                settings: &settings,
                queue: self.ctx.queue(),
            };
            let outcome = driver.send(&cx, &message).await;
            let db = self.ctx.db();
            match outcome {
                Ok(sent) => {
                    if let Some(lease) = lease {
                        let _ = lease.used(1).await;
                    }
                    let message_id = store::log(
                        db,
                        store::Attempt {
                            template: &template.code,
                            driver: driver.code(),
                            recipient: to,
                            body: &body,
                            outcome: Ok(sent.provider_id.as_deref()),
                        },
                    )
                    .await?;
                    return Ok(Delivery {
                        driver: driver.code().to_string(),
                        message_id,
                        provider_id: sent.provider_id,
                    });
                }
                Err(error) => {
                    let why = error.to_string();
                    store::log(
                        db,
                        store::Attempt {
                            template: &template.code,
                            driver: driver.code(),
                            recipient: to,
                            body: &body,
                            outcome: Err(&why),
                        },
                    )
                    .await?;
                    match error {
                        // Their number, on this channel: the credential is
                        // sound, and another channel may still reach them.
                        SendError::Recipient(reason) => unreachable = Some(reason),
                        other => {
                            if let Some(lease) = lease {
                                let _ = lease.failed(None, &why).await;
                            }
                            tracing::warn!(driver = driver.code(), error = %other, "a text message driver failed");
                            tried.push((driver.code().to_string(), why));
                        }
                    }
                }
            }
        }
        match unreachable {
            Some(reason) if tried.is_empty() => Err(SendFailure::Recipient(reason)),
            _ => Err(SendFailure::Exhausted(tried)),
        }
    }
}
