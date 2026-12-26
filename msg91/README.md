# Semaphore: MSG91 driver

Sends [Semaphore](../core/README.md)'s templates as SMS through MSG91. The driver's code is `msg91`.

## Set up

1. In MSG91, create the SMS template with its DLT template id and sender id, and name its variables `VAR1`, `VAR2` in order.
2. In the admin, Settings, Credentials: add an **MSG91** credential with the auth key.
3. Register each Semaphore template with the driver under MSG91's template id:

```rust
register(&db, "rainmill.semaphore.code", "msg91", "64f0c1d2d6fc0512a4567b89", None, "approved").await?;
```

| Semaphore | MSG91 |
|---|---|
| The registration's reference | `template_id` |
| The number, without its plus sign | `mobiles` |
| The values, in order | `VAR1`, `VAR2`, ... |

| Credential field | Holds |
|---|---|
| Auth key | The account's `authkey` |
| Variable prefix | The name the template's variables start with. Blank is `VAR` |

## When MSG91 fails

A refusal or an outage moves the message to the next driver of Semaphore's chain and marks the credential failing in the vault. A message MSG91 accepts and the network later drops is not seen here yet.
