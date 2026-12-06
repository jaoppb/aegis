//! The webhook resource: a forge or a script tells the controller that the repository changed, so
//! it looks at it now instead of at the next poll.

/// The route that takes a webhook, served on the controller's separate webhook listener and never
/// on the tailnet API.
///
/// `POST` takes any body signed with the shared secret in `X-Hub-Signature-256: sha256=<hex>`, the
/// HMAC-SHA256 of the raw body. With `X-GitHub-Event: push` only a push to the followed branch
/// counts. Statuses: `200` a GitHub `ping`, `202` the webhook was accepted (the controller looks
/// at the repository now) or ignored (another event or branch), `400` a push body that is not
/// JSON with a `ref`, `401` the signature is missing or wrong, `413` the body is over
/// [`MAX_WEBHOOK_BYTES`].
pub const WEBHOOKS_PATH: &str = "/v1/webhooks";

/// The most bytes of a webhook body the controller reads.
pub const MAX_WEBHOOK_BYTES: usize = 1024 * 1024;

/// The header that carries the signature, `sha256=` and the hex HMAC-SHA256 of the body.
pub const SIGNATURE_HEADER: &str = "x-hub-signature-256";

/// The header GitHub names the kind of event with.
pub const EVENT_HEADER: &str = "x-github-event";
