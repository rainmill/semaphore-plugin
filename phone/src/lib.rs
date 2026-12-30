//! A sign-in mechanism that proves a phone number: a code is sent to it
//! through Semaphore and typed back.

#![warn(missing_docs)]

use std::sync::Arc;

use laterite_auth::identity::ExternalIdentity;
use laterite_auth::mechanism::{
    Begin, Input, Mechanism, MechanismCx, MechanismDescriptor, MechanismError, MechanismKind,
    MechanismReg, Settings,
};
use laterite_core::strata::async_trait;
use laterite_core::{t, Module, ModuleId, Registry};
use rainmill_semaphore::{CodeError, Semaphore, SendFailure, Started};

/// The module this plugin registers.
pub const MODULE_ID: &str = "rainmill.semaphore_phone";

/// The mechanism's id, and the provider of the identities it returns.
pub const MECHANISM: &str = "rainmill.phone";

/// What a code is asked for, as Semaphore's challenges record it.
const PURPOSE: &str = "sign_in";

/// The mechanism.
pub struct Phone;

fn service() -> Result<Semaphore, MechanismError> {
    Semaphore::installed()
        .ok_or_else(|| MechanismError::NotConfigured("Semaphore is not running".to_string()))
}

/// What went wrong with a code, as the person or the host is told.
fn refusal(error: CodeError) -> MechanismError {
    match error {
        CodeError::BadNumber => {
            MechanismError::refused("Enter the number with its country code, such as +91.")
        }
        CodeError::NotAllowed => {
            MechanismError::refused("Codes cannot be sent to numbers in that country.")
        }
        CodeError::TooSoon(seconds) => MechanismError::refused(format!(
            "A code was sent a moment ago. Try again in {seconds} seconds."
        )),
        CodeError::Expired => MechanismError::refused("That code has run out. Ask for a new one."),
        CodeError::Wrong(left) => {
            MechanismError::refused(format!("That code is not right. {left} tries left."))
        }
        CodeError::Spent => MechanismError::refused("Too many wrong codes. Ask for a new one."),
        // The number, on every channel tried: theirs to correct.
        CodeError::Send(SendFailure::Recipient(_)) | CodeError::Send(SendFailure::BadNumber(_)) => {
            MechanismError::refused("A code could not be sent to that number.")
        }
        // Ours or a provider's: the host offers another way in.
        CodeError::Send(other) => MechanismError::Unavailable(other.to_string()),
        other => MechanismError::Failed(other.to_string()),
    }
}

fn challenge(started: Started) -> Begin {
    Begin::Challenge {
        id: started.token,
        hint: started.hint,
    }
}

#[async_trait]
impl Mechanism for Phone {
    fn descriptor(&self) -> MechanismDescriptor {
        MechanismDescriptor::new(MECHANISM, t!("Phone number"), MechanismKind::Challenge)
    }

    async fn begin(
        &self,
        cx: &MechanismCx<'_>,
        _settings: &Settings,
        input: &Input,
    ) -> Result<Begin, MechanismError> {
        let semaphore = service()?;
        if let Some(token) = input.text("resend") {
            return semaphore
                .resend_code(token)
                .await
                .map(challenge)
                .map_err(refusal);
        }
        let phone = input
            .text("phone")
            .ok_or_else(|| MechanismError::refused("Enter a phone number."))?;
        semaphore
            .start_code_from(phone, PURPOSE, cx.ip)
            .await
            .map(challenge)
            .map_err(refusal)
    }

    async fn complete(
        &self,
        _cx: &MechanismCx<'_>,
        _settings: &Settings,
        input: &Input,
    ) -> Result<ExternalIdentity, MechanismError> {
        let (Some(token), Some(code)) = (input.text("id"), input.text("code")) else {
            return Err(MechanismError::refused("Enter the code that was sent."));
        };
        let phone = service()?.check_code(token, code).await.map_err(refusal)?;
        Ok(ExternalIdentity::new(MECHANISM, phone.clone()).phone(phone, true))
    }
}

/// The plugin as a module, for the application's module list.
pub fn module() -> Box<dyn Module> {
    Box::new(PhoneModule)
}

/// The mechanism's module.
pub struct PhoneModule;

/// What `plugin.yaml` declares: the id, the name and what the plugin needs.
fn manifest() -> &'static laterite_core::manifest::Manifest {
    laterite_core::manifest!()
}

#[async_trait]
impl Module for PhoneModule {
    fn id(&self) -> ModuleId {
        manifest().id()
    }

    fn manifest(&self) -> Option<&'static laterite_core::manifest::Manifest> {
        Some(manifest())
    }

    fn register(&self, registry: &mut Registry) {
        registry.add(MechanismReg::new(Arc::new(Phone)));
    }
}
