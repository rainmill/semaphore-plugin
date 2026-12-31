# Changelog

## [Unreleased]

### Added

- Send a test on a template, through the chain or one provider, and
  `send_template` behind it.
- Templates with their registrations per provider, and a message log.
- `TextDriver`: a provider behind a common interface, registered with `driver`.
- Sending by template through a chain of drivers, with failover.
- Phone codes: `start_code`, `resend_code` and `check_code`.
- An extension point, `rainmill.semaphore.driver`, for a driver from a plugin that
  is not built against this one.
- Admin screens under Settings, Text Messages: templates with the providers that
  know each, and the message log.
- `start_code_from` holds one address to ten codes an hour, and `calling_codes`
  limits the countries a code is sent to.
- A code its provider has not reported delivered within `fallback_seconds` goes,
  unchanged, through the next driver; a driver opts in with `reports_delivery`.
