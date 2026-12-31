//! Send a test: a template sent to a number an administrator types, through
//! the chain or one provider, with the outcome shown in place.

use std::collections::HashMap;
use std::sync::Arc;

use laterite_admin::axum::extract::{Form, Path};
use laterite_admin::axum::http::{HeaderMap, StatusCode};
use laterite_admin::axum::response::{Html, IntoResponse, Response};
use laterite_admin::axum::routing::get;
use laterite_admin::axum::{Extension, Router};
use laterite_admin::html::Markup;
use laterite_admin::routes::{RouteCtx, Screen, ScreenReg};
use laterite_admin::{AuthenticatedUser, PageHead, Shell};
use laterite_core::t;

use crate::service::{Semaphore, SendFailure};
use crate::store::{self, Template};

/// Sending a template to a number to try it out.
pub const TEST: &str = "rainmill.semaphore.test";

pub(crate) fn screen() -> ScreenReg {
    ScreenReg::new("/tools", TEST, Arc::new(Tools))
}

/// The routes under `/admin/rainmill/semaphore/tools`.
struct Tools;

impl Screen for Tools {
    fn mount(&self, ctx: &RouteCtx) -> Router {
        let (page_cx, send_cx) = (ctx.clone(), ctx.clone());
        Router::new().route(
            "/templates/{id}/test",
            get(
                move |Path(id): Path<i64>, Extension(shell): Extension<Shell>| {
                    let ctx = page_cx.clone();
                    async move { page(&ctx, &shell, id, &HashMap::new(), None).await }
                },
            )
            .post(
                move |Path(id): Path<i64>,
                      Extension(shell): Extension<Shell>,
                      Extension(user): Extension<AuthenticatedUser>,
                      headers: HeaderMap,
                      Form(form): Form<HashMap<String, String>>| {
                    let ctx = send_cx.clone();
                    async move { send(&ctx, &shell, &user, id, &headers, form).await }
                },
            ),
        )
    }
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The highest `{{n}}` in `body`: how many values it takes.
pub(crate) fn placeholders(body: &str) -> usize {
    let mut most = 0;
    let mut rest = body;
    while let Some(at) = rest.find("{{") {
        rest = &rest[at + 2..];
        let Some(end) = rest.find("}}") else { break };
        if let Ok(n) = rest[..end].trim().parse::<usize>() {
            most = most.max(n);
        }
        rest = &rest[end + 2..];
    }
    most.min(20)
}

fn admin_url(ctx: &RouteCtx, path: &str) -> String {
    format!(
        "{}/rainmill/semaphore/{path}",
        ctx.admin_path().trim_end_matches('/')
    )
}

async fn page(
    ctx: &RouteCtx,
    shell: &Shell,
    id: i64,
    form: &HashMap<String, String>,
    outcome: Option<String>,
) -> Response {
    let template = match store::template_by_id(ctx.db(), id).await {
        Ok(Some(t)) => t,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let value = |k: &str| escape(form.get(k).map(String::as_str).unwrap_or(""));
    let field = |name: &str, label: String, control: String, help: Option<String>| {
        let help = help
            .map(|h| format!(r#"<p class="lat-help">{}</p>"#, escape(&h)))
            .unwrap_or_default();
        format!(
            r#"<div class="lat-field"><label class="lat-label" for="{name}">{}</label>{control}{help}</div>"#,
            escape(&label)
        )
    };
    let mut fields = field(
        "to",
        shell.t("Number"),
        format!(
            r#"<input class="lat-input" id="to" name="to" type="tel" required autocomplete="off" placeholder="+919812345678" value="{}">"#,
            value("to")
        ),
        Some(shell.t("With its country code. The message is real and may be charged for.")),
    );
    for n in 1..=placeholders(&template.body) {
        let name = format!("value_{n}");
        fields.push_str(&field(
            &name,
            shell.t("Value for {n}").replace("{n}", &format!("{{{{{n}}}}}")),
            format!(
                r#"<input class="lat-input" id="{name}" name="{name}" autocomplete="off" value="{}">"#,
                value(&name)
            ),
            None,
        ));
    }
    let chosen = form.get("driver").map(String::as_str).unwrap_or("");
    let mut options = format!(
        r#"<option value="">{}</option>"#,
        escape(&shell.t("The chain: whichever provider takes it first"))
    );
    for (code, label) in Semaphore::new(ctx).drivers() {
        let selected = if code == chosen { " selected" } else { "" };
        let unregistered = if template.registrations.iter().any(|r| r.driver == code) {
            String::new()
        } else {
            format!(" ({})", shell.t("not registered"))
        };
        options.push_str(&format!(
            r#"<option value="{}"{selected}>{}{}</option>"#,
            escape(&code),
            escape(&shell.tt(&label)),
            escape(&unregistered)
        ));
    }
    fields.push_str(&field(
        "driver",
        shell.t("Provider"),
        format!(r#"<select class="lat-input" id="driver" name="driver">{options}</select>"#),
        None,
    ));
    let action = admin_url(ctx, &format!("tools/templates/{id}/test"));
    let body = format!(
        r##"<div class="lat-card"><h2 class="lat-section-title">{wording_label}</h2><p class="lat-note" style="white-space:pre-wrap">{wording}</p></div><div class="lat-card"><form method="post" action="{action}" hx-post="{action}" hx-target="#semaphore-test-outcome" hx-swap="innerHTML" hx-disabled-elt="find button[type='submit']"><input type="hidden" name="_csrf" value="{csrf}">{fields}<div class="lat-actions"><button class="lat-btn lat-btn--primary" type="submit">{send}</button></div></form><div id="semaphore-test-outcome" aria-live="polite">{outcome}</div></div>"##,
        wording_label = escape(&shell.t("Wording")),
        wording = escape(&template.body),
        action = escape(&action),
        csrf = escape(shell.csrf_token()),
        send = escape(&shell.t("Send")),
        outcome = outcome.unwrap_or_default(),
    );
    shell.page_with(
        PageHead::new(laterite_core::Text::dynamic(format!(
            "{}: {}",
            shell.t("Send a test"),
            template.name
        )))
        .back(
            t!("Back"),
            admin_url(ctx, &format!("text-templates/{id}/edit")),
        ),
        Markup::raw_unchecked(body),
    )
}

/// What happened, as the alert shown under the form.
fn outcome_html(ctx: &RouteCtx, shell: &Shell, result: &Result<(String, i64), String>) -> String {
    match result {
        Ok((driver, message)) => format!(
            r#"<div class="lat-alert lat-alert--ok">{} <a href="{}">{}</a></div>"#,
            escape(
                &shell
                    .t("Sent through {driver}.")
                    .replace("{driver}", driver)
            ),
            escape(&admin_url(ctx, "text-messages")),
            escape(
                &shell
                    .t("Message {id} in the log")
                    .replace("{id}", &message.to_string())
            ),
        ),
        Err(why) => format!(r#"<div class="lat-alert">{}</div>"#, escape(why)),
    }
}

async fn send(
    ctx: &RouteCtx,
    shell: &Shell,
    user: &AuthenticatedUser,
    id: i64,
    headers: &HeaderMap,
    form: HashMap<String, String>,
) -> Response {
    let template: Template = match store::template_by_id(ctx.db(), id).await {
        Ok(Some(t)) => t,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let values: Vec<String> = (1..=placeholders(&template.body))
        .map(|n| form.get(&format!("value_{n}")).cloned().unwrap_or_default())
        .collect();
    let to = form.get("to").map(String::as_str).unwrap_or("");
    let driver = form
        .get("driver")
        .map(String::as_str)
        .filter(|d| !d.is_empty());
    let semaphore = Semaphore::installed().unwrap_or_else(|| Semaphore::new(ctx));
    let result = match semaphore
        .send_template(&template, to, &values, driver)
        .await
    {
        Ok(delivery) => {
            ctx.audit(
                user,
                "rainmill.semaphore.test",
                Some("semaphore_templates"),
                Some(&id.to_string()),
                Some(&template.code),
                Some(&format!("{} to {}", delivery.driver, crate::masked(to))),
            )
            .await;
            let label = semaphore
                .drivers()
                .into_iter()
                .find(|(code, _)| *code == delivery.driver)
                .map_or_else(
                    || shell.t("the log, as Semaphore is in sandbox mode"),
                    |(_, label)| shell.tt(&label),
                );
            Ok((label, delivery.message_id))
        }
        Err(SendFailure::BadNumber(_)) => {
            Err(shell.t("That is not a phone number with its country code, such as +919812345678."))
        }
        Err(SendFailure::Exhausted(tried)) if tried.is_empty() => Err(shell.t(
            "No provider could send it: register the template with one, and set its credential.",
        )),
        Err(e) => Err(e.to_string()),
    };
    let html = outcome_html(ctx, shell, &result);
    if headers.contains_key("hx-request") {
        Html(html).into_response()
    } else {
        page(ctx, shell, id, &form, Some(html)).await
    }
}

#[cfg(test)]
mod tests {
    use super::placeholders;

    #[test]
    fn placeholders_count_to_the_highest() {
        assert_eq!(placeholders("No values."), 0);
        assert_eq!(placeholders("{{1}} is your code, for {{2}} minutes."), 2);
        assert_eq!(placeholders("{{2}} then {{1}}, {{ 3 }} and {{x}}"), 3);
    }
}
