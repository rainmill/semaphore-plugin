//! Create the tables: templates, their registrations with providers, the
//! message log and the phone codes. Portable SQL only.

use laterite_core::sea_query::IntoIden;
use laterite_core::strata::*;

use crate::schema::{
    SemaphoreChallenges as Challenges, SemaphoreMessages as Messages,
    SemaphoreRegistrations as Registrations, SemaphoreTemplates as Templates,
};

pub struct Migration;

fn id<T: IntoIden>(column: T) -> ColumnDef {
    ColumnDef::new(column)
        .big_integer()
        .not_null()
        .auto_increment()
        .primary_key()
        .to_owned()
}

#[async_trait(?Send)]
impl laterite_core::Migration for Migration {
    fn name(&self) -> &str {
        "0001_create_semaphore"
    }

    async fn up(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        s.exec(
            Table::create()
                .table(Templates::Table)
                .if_not_exists()
                .col(id(Templates::Id))
                .col(key_col(Templates::Code).not_null().unique_key())
                .col(ColumnDef::new(Templates::Name).text().not_null())
                .col(ColumnDef::new(Templates::Body).text().not_null())
                .col(key_col(Templates::Language).not_null().default("en"))
                .col(key_col(Templates::Purpose).not_null().default("transactional"))
                .col(ColumnDef::new(Templates::CreatedAt).text().not_null())
                .col(ColumnDef::new(Templates::UpdatedAt).text().not_null())
                .to_owned(),
        )
        .await?;
        s.exec(
            Table::create()
                .table(Registrations::Table)
                .if_not_exists()
                .col(id(Registrations::Id))
                .col(ColumnDef::new(Registrations::TemplateId).big_integer().not_null())
                .col(key_col(Registrations::Driver).not_null())
                .col(key_col(Registrations::Reference).not_null())
                .col(key_col(Registrations::Sender))
                .col(key_col(Registrations::State).not_null().default("approved"))
                .col(ColumnDef::new(Registrations::CreatedAt).text().not_null())
                .foreign_key(
                    ForeignKey::create()
                        .from(Registrations::Table, Registrations::TemplateId)
                        .to(Templates::Table, Templates::Id)
                        .on_delete(ForeignKeyAction::Cascade),
                )
                .to_owned(),
        )
        .await?;
        s.exec(
            Index::create()
                .name("semaphore_registrations_template_driver_idx")
                .table(Registrations::Table)
                .col(Registrations::TemplateId)
                .col(Registrations::Driver)
                .unique()
                .to_owned(),
        )
        .await?;
        s.exec(
            Table::create()
                .table(Messages::Table)
                .if_not_exists()
                .col(id(Messages::Id))
                .col(key_col(Messages::Template).not_null())
                .col(key_col(Messages::Driver).not_null())
                .col(key_col(Messages::Recipient).not_null())
                .col(ColumnDef::new(Messages::Body).text().not_null())
                .col(key_col(Messages::Status).not_null())
                .col(key_col(Messages::ProviderId))
                .col(ColumnDef::new(Messages::Error).text())
                .col(key_col(Messages::CreatedAt).not_null())
                .col(key_col(Messages::DeliveredAt))
                .to_owned(),
        )
        .await?;
        s.exec(
            Index::create()
                .name("semaphore_messages_provider_idx")
                .table(Messages::Table)
                .col(Messages::Driver)
                .col(Messages::ProviderId)
                .to_owned(),
        )
        .await?;
        s.exec(
            Table::create()
                .table(Challenges::Table)
                .if_not_exists()
                .col(id(Challenges::Id))
                .col(key_col(Challenges::Token).not_null().unique_key())
                .col(key_col(Challenges::Phone).not_null())
                .col(key_col(Challenges::Purpose).not_null())
                .col(key_col(Challenges::Salt).not_null())
                .col(key_col(Challenges::CodeHash).not_null())
                .col(key_col(Challenges::ExpiresAt).not_null())
                .col(ColumnDef::new(Challenges::Attempts).integer().not_null().default(0))
                .col(ColumnDef::new(Challenges::Sends).integer().not_null().default(0))
                .col(key_col(Challenges::LastSentAt))
                .col(key_col(Challenges::Driver))
                .col(key_col(Challenges::VerifiedAt))
                .col(key_col(Challenges::CreatedAt).not_null())
                .to_owned(),
        )
        .await?;
        s.exec(
            Index::create()
                .name("semaphore_challenges_phone_idx")
                .table(Challenges::Table)
                .col(Challenges::Phone)
                .col(Challenges::CreatedAt)
                .to_owned(),
        )
        .await
    }

    async fn down(&self, s: &mut Schema<'_>) -> CoreResult<()> {
        for table in [
            Challenges::Table.into_iden(),
            Messages::Table.into_iden(),
            Registrations::Table.into_iden(),
            Templates::Table.into_iden(),
        ] {
            s.exec(Table::drop().table(table).if_exists().to_owned()).await?;
        }
        Ok(())
    }
}
