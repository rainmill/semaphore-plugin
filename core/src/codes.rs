//! Phone codes: a short code sent to a number and typed back.
//!
//! The code is kept as a salted digest, runs out, may be tried a few times
//! and resent after a wait that grows. The client holds a token naming the
//! challenge, so a code typed on another device proves nothing.

use chrono::{DateTime, Duration, Utc};
use laterite_core::query::{bind_values, build};
use laterite_core::sea_query::{Expr, Func, Query};
use laterite_core::sqlx::{self, Row};
use laterite_core::AnyRowExt;
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::schema::SemaphoreChallenges as Challenges;
use crate::service::{e164, Semaphore, SendFailure};
use crate::store;

/// How long a code can be typed back.
pub const TTL_MINUTES: i64 = 10;
/// How many wrong codes a challenge takes.
pub const MAX_ATTEMPTS: i32 = 5;
/// How many times one challenge's code is sent.
pub const MAX_SENDS: i32 = 4;
/// The wait before the first resend; it doubles with each.
pub const RESEND_SECONDS: i64 = 30;
/// How many challenges one number may start in an hour.
pub const MAX_AN_HOUR: i64 = 5;
/// How many challenges one address may start in an hour, for any numbers.
pub const MAX_FROM_ADDRESS: i64 = 10;
/// The code every challenge has while the sandbox is on.
pub const SANDBOX_CODE: &str = "000000";

/// Why a code was not sent or not accepted.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CodeError {
    /// The number is not one a code can be sent to.
    #[error("that is not a phone number with its country code")]
    BadNumber,
    /// Codes are not sent to numbers in that country.
    #[error("codes are not sent to numbers in that country")]
    NotAllowed,
    /// Too many codes were asked for this number. Wait this many seconds.
    #[error("too many codes were asked for; wait {0} seconds")]
    TooSoon(i64),
    /// No challenge has that token, or it has run out or been used.
    #[error("that code has run out; ask for a new one")]
    Expired,
    /// The code is wrong. This many tries are left.
    #[error("that code is not right")]
    Wrong(i32),
    /// Too many wrong codes: the challenge is spent.
    #[error("too many wrong codes; ask for a new one")]
    Spent,
    /// The code could not be sent.
    #[error(transparent)]
    Send(#[from] SendFailure),
    /// The challenge could not be read or written.
    #[error(transparent)]
    Store(#[from] sqlx::Error),
}

/// A code on its way to a number.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Started {
    /// What names the challenge when the code is typed back.
    pub token: String,
    /// Where the code went, masked: `+91 •••••• 4780`.
    pub hint: String,
    /// The driver that took it.
    pub driver: String,
    /// Its line in the message log.
    pub message_id: i64,
    /// Seconds until the code runs out.
    pub expires_in: i64,
    /// Seconds until it may be sent again.
    pub resend_in: i64,
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buffer);
    buffer.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_code() -> String {
    // Drawn without bias: a draw past the last whole run of a million is
    // thrown away.
    loop {
        let draw = rand::rngs::OsRng.next_u32();
        if draw < 4_294_000_000 {
            return format!("{:06}", draw % 1_000_000);
        }
    }
}

fn digest(salt: &str, code: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(b":");
    hasher.update(code.trim().as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A number with all but its country code and last four digits hidden.
pub fn masked(phone: &str) -> String {
    let digits: Vec<char> = phone.trim_start_matches('+').chars().collect();
    if digits.len() < 8 {
        return "•".repeat(digits.len());
    }
    let head: String = digits[..2].iter().collect();
    let tail: String = digits[digits.len() - 4..].iter().collect();
    format!("+{head} {} {tail}", "•".repeat(digits.len() - 6))
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn read(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Seconds a challenge sent `sends` times waits before the next send.
fn wait_after(sends: i32) -> i64 {
    RESEND_SECONDS << (sends.clamp(1, 6) - 1)
}

impl Semaphore {
    /// The template codes are sent with.
    fn code_template(&self) -> &str {
        &self.config.code_template
    }

    /// Sends a new code to `phone` for `purpose` (`sign_in`, say).
    pub async fn start_code(&self, phone: &str, purpose: &str) -> Result<Started, CodeError> {
        self.start_code_from(phone, purpose, None).await
    }

    /// [`start_code`](Self::start_code) for a request from `address`, which
    /// is held to [`MAX_FROM_ADDRESS`] codes an hour whatever numbers it
    /// names: the guard against one caller running up the bill.
    pub async fn start_code_from(
        &self,
        phone: &str,
        purpose: &str,
        address: Option<&str>,
    ) -> Result<Started, CodeError> {
        let phone = e164(phone).ok_or(CodeError::BadNumber)?;
        let allowed = &self.config.calling_codes;
        if !allowed.is_empty()
            && !allowed
                .iter()
                .any(|code| phone.starts_with(&format!("+{}", code.trim_start_matches('+'))))
        {
            return Err(CodeError::NotAllowed);
        }
        let db = self.ctx.db();
        let now = Utc::now();
        let since = stamp(now - Duration::hours(1));
        // A number is sent only so many codes an hour, whoever asks; an
        // address asks for only so many, whatever the numbers.
        let mut limits = vec![(Challenges::Phone, phone.clone(), MAX_AN_HOUR)];
        if let Some(address) = address {
            limits.push((Challenges::Address, address.to_string(), MAX_FROM_ADDRESS));
        }
        for (column, value, max) in limits {
            let (sql, values) = build(
                db.backend,
                Query::select()
                    .expr(Func::count(Expr::col(Challenges::Id)))
                    .from(Challenges::Table)
                    .and_where(Expr::col(column).eq(value))
                    .and_where(Expr::col(Challenges::CreatedAt).gt(since.as_str()))
                    .to_owned(),
            );
            let recent: i64 = bind_values(sqlx::query(&sql), values)
                .fetch_one(&db.pool)
                .await?
                .try_get(0)?;
            if recent >= max {
                return Err(CodeError::TooSoon(3600));
            }
        }
        let template = store::template(db, self.code_template())
            .await?
            .ok_or_else(|| SendFailure::UnknownTemplate(self.code_template().to_string()))?;
        let code = match self.config.sandbox {
            true => SANDBOX_CODE.to_string(),
            false => random_code(),
        };
        let values = [code.clone(), TTL_MINUTES.to_string()];
        let delivery = self.send_through(&template, &phone, &values, None).await?;
        let token = random_hex(24);
        let salt = random_hex(8);
        let (sql, values) = build(
            db.backend,
            Query::insert()
                .into_table(Challenges::Table)
                .columns([
                    Challenges::Token,
                    Challenges::Phone,
                    Challenges::Purpose,
                    Challenges::Salt,
                    Challenges::CodeHash,
                    Challenges::ExpiresAt,
                    Challenges::Sends,
                    Challenges::LastSentAt,
                    Challenges::Driver,
                    Challenges::CreatedAt,
                    Challenges::Address,
                    Challenges::MessageId,
                    Challenges::SealedCode,
                ])
                .values_panic([
                    token.clone().into(),
                    phone.clone().into(),
                    purpose.into(),
                    salt.clone().into(),
                    digest(&salt, &code).into(),
                    stamp(now + Duration::minutes(TTL_MINUTES)).into(),
                    1.into(),
                    stamp(now).into(),
                    delivery.driver.clone().into(),
                    stamp(now).into(),
                    address.map(str::to_string).into(),
                    delivery.message_id.into(),
                    self.seal(&token, &code).into(),
                ])
                .to_owned(),
        );
        bind_values(sqlx::query(&sql), values)
            .execute(&db.pool)
            .await?;
        self.follow_later(&token, &delivery).await;
        Ok(Started {
            token,
            hint: masked(&phone),
            message_id: delivery.message_id,
            driver: delivery.driver,
            expires_in: TTL_MINUTES * 60,
            resend_in: wait_after(1),
        })
    }

    /// Sends a challenge's code again, through the next driver of the chain
    /// after the one that last took it: a person who asks again was not
    /// reached. A new code is drawn, since the old one is not kept.
    pub async fn resend_code(&self, token: &str) -> Result<Started, CodeError> {
        let db = self.ctx.db();
        let now = Utc::now();
        let (sql, values) = build(
            db.backend,
            Query::select()
                .columns([
                    Challenges::Phone,
                    Challenges::ExpiresAt,
                    Challenges::Sends,
                    Challenges::LastSentAt,
                    Challenges::Driver,
                    Challenges::VerifiedAt,
                ])
                .from(Challenges::Table)
                .and_where(Expr::col(Challenges::Token).eq(token))
                .to_owned(),
        );
        let row = bind_values(sqlx::query(&sql), values)
            .fetch_optional(&db.pool)
            .await?
            .ok_or(CodeError::Expired)?;
        let verified: Option<String> = row.try_get("verified_at").ok().flatten();
        let live = read(&row.get_text("expires_at")?).is_some_and(|at| at > now);
        if !live || verified.is_some_and(|v| !v.is_empty()) {
            return Err(CodeError::Expired);
        }
        let sends: i32 = row.try_get("sends")?;
        if sends >= MAX_SENDS {
            return Err(CodeError::TooSoon(3600));
        }
        let last = row
            .try_get::<Option<String>, _>("last_sent_at")
            .ok()
            .flatten()
            .and_then(|at| read(&at))
            .unwrap_or(now);
        let left = wait_after(sends) - (now - last).num_seconds();
        if left > 0 {
            return Err(CodeError::TooSoon(left));
        }
        let phone = row.get_text("phone")?;
        let last_driver: Option<String> = row.try_get("driver").ok().flatten();
        let template = store::template(db, self.code_template())
            .await?
            .ok_or_else(|| SendFailure::UnknownTemplate(self.code_template().to_string()))?;
        let code = match self.config.sandbox {
            true => SANDBOX_CODE.to_string(),
            false => random_code(),
        };
        let values = [code.clone(), TTL_MINUTES.to_string()];
        // The next way first; when there is none, the same way again.
        let delivery = match self
            .send_through(&template, &phone, &values, last_driver.as_deref())
            .await
        {
            Ok(delivery) => delivery,
            Err(SendFailure::Exhausted(tried)) if tried.is_empty() => {
                self.send_through(&template, &phone, &values, None).await?
            }
            Err(other) => return Err(other.into()),
        };
        let salt = random_hex(8);
        let (sql, values) = build(
            db.backend,
            Query::update()
                .table(Challenges::Table)
                .value(Challenges::Salt, salt.clone())
                .value(Challenges::CodeHash, digest(&salt, &code))
                .value(Challenges::Attempts, 0)
                .value(Challenges::Sends, sends + 1)
                .value(Challenges::LastSentAt, stamp(now))
                .value(Challenges::Driver, delivery.driver.clone())
                .value(Challenges::MessageId, delivery.message_id)
                .value(Challenges::SealedCode, self.seal(token, &code))
                .and_where(Expr::col(Challenges::Token).eq(token))
                .to_owned(),
        );
        bind_values(sqlx::query(&sql), values)
            .execute(&db.pool)
            .await?;
        self.follow_later(token, &delivery).await;
        Ok(Started {
            token: token.to_string(),
            hint: masked(&phone),
            message_id: delivery.message_id,
            driver: delivery.driver,
            expires_in: (read(&row.get_text("expires_at")?).unwrap_or(now) - now).num_seconds(),
            resend_in: wait_after(sends + 1),
        })
    }

    /// Checks the code typed for the challenge `token`. The number it was
    /// sent to is the answer: that number is proved, once.
    pub async fn check_code(&self, token: &str, code: &str) -> Result<String, CodeError> {
        let db = self.ctx.db();
        let now = Utc::now();
        // A try is counted before the code is looked at, in one statement,
        // so tries made at once cannot each read the count before it moves.
        let (sql, values) = build(
            db.backend,
            Query::update()
                .table(Challenges::Table)
                .value(Challenges::Attempts, Expr::col(Challenges::Attempts).add(1))
                .and_where(Expr::col(Challenges::Token).eq(token))
                .and_where(Expr::col(Challenges::Attempts).lt(MAX_ATTEMPTS))
                .and_where(Expr::col(Challenges::VerifiedAt).is_null())
                .and_where(Expr::col(Challenges::ExpiresAt).gt(stamp(now)))
                .to_owned(),
        );
        let counted = bind_values(sqlx::query(&sql), values)
            .execute(&db.pool)
            .await?
            .rows_affected();
        let (sql, values) = build(
            db.backend,
            Query::select()
                .columns([
                    Challenges::Phone,
                    Challenges::Salt,
                    Challenges::CodeHash,
                    Challenges::Attempts,
                    Challenges::ExpiresAt,
                    Challenges::VerifiedAt,
                ])
                .from(Challenges::Table)
                .and_where(Expr::col(Challenges::Token).eq(token))
                .to_owned(),
        );
        let row = bind_values(sqlx::query(&sql), values)
            .fetch_optional(&db.pool)
            .await?
            .ok_or(CodeError::Expired)?;
        let attempts: i32 = row.try_get("attempts")?;
        if counted == 0 {
            let verified: Option<String> = row.try_get("verified_at").ok().flatten();
            let live = read(&row.get_text("expires_at")?).is_some_and(|at| at > now);
            return Err(match (live, verified.is_some_and(|v| !v.is_empty())) {
                (true, false) if attempts >= MAX_ATTEMPTS => CodeError::Spent,
                _ => CodeError::Expired,
            });
        }
        if digest(&row.get_text("salt")?, code) != row.get_text("code_hash")? {
            return Err(match MAX_ATTEMPTS - attempts {
                left if left > 0 => CodeError::Wrong(left),
                _ => CodeError::Spent,
            });
        }
        // Proved once: a second use of the same code finds it taken.
        let (sql, values) = build(
            db.backend,
            Query::update()
                .table(Challenges::Table)
                .value(Challenges::VerifiedAt, stamp(now))
                .and_where(Expr::col(Challenges::Token).eq(token))
                .and_where(Expr::col(Challenges::VerifiedAt).is_null())
                .to_owned(),
        );
        let taken = bind_values(sqlx::query(&sql), values)
            .execute(&db.pool)
            .await?
            .rows_affected();
        if taken == 0 {
            return Err(CodeError::Expired);
        }
        Ok(row.get_text("phone")?)
    }
}

/// What a sealed code is kept for, which no other sealed value shares.
const SEALED_FOR: &str = "rainmill.semaphore.code";

/// Looks at a code some seconds after it was sent: unless its provider has
/// reported it delivered, the same code goes through the next driver.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct FollowUp {
    token: String,
    message_id: i64,
}

#[laterite_core::strata::async_trait]
impl laterite_core::queue::Job for FollowUp {
    const NAME: &'static str = "rainmill.semaphore::follow_up";

    async fn run(
        &self,
        _cx: &laterite_core::queue::JobCx,
    ) -> Result<(), laterite_core::queue::JobError> {
        let Some(semaphore) = Semaphore::installed() else {
            return Ok(());
        };
        semaphore
            .follow_up(&self.token, self.message_id)
            .await
            .map_err(laterite_core::queue::JobError::fail)
    }

    fn tries(&self) -> u32 {
        1
    }
}

impl Semaphore {
    /// The code sealed with the application key, tied to its challenge.
    fn seal(&self, token: &str, code: &str) -> Option<String> {
        self.ctx
            .crypt()
            .encrypt(SEALED_FOR, token.as_bytes(), code.as_bytes())
            .ok()
    }

    /// Queues a follow-up of the code `delivery` carried, when its driver
    /// reports deliveries and a wait is set.
    async fn follow_later(&self, token: &str, delivery: &crate::Delivery) {
        let seconds = self.config.fallback_seconds;
        if seconds == 0 || self.config.sandbox || !self.reports_delivery(&delivery.driver) {
            return;
        }
        let job = FollowUp {
            token: token.to_string(),
            message_id: delivery.message_id,
        };
        let wait = std::time::Duration::from_secs(seconds);
        if let Err(e) = self.ctx.queue().push_in(&job, wait).await {
            tracing::warn!(error = %e, "a code's follow-up could not be queued");
        }
    }

    /// Sends the code of the challenge `token` through the next driver when
    /// the message `message_id` carried it and is still not delivered.
    /// Nothing happens once the code is used or run out, once a later send
    /// took over, or when no driver follows.
    pub async fn follow_up(&self, token: &str, message_id: i64) -> Result<(), CodeError> {
        let db = self.ctx.db();
        let now = Utc::now();
        let (sql, values) = build(
            db.backend,
            Query::select()
                .columns([
                    Challenges::Phone,
                    Challenges::ExpiresAt,
                    Challenges::VerifiedAt,
                    Challenges::MessageId,
                    Challenges::SealedCode,
                    Challenges::Driver,
                    Challenges::Sends,
                ])
                .from(Challenges::Table)
                .and_where(Expr::col(Challenges::Token).eq(token))
                .to_owned(),
        );
        let Some(row) = bind_values(sqlx::query(&sql), values)
            .fetch_optional(&db.pool)
            .await?
        else {
            return Ok(());
        };
        let verified: Option<String> = row.try_get("verified_at").ok().flatten();
        let live = read(&row.get_text("expires_at")?).is_some_and(|at| at > now);
        let current: Option<i64> = row.try_get("message_id").ok().flatten();
        if !live || verified.is_some_and(|v| !v.is_empty()) || current != Some(message_id) {
            return Ok(());
        }
        if store::status_of(db, message_id).await?.as_deref() == Some("delivered") {
            return Ok(());
        }
        let sealed: Option<String> = row.try_get("sealed_code").ok().flatten();
        let Some(code) = sealed
            .and_then(|sealed| {
                self.ctx
                    .crypt()
                    .decrypt(SEALED_FOR, token.as_bytes(), &sealed)
                    .ok()
            })
            .and_then(|plain| String::from_utf8(plain).ok())
        else {
            return Ok(());
        };
        let phone = row.get_text("phone")?;
        let driver: Option<String> = row.try_get("driver").ok().flatten();
        let sends: i32 = row.try_get("sends")?;
        let template = store::template(db, self.code_template())
            .await?
            .ok_or_else(|| SendFailure::UnknownTemplate(self.code_template().to_string()))?;
        let values = [code, TTL_MINUTES.to_string()];
        let delivery = match self
            .send_through(&template, &phone, &values, driver.as_deref())
            .await
        {
            Ok(delivery) => delivery,
            // The last driver of the chain: nothing follows it.
            Err(SendFailure::Exhausted(tried)) if tried.is_empty() => return Ok(()),
            Err(other) => return Err(other.into()),
        };
        let (sql, values) = build(
            db.backend,
            Query::update()
                .table(Challenges::Table)
                .value(Challenges::Sends, sends + 1)
                .value(Challenges::LastSentAt, stamp(now))
                .value(Challenges::Driver, delivery.driver.clone())
                .value(Challenges::MessageId, delivery.message_id)
                .and_where(Expr::col(Challenges::Token).eq(token))
                .and_where(Expr::col(Challenges::MessageId).eq(message_id))
                .to_owned(),
        );
        bind_values(sqlx::query(&sql), values)
            .execute(&db.pool)
            .await?;
        self.follow_later(token, &delivery).await;
        Ok(())
    }
}
