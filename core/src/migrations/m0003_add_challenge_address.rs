//! Record the address a code was asked from, so one address can be held to
//! a number of codes an hour.

use laterite_core::strata::*;

use crate::schema::SemaphoreChallenges as Challenges;

pub struct Migration;

#[async_trait(?Send)]
impl laterite_core::Migration for Migration {
    fn name(&self) -> &str {
        "0003_add_challenge_address"
    }

    async fn up(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        s.exec(
            Table::alter()
                .table(Challenges::Table)
                .add_column(ColumnDef::new(Challenges::Address).string_len(64))
                .to_owned(),
        )
        .await
    }

    async fn down(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        s.exec(
            Table::alter()
                .table(Challenges::Table)
                .drop_column(Challenges::Address)
                .to_owned(),
        )
        .await
    }
}
