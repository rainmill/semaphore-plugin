//! Table and column identifiers, as `sea-query` `Iden` enums. The enum name
//! becomes the table name in snake_case.

use laterite_core::sea_query;
use sea_query::Iden;

/// A message's wording, by name.
#[derive(Iden)]
pub(crate) enum SemaphoreTemplates {
    Table,
    Id,
    /// The name code sends it by, such as `acme.order_shipped`.
    Code,
    Name,
    /// The wording, with `{{1}}`, `{{2}}` where values go.
    Body,
    Language,
    /// `code`, `transactional` or `promotional`.
    Purpose,
    CreatedAt,
    UpdatedAt,
}

/// A template as one driver's provider knows it.
#[derive(Iden)]
pub(crate) enum SemaphoreRegistrations {
    Table,
    Id,
    TemplateId,
    /// The driver's code.
    Driver,
    /// The provider's own name or id for the template.
    Reference,
    /// The sender the provider sends it as, where it has one.
    Sender,
    /// `pending`, `approved` or `rejected`.
    State,
    CreatedAt,
    UpdatedAt,
}

/// A message handed to a driver, and what became of it.
#[derive(Iden)]
pub(crate) enum SemaphoreMessages {
    Table,
    Id,
    Template,
    Driver,
    Recipient,
    Body,
    /// `sent`, `delivered` or `failed`.
    Status,
    /// The provider's id for the message.
    ProviderId,
    Error,
    CreatedAt,
    DeliveredAt,
}

/// A code sent to a number, waiting to be typed back.
#[derive(Iden)]
pub(crate) enum SemaphoreChallenges {
    Table,
    Id,
    /// What the client holds to name the challenge.
    Token,
    Phone,
    Purpose,
    Salt,
    CodeHash,
    ExpiresAt,
    Attempts,
    /// How many times the code was sent.
    Sends,
    LastSentAt,
    /// The driver the last send went through.
    Driver,
    VerifiedAt,
    CreatedAt,
    Address,
    MessageId,
    SealedCode,
}
