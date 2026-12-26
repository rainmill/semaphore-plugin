//! Record when a registration was last changed.

use laterite_core::strata::*;

use crate::schema::SemaphoreRegistrations as Registrations;

pub struct Migration;

#[async_trait(?Send)]
impl laterite_core::Migration for Migration {
    fn name(&self) -> &str {
        "0002_add_registration_changed"
    }

    async fn up(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        s.exec(
            Table::alter()
                .table(Registrations::Table)
                .add_column(ColumnDef::new(Registrations::UpdatedAt).text())
                .to_owned(),
        )
        .await
    }

    async fn down(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        s.exec(
            Table::alter()
                .table(Registrations::Table)
                .drop_column(Registrations::UpdatedAt)
                .to_owned(),
        )
        .await
    }
}
