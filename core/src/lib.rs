//! Semaphore: the text message plugin for a Laterite application.
//!
//! A message is a **template** sent to a number with its values. A
//! **driver** is one provider behind a common interface; an administrator
//! says which providers know which templates, and a message is offered to
//! each driver of the chain until one takes it. Phone codes are sent the
//! same way.
//!
//! ```ignore
//! let semaphore = Semaphore::new(&ctx);
//! semaphore.send("acme.order_shipped", "+919812345678", &["A-1041".into()]).await?;
//!
//! let started = semaphore.start_code("+919812345678", "sign_in").await?;
//! let phone = semaphore.check_code(&started.token, "482913").await?;
//! ```
//!
//! A provider is added by a module registering a [`TextDriver`] with
//! [`driver`]; its credential is kept in the vault.

#![warn(missing_docs)]

mod admin;
mod codes;
mod driver;
mod migrations;
mod point;
mod schema;
mod service;
mod store;

use std::sync::Arc;

use laterite_admin::axum::Router;
use laterite_admin::routes::{PublicRoute, PublicRouteReg, RouteCtx};
use laterite_admin::AdminRegistry;
use laterite_core::module::BootCx;
use laterite_core::strata::async_trait;
use laterite_core::{CoreError, CoreResult, MigrationSet, Module, ModuleId, Registry};
use serde::Deserialize;

pub use admin::TEST;
pub use codes::{
    masked, CodeError, Started, MAX_ATTEMPTS, MAX_FROM_ADDRESS, MAX_SENDS, RESEND_SECONDS,
    SANDBOX_CODE, TTL_MINUTES,
};
pub use driver::{
    driver, slot_of, DriverCx, DriverReg, Outgoing, Purpose, SendError, Sent, TextDriver, LOG,
};
pub use point::{Reports, POINT};
pub use service::{e164, Delivery, Semaphore, SendFailure};
pub use store::{
    messages_to, register, report, save_template, template, template_by_id, Message, Registration,
    Template,
};

/// The module this plugin registers.
pub const MODULE_ID: &str = "rainmill.semaphore";

/// The template phone codes are sent with, unless the configuration names
/// another. `{{1}}` is the code and `{{2}}` the minutes it lasts.
pub const CODE_TEMPLATE: &str = "rainmill.semaphore.code";

/// The plugin's section of the application's configuration,
/// `[plugins.rainmill.semaphore]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The drivers a message is offered to, in order. Empty offers it to
    /// every registered driver in the order modules registered them.
    pub chain: Vec<String>,
    /// While on, nothing leaves: every message is kept in the log alone and
    /// every code is [`SANDBOX_CODE`].
    pub sandbox: bool,
    /// The template codes are sent with.
    pub code_template: String,
    /// The country calling codes a phone code may be sent to, such as `91`.
    /// Empty sends to any.
    pub calling_codes: Vec<String>,
    /// Seconds a code waits for its provider to report it delivered before
    /// the same code goes through the next driver. `0` never sends it on.
    pub fallback_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            chain: Vec::new(),
            sandbox: false,
            code_template: CODE_TEMPLATE.to_string(),
            calling_codes: Vec::new(),
            fallback_seconds: 30,
        }
    }
}

pub(crate) fn config() -> Config {
    laterite_core::config::plugin::<Config>(MODULE_ID).unwrap_or_else(|e| {
        tracing::error!(error = %e, "[plugins.rainmill.semaphore] could not be read; using the defaults");
        Config::default()
    })
}

impl Semaphore {
    /// The service over `ctx` with `config` in place of the application's
    /// own, for a test or a tool.
    pub fn with_config(ctx: &RouteCtx, config: Config) -> Self {
        Self::with(ctx, config)
    }
}

/// Where the service is put in reach of code that holds no route context.
/// It serves nothing yet; delivery reports will arrive under it.
struct Mount;

impl PublicRoute for Mount {
    fn mount(&self, ctx: &RouteCtx) -> Router {
        Semaphore::new(ctx).install();
        Router::new()
    }
}

/// The installed drivers, as the choices of a registration's Provider field.
struct Drivers;

#[async_trait]
impl laterite_admin::options::OptionSource for Drivers {
    async fn options(
        &self,
        _db: &laterite_core::Db,
        cx: &laterite_admin::options::OptionCx<'_>,
    ) -> Result<Vec<laterite_admin::options::OptionEntry>, laterite_admin::options::OptionError>
    {
        let mut choices: Vec<_> = Semaphore::installed()
            .map(|semaphore| semaphore.drivers())
            .unwrap_or_default()
            .into_iter()
            .map(|(code, label)| {
                let label = cx.i18n.t(&label);
                laterite_admin::options::OptionEntry::new(code, label)
            })
            .collect();
        // A registration for a driver no longer installed keeps its value.
        if !cx.value.is_empty() && !choices.iter().any(|c| c.value == cx.value) {
            choices.push(laterite_admin::options::OptionEntry::new(
                cx.value, cx.value,
            ));
        }
        Ok(choices)
    }
}

/// The plugin as a module, for the application's module list.
pub fn module() -> Box<dyn Module> {
    Box::new(SemaphoreModule)
}

/// The Semaphore plugin.
pub struct SemaphoreModule;

/// What `plugin.yaml` declares: the id, the name and what the plugin needs.
fn manifest() -> &'static laterite_core::manifest::Manifest {
    laterite_core::manifest!()
}

#[async_trait]
impl Module for SemaphoreModule {
    fn id(&self) -> ModuleId {
        manifest().id()
    }

    fn manifest(&self) -> Option<&'static laterite_core::manifest::Manifest> {
        Some(manifest())
    }

    fn migrations(&self) -> MigrationSet {
        migrations::migrations()
    }

    fn register(&self, registry: &mut Registry) {
        registry.listen::<laterite_core::extension::Signal>(point::Reports);
        laterite_core::queue::QueueRegistry::add_job::<codes::FollowUp>(registry);
        registry.add_option_source(laterite_admin::options::OptionSourceReg::new(
            "rainmill.semaphore.drivers",
            Arc::new(Drivers),
        ));
        registry.add_public_route(
            PublicRouteReg::new("/semaphore", Arc::new(Mount)).skip_origin_check(),
        );
        registry.add_screen(admin::screen());
    }

    async fn boot(&self, cx: &BootCx<'_>) -> CoreResult<()> {
        // The template codes are sent with exists from the first start, so
        // a provider can be registered for it straight away. One an
        // administrator has reworded is left as it stands.
        let found = store::template(cx.db, CODE_TEMPLATE)
            .await
            .map_err(|e| CoreError::Config(e.to_string()))?;
        if found.is_none() {
            store::save_template(
                cx.db,
                CODE_TEMPLATE,
                "Verification code",
                "{{1}} is your verification code. It expires in {{2}} minutes.",
                "en",
                Purpose::Code,
            )
            .await
            .map_err(|e| CoreError::Config(e.to_string()))?;
        }
        Ok(())
    }
}
