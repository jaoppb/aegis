//! The `OpenAPI` document of every route the controller serves, assembled from the
//! `#[utoipa::path]` annotation beside each handler and the `ToSchema` of the wire types.
//!
//! A new route is documented by annotating its handler and adding its path struct to `paths(...)`
//! below; the coverage check of `just arch-check` fails while a route is missing here.

use aegis_api::version_1::{Problem, ProblemKind};
use utoipa::openapi::extensions::Extensions;
use utoipa::openapi::{RefOr, Schema};
use utoipa::{Modify, OpenApi};

use super::{diff, events, markers, restore, stream, sync, updates, webhook};
use crate::api::{enroll, nodes, server};

/// The routes of the controller, grouped by who calls them with the tags `operator`, `agent` and
/// `webhook`; a route both an agent and an operator may call carries the two tags.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Aegis controller API",
        version = "1",
        description = "The HTTP API of the Aegis controller under `/v1`. Every error is an RFC 9457 problem (`application/problem+json`) with a `kind` of the closed `ProblemKind`; the agent's own API is not documented here."
    ),
    paths(
        server::health,
        super::snapshot,
        super::receive,
        enroll::enroll,
        nodes::remove,
        updates::latest,
        webhook::receive,
        sync::sync_all,
        sync::sync_host,
        diff::diff,
        events::list,
        stream::changes,
        restore::list,
        restore::read,
        restore::restore,
        markers::list,
        markers::clear,
    ),
    components(schemas(Problem, ProblemKind)),
    modifiers(&ExtensibleKinds),
    tags(
        (name = "operator", description = "Called by an operator."),
        (name = "agent", description = "Called by the agent of a host."),
        (name = "webhook", description = "Called by the repository's host, on the webhook listener.")
    )
)]
struct Controller;

/// Declares the kinds of a problem an extensible enum: a release may add one, and a client reads
/// a kind it does not know as `unknown`. A plain `enum` would make `oasdiff` report each new kind
/// as a breaking change of every response.
struct ExtensibleKinds;

impl Modify for ExtensibleKinds {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.iter_mut();
        let kinds = components.filter_map(|each| each.schemas.get_mut("ProblemKind"));
        kinds.for_each(extensible);
    }
}

fn extensible(schema: &mut RefOr<Schema>) {
    let RefOr::T(Schema::Object(kind)) = schema else {
        return;
    };
    let values = kind.enum_values.take().unwrap_or_default();
    let declared = Extensions::builder().add("x-extensible-enum", values);
    kind.extensions = Some(declared.build());
}

/// The `OpenAPI` document of the controller API.
#[must_use]
pub fn controller_document() -> utoipa::openapi::OpenApi {
    Controller::openapi()
}
