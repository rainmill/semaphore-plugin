//! Keep what a follow-up needs: the message that carried the code, and the
//! code itself, sealed with the application key.

use laterite_core::strata::*;

use crate::schema::SemaphoreChallenges as Challenges;

pub struct Migration;

#[async_trait(?Send)]
impl laterite_core::Migration for Migration {
    fn name(&self) -> &str {
        "0004_add_challenge_follow_up"
    }

    async fn up(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        s.exec(
            Table::alter()
                .table(Challenges::Table)
                .add_column(ColumnDef::new(Challenges::MessageId).big_integer())
                .to_owned(),
        )
        .await?;
        s.exec(
            Table::alter()
                .table(Challenges::Table)
                .add_column(ColumnDef::new(Challenges::SealedCode).text())
                .to_owned(),
        )
        .await
    }

    async fn down(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        for column in [Challenges::SealedCode, Challenges::MessageId] {
            s.exec(
                Table::alter()
                    .table(Challenges::Table)
                    .drop_column(column)
                    .to_owned(),
            )
            .await?;
        }
        Ok(())
    }
}
