# Semaphore: phone sign-in

A sign-in mechanism, `rainmill.phone`, that proves a phone number with a code sent through [Semaphore](../core/README.md). Whatever hosts sign-in mechanisms offers it once this plugin is installed; it has no settings of its own.

| Call | Send | Answers |
|---|---|---|
| begin | `{ "phone": "+919812345678" }` | A challenge: its `id`, and a `hint` such as `+91 •••••• 5678` |
| begin, to send again | `{ "resend": "<id>" }` | The same challenge, sent through the next provider |
| complete | `{ "id": "<id>", "code": "482913" }` | The person, known by their number |

The identity's `subject` and `phone` are the number in E.164. Which provider carries the code, the wording, the limits and the fallback are Semaphore's.
