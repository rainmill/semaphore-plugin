//! Every function a request handler, a listener or a job calls answers with
//! a future that can cross threads.

use rainmill_semaphore::{
    messages_to, register, report, save_template, template, Purpose, Semaphore,
};

fn sendable<T: Send>(_: T) {}

/// Never run: that it compiles is the test.
#[allow(dead_code)]
fn the_futures_cross_threads(db: &laterite_core::Db, semaphore: &Semaphore) {
    sendable(save_template(db, "c", "n", "b", "en", Purpose::Code));
    sendable(register(db, "c", "d", "r", None, "approved"));
    sendable(template(db, "c"));
    sendable(messages_to(db, "+910000000000"));
    sendable(report(db, "d", "id", "failed", None));
    sendable(semaphore.send("c", "+910000000000", &[]));
    sendable(semaphore.start_code("+910000000000", "sign_in"));
    sendable(semaphore.resend_code("token"));
    sendable(semaphore.check_code("token", "000000"));
}

#[test]
fn the_check_is_compiled() {}
