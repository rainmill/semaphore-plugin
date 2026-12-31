//! Templates, their registrations with providers, and the message log.

use chrono::{SecondsFormat, Utc};
use laterite_core::query::{bind_values, build, insert_returning_id};
use laterite_core::sea_query::{Expr, Order, Query};
use laterite_core::sqlx::{self, Row};
use laterite_core::{AnyRowExt, Db};

use crate::driver::Purpose;
use crate::schema::{
    SemaphoreMessages as Messages, SemaphoreRegistrations as Registrations,
    SemaphoreTemplates as Templates,
};

pub(crate) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A message's wording, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Template {
    /// Id of the template's row.
    pub id: i64,
    /// The name code sends it by.
    pub code: String,
    /// What an administrator calls it.
    pub name: String,
    /// The wording, with `{{1}}`, `{{2}}` where values go.
    pub body: String,
    /// The language, such as `en`.
    pub language: String,
    /// What it is for.
    pub purpose: Purpose,
    /// Where it is registered.
    pub registrations: Vec<Registration>,
}

impl Template {
    /// The wording with `values` in place of `{{1}}`, `{{2}}`, in order.
    pub fn render(&self, values: &[String]) -> String {
        let mut body = self.body.clone();
        for (at, value) in values.iter().enumerate() {
            body = body.replace(&format!("{{{{{}}}}}", at + 1), value);
        }
        body
    }

    /// The approved registration with `driver`, when there is one.
    pub fn registered_with(&self, driver: &str) -> Option<&Registration> {
        self.registrations
            .iter()
            .find(|r| r.driver == driver && r.state == "approved")
    }
}

/// A template as one driver's provider knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Registration {
    /// The driver's code.
    pub driver: String,
    /// The provider's own name or id for the template.
    pub reference: String,
    /// The sender the provider sends it as, where it has one.
    pub sender: Option<String>,
    /// `pending`, `approved` or `rejected`.
    pub state: String,
}

/// Writes the template `code`, new or changed, and answers its id.
pub async fn save_template(
    db: &Db,
    code: &str,
    name: &str,
    body: &str,
    language: &str,
    purpose: Purpose,
) -> Result<i64, sqlx::Error> {
    if let Some(found) = template(db, code).await? {
        let (sql, values) = build(
            db.backend,
            Query::update()
                .table(Templates::Table)
                .value(Templates::Name, name)
                .value(Templates::Body, body)
                .value(Templates::Language, language)
                .value(Templates::Purpose, purpose.as_str())
                .value(Templates::UpdatedAt, now())
                .and_where(Expr::col(Templates::Id).eq(found.id))
                .to_owned(),
        );
        bind_values(sqlx::query(&sql), values)
            .execute(&db.pool)
            .await?;
        return Ok(found.id);
    }
    let stamp = now();
    let insert = Query::insert()
        .into_table(Templates::Table)
        .columns([
            Templates::Code,
            Templates::Name,
            Templates::Body,
            Templates::Language,
            Templates::Purpose,
            Templates::CreatedAt,
            Templates::UpdatedAt,
        ])
        .values_panic([
            code.into(),
            name.into(),
            body.into(),
            language.into(),
            purpose.as_str().into(),
            stamp.clone().into(),
            stamp.into(),
        ])
        .to_owned();
    insert_returning_id(db, insert, Templates::Id).await
}

/// Says the template `code` is known to `driver`'s provider as `reference`,
/// sent as `sender` where the provider has senders. Replaces what was said
/// before for that driver.
pub async fn register(
    db: &Db,
    code: &str,
    driver: &str,
    reference: &str,
    sender: Option<&str>,
    state: &str,
) -> Result<(), sqlx::Error> {
    let Some(found) = template(db, code).await? else {
        return Err(sqlx::Error::RowNotFound);
    };
    let (sql, values) = build(
        db.backend,
        Query::delete()
            .from_table(Registrations::Table)
            .and_where(Expr::col(Registrations::TemplateId).eq(found.id))
            .and_where(Expr::col(Registrations::Driver).eq(driver))
            .to_owned(),
    );
    bind_values(sqlx::query(&sql), values)
        .execute(&db.pool)
        .await?;
    let (sql, values) = build(
        db.backend,
        Query::insert()
            .into_table(Registrations::Table)
            .columns([
                Registrations::TemplateId,
                Registrations::Driver,
                Registrations::Reference,
                Registrations::Sender,
                Registrations::State,
                Registrations::CreatedAt,
            ])
            .values_panic([
                found.id.into(),
                driver.into(),
                reference.into(),
                sender.map(str::to_string).into(),
                state.into(),
                now().into(),
            ])
            .to_owned(),
    );
    bind_values(sqlx::query(&sql), values)
        .execute(&db.pool)
        .await?;
    Ok(())
}

/// The template `code`, with where it is registered.
pub async fn template(db: &Db, code: &str) -> Result<Option<Template>, sqlx::Error> {
    template_where(db, Key::Code(code)).await
}

/// The template whose row is `id`, with where it is registered.
pub async fn template_by_id(db: &Db, id: i64) -> Result<Option<Template>, sqlx::Error> {
    template_where(db, Key::Id(id)).await
}

enum Key<'a> {
    Code(&'a str),
    Id(i64),
}

async fn template_where(db: &Db, key: Key<'_>) -> Result<Option<Template>, sqlx::Error> {
    let condition = match key {
        Key::Code(code) => Expr::col(Templates::Code).eq(code),
        Key::Id(id) => Expr::col(Templates::Id).eq(id),
    };
    let (sql, values) = build(
        db.backend,
        Query::select()
            .columns([
                Templates::Id,
                Templates::Code,
                Templates::Name,
                Templates::Body,
                Templates::Language,
                Templates::Purpose,
            ])
            .from(Templates::Table)
            .and_where(condition)
            .to_owned(),
    );
    let Some(row) = bind_values(sqlx::query(&sql), values)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };
    let id: i64 = row.try_get("id")?;
    let (sql, values) = build(
        db.backend,
        Query::select()
            .columns([
                Registrations::Driver,
                Registrations::Reference,
                Registrations::Sender,
                Registrations::State,
            ])
            .from(Registrations::Table)
            .and_where(Expr::col(Registrations::TemplateId).eq(id))
            .order_by(Registrations::Id, Order::Asc)
            .to_owned(),
    );
    let registrations = bind_values(sqlx::query(&sql), values)
        .fetch_all(&db.pool)
        .await?
        .iter()
        .map(|r| {
            Ok(Registration {
                driver: r.get_text("driver")?,
                reference: r.get_text("reference")?,
                sender: r
                    .try_get::<Option<String>, _>("sender")
                    .ok()
                    .flatten()
                    .filter(|s| !s.is_empty()),
                state: r.get_text("state")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    Ok(Some(Template {
        id,
        code: row.get_text("code")?,
        name: row.get_text("name")?,
        body: row.get_text("body")?,
        language: row.get_text("language")?,
        purpose: Purpose::read(&row.get_text("purpose")?),
        registrations,
    }))
}

/// A line of the message log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Message {
    /// Id of the row.
    pub id: i64,
    /// The template's code.
    pub template: String,
    /// The driver it went through.
    pub driver: String,
    /// The number it went to.
    pub recipient: String,
    /// `sent`, `delivered` or `failed`.
    pub status: String,
    /// The provider's id for it.
    pub provider_id: Option<String>,
    /// Why it failed.
    pub error: Option<String>,
}

/// One attempt to send, as the log keeps it.
pub(crate) struct Attempt<'a> {
    pub(crate) template: &'a str,
    pub(crate) driver: &'a str,
    pub(crate) recipient: &'a str,
    pub(crate) body: &'a str,
    /// The provider's id on success, or why it failed.
    pub(crate) outcome: Result<Option<&'a str>, &'a str>,
}

/// Keeps one attempt in the log and answers its id.
pub(crate) async fn log(db: &Db, attempt: Attempt<'_>) -> Result<i64, sqlx::Error> {
    let (status, provider_id, error) = match attempt.outcome {
        Ok(id) => ("sent", id, None),
        Err(why) => ("failed", None, Some(why)),
    };
    let insert = Query::insert()
        .into_table(Messages::Table)
        .columns([
            Messages::Template,
            Messages::Driver,
            Messages::Recipient,
            Messages::Body,
            Messages::Status,
            Messages::ProviderId,
            Messages::Error,
            Messages::CreatedAt,
        ])
        .values_panic([
            attempt.template.into(),
            attempt.driver.into(),
            attempt.recipient.into(),
            attempt.body.into(),
            status.into(),
            provider_id.map(str::to_string).into(),
            error.map(str::to_string).into(),
            now().into(),
        ])
        .to_owned();
    insert_returning_id(db, insert, Messages::Id).await
}

/// The status of the message `id` in the log: `sent`, `delivered`, `failed`.
pub(crate) async fn status_of(db: &Db, id: i64) -> Result<Option<String>, sqlx::Error> {
    let (sql, values) = build(
        db.backend,
        Query::select()
            .column(Messages::Status)
            .from(Messages::Table)
            .and_where(Expr::col(Messages::Id).eq(id))
            .to_owned(),
    );
    let row = bind_values(sqlx::query(&sql), values)
        .fetch_optional(&db.pool)
        .await?;
    Ok(row.and_then(|row| row.try_get::<String, _>(0).ok()))
}

/// The messages sent to `recipient`, newest first.
pub async fn messages_to(db: &Db, recipient: &str) -> Result<Vec<Message>, sqlx::Error> {
    let (sql, values) = build(
        db.backend,
        Query::select()
            .columns([
                Messages::Id,
                Messages::Template,
                Messages::Driver,
                Messages::Recipient,
                Messages::Status,
                Messages::ProviderId,
                Messages::Error,
            ])
            .from(Messages::Table)
            .and_where(Expr::col(Messages::Recipient).eq(recipient))
            .order_by(Messages::Id, Order::Desc)
            .to_owned(),
    );
    bind_values(sqlx::query(&sql), values)
        .fetch_all(&db.pool)
        .await?
        .iter()
        .map(|r| {
            let text = |column: &str| {
                r.try_get::<Option<String>, _>(column)
                    .ok()
                    .flatten()
                    .filter(|s| !s.is_empty())
            };
            Ok(Message {
                id: r.try_get("id")?,
                template: r.get_text("template")?,
                driver: r.get_text("driver")?,
                recipient: r.get_text("recipient")?,
                status: r.get_text("status")?,
                provider_id: text("provider_id"),
                error: text("error"),
            })
        })
        .collect()
}

/// Records what a provider reported of the message it knows as
/// `provider_id`: `delivered` or `failed`. Answers whether one was found.
pub async fn report(
    db: &Db,
    driver: &str,
    provider_id: &str,
    status: &str,
    error: Option<&str>,
) -> Result<bool, sqlx::Error> {
    // Built in its own block: a statement is not held across a wait.
    let (sql, values) = {
        let mut update = Query::update();
        update
            .table(Messages::Table)
            .value(Messages::Status, status)
            .and_where(Expr::col(Messages::Driver).eq(driver))
            .and_where(Expr::col(Messages::ProviderId).eq(provider_id));
        if status == "delivered" {
            update.value(Messages::DeliveredAt, now());
        }
        if let Some(error) = error {
            update.value(Messages::Error, error);
        }
        build(db.backend, update)
    };
    Ok(bind_values(sqlx::query(&sql), values)
        .execute(&db.pool)
        .await?
        .rows_affected()
        > 0)
}
