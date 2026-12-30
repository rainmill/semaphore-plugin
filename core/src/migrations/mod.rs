//! Semaphore's schema, as portable one-file migrations. Append new entries at
//! the end; never reorder or rename a shipped one.

laterite_core::migration_set! {
    module_id: "rainmill.semaphore",
    m0001_create_semaphore,
    m0002_add_registration_changed,
    m0003_add_challenge_address,
    m0004_add_challenge_follow_up,
}
