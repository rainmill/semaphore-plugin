# Changelog

## [Unreleased]

### Added

- Templates with their registrations per provider, and a message log.
- `TextDriver`: a provider behind a common interface, registered with `driver`.
- Sending by template through a chain of drivers, with failover.
- Phone codes: `start_code`, `resend_code` and `check_code`.
- An extension point, `rainmill.semaphore.driver`, for a driver from a plugin that
  is not built against this one.
