# Semaphore: WhatsApp driver

Sends [Semaphore](../core/README.md)'s templates through the WhatsApp plugin. The driver's code is `rainmill.whatsapp`.

A template is registered with the driver under the name of an approved WhatsApp template, in the template's language:

```rust
register(&db, "rainmill.semaphore.code", "rainmill.whatsapp", "acme_login_code", None, "approved").await?;
```

| Semaphore | WhatsApp |
|---|---|
| The registration's reference | The template's name |
| The template's language | The template's language |
| The values, in order | The body's values, as many as the WhatsApp template takes |
| The first value, for a code | The button's value too, where the template has a copy-code button |

The message is queued by the WhatsApp plugin and sent by its worker. One it gives up on is marked failed in Semaphore's log. The credential is the WhatsApp plugin's own; this driver keeps none.
