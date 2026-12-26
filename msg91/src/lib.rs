//! Semaphore's MSG91 driver: a template registered with the driver under
//! MSG91's template id is sent as an SMS through MSG91's flow API.

#![warn(missing_docs)]

use std::sync::Arc;
use std::time::Duration;

use laterite_admin::form::FormField;
use laterite_core::strata::async_trait;
use laterite_core::{t, Module, ModuleId, Registry, Text};
use rainmill_semaphore::{DriverCx, Outgoing, SendError, Sent, TextDriver};
use serde_json::{json, Map, Value};

/// The module this plugin registers.
pub const MODULE_ID: &str = "rainmill.semaphore_msg91";

/// The driver's code, which a registration and the chain name it by.
pub const DRIVER: &str = "msg91";

/// Where MSG91 takes a template message.
const ENDPOINT: &str = "https://control.msg91.com/api/v5/flow";

/// The driver.
pub struct Msg91 {
    endpoint: String,
}

impl Default for Msg91 {
    fn default() -> Self {
        Self {
            endpoint: ENDPOINT.to_string(),
        }
    }
}

impl Msg91 {
    /// The driver calling `endpoint` in place of MSG91, for a test.
    pub fn at(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
        }
    }
}

/// The request body for one message.
fn body(template_id: &str, to: &str, values: &[String], prefix: &str) -> Value {
    let mut recipient = Map::new();
    recipient.insert("mobiles".into(), json!(to.trim_start_matches('+')));
    for (n, value) in values.iter().enumerate() {
        recipient.insert(format!("{prefix}{}", n + 1), json!(value));
    }
    json!({ "template_id": template_id, "short_url": "0", "recipients": [recipient] })
}

#[async_trait]
impl TextDriver for Msg91 {
    fn code(&self) -> &str {
        DRIVER
    }

    fn label(&self) -> Text {
        t!("MSG91")
    }

    fn settings(&self) -> Vec<FormField> {
        vec![
            FormField::of("auth_key", t!("Auth key"), "sensitive")
                .required()
                .help(t!("From MSG91, under the account's API keys.")),
            FormField::text("variable_prefix", t!("Variable prefix")).help(t!(
                "The name the template's variables start with in MSG91. Leave blank for VAR, as in VAR1."
            )),
        ]
    }

    async fn send(&self, cx: &DriverCx<'_>, message: &Outgoing<'_>) -> Result<Sent, SendError> {
        let key = cx
            .settings
            .get("auth_key")
            .map(|key| key.trim())
            .filter(|key| !key.is_empty())
            .ok_or(SendError::NotConfigured)?;
        let template = message.reference.ok_or_else(|| {
            SendError::Unavailable("no MSG91 template is registered for this message".to_string())
        })?;
        let prefix = cx
            .settings
            .get("variable_prefix")
            .map(|prefix| prefix.trim())
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or("VAR");
        let unavailable = |why: String| SendError::Unavailable(why);
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| unavailable(e.to_string()))?;
        let response = client
            .post(&self.endpoint)
            .header("authkey", key)
            .header("accept", "application/json")
            .json(&body(template, message.to, message.values, prefix))
            .send()
            .await
            .map_err(|e| unavailable(format!("MSG91 could not be reached: {}", e.without_url())))?;
        let status = response.status();
        let answer: Value = response.json().await.unwrap_or(Value::Null);
        let said = answer["message"].as_str().unwrap_or_default().to_string();
        if status.is_success() && answer["type"] == "success" {
            return Ok(Sent::with_id(said));
        }
        let why = match said.is_empty() {
            true => format!("MSG91 answered {status}"),
            false => said,
        };
        // MSG91 words its refusals; one about the number itself is the
        // recipient's, everything else is the account's or the template's.
        let lower = why.to_lowercase();
        match lower.contains("mobile") || lower.contains("number") {
            true => Err(SendError::Recipient(why)),
            false => Err(unavailable(why)),
        }
    }
}

/// The plugin as a module, for the application's module list.
pub fn module() -> Box<dyn Module> {
    Box::new(Msg91Module)
}

/// The driver's module.
pub struct Msg91Module;

/// What `plugin.yaml` declares: the id, the name and what the plugin needs.
fn manifest() -> &'static laterite_core::manifest::Manifest {
    laterite_core::manifest!()
}

#[async_trait]
impl Module for Msg91Module {
    fn id(&self) -> ModuleId {
        manifest().id()
    }

    fn manifest(&self) -> Option<&'static laterite_core::manifest::Manifest> {
        Some(manifest())
    }

    fn register(&self, registry: &mut Registry) {
        rainmill_semaphore::driver(registry, Arc::new(Msg91::default()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_one_recipient_with_numbered_variables() {
        let sent = body(
            "t-1",
            "+919812345678",
            &["482913".into(), "10".into()],
            "VAR",
        );
        assert_eq!(
            sent,
            json!({
                "template_id": "t-1",
                "short_url": "0",
                "recipients": [{ "mobiles": "919812345678", "VAR1": "482913", "VAR2": "10" }],
            })
        );
    }
}
