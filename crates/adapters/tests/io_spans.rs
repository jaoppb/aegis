//! The spans around the IO adapters name the program or the URL path and the outcome, and never
//! an argument or a query.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aegis_adapters::{OciRegistry, TokioRunner};
use aegis_application::{Execute, ProcessRequest, Program, Registry, Surroundings};
use aegis_domain::{Image, ImageRef};
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;
use tracing::span::{Attributes, Record};
use tracing::{Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::{LookupSpan, SpanRef};

/// A closed span: its name, level and every field it ended with, as text.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct Closed {
    name: String,
    level: Level,
    fields: Vec<(String, String)>,
}

#[cfg(test)]
#[derive(Default)]
struct Fields(Vec<(String, String)>);

#[cfg(test)]
impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        self.0.retain(|(name, _)| name != field.name());
        self.0.push((field.name().to_owned(), text));
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
struct Spans(Arc<Mutex<Vec<Closed>>>);

#[cfg(test)]
impl<Sub: Subscriber + for<'span> LookupSpan<'span>> Layer<Sub> for Spans {
    fn on_new_span(
        &self,
        attributes: &Attributes<'_>,
        span_id: &tracing::span::Id,
        context: Context<'_, Sub>,
    ) {
        let mut fields = Fields::default();
        attributes.record(&mut fields);
        context
            .span(span_id)
            .unwrap()
            .extensions_mut()
            .insert(fields);
    }

    fn on_record(
        &self,
        span_id: &tracing::span::Id,
        values: &Record<'_>,
        context: Context<'_, Sub>,
    ) {
        let span = context.span(span_id).unwrap();
        let mut extensions = span.extensions_mut();
        values.record(extensions.get_mut::<Fields>().unwrap());
    }

    fn on_close(&self, span_id: tracing::span::Id, context: Context<'_, Sub>) {
        let span = context.span(&span_id).unwrap();
        let fields = span.extensions_mut().remove::<Fields>().unwrap();
        self.0.lock().unwrap().push(Closed {
            name: span.name().to_owned(),
            level: *SpanRef::metadata(&span).level(),
            fields: fields.0,
        });
    }
}

#[cfg(test)]
fn spans_of<Output>(work: impl std::future::Future<Output = Output>) -> Vec<Closed> {
    let spans = Spans::default();
    let subscriber = tracing_subscriber::registry().with(spans.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tracing::subscriber::with_default(subscriber, || runtime.block_on(work));
    spans.0.lock().unwrap().clone()
}

#[cfg(test)]
fn field<'span>(span: &'span Closed, name: &str) -> Option<&'span str> {
    let found = span.fields.iter().find(|(each, _)| each == name);
    found.map(|(_, text)| text.as_str())
}

#[cfg(test)]
async fn run_shell() {
    let request = ProcessRequest::new(Program::new("sh"), Surroundings::everything());
    let request = request
        .arguments(["-c", "exit 3", "SENTINEL"])
        .input("SENTINEL");
    TokioRunner::default()
        .execute(&request, Duration::from_secs(10))
        .await
        .unwrap();
}

#[test]
fn a_process_span_has_the_program_and_the_exit_and_nothing_of_the_arguments() {
    let closed = spans_of(run_shell());
    let span = closed.iter().find(|span| span.name == "process").unwrap();
    assert_eq!(span.level, Level::DEBUG);
    assert_eq!(field(span, "program"), Some("\"sh\""));
    assert_eq!(field(span, "exit"), Some("exit status: 3"));
    let everything = format!("{closed:?}");
    assert!(!everything.contains("SENTINEL"), "{everything}");
}

/// What the fixture registry saw.
#[cfg(test)]
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<String>>>);

#[cfg(test)]
async fn listing(State(seen): State<Seen>, request: Request) -> Response {
    let query = request.uri().query().unwrap_or_default().to_owned();
    seen.0.lock().unwrap().push(query);
    Json(json!({ "name": "team/app", "tags": ["1.0.0"] })).into_response()
}

#[cfg(test)]
async fn list_tags(seen: Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let router = Router::new()
        .route("/v2/{*rest}", get(listing))
        .with_state(seen);
    drop(tokio::spawn(
        async move { axum::serve(listener, router).await },
    ));
    let image = Image::parse(&ImageRef::new(format!("{address}/team/app:1.0.0")).unwrap());
    let registry = OciRegistry::new().unwrap();
    registry.tags(image.unwrap().address()).await.unwrap();
}

#[test]
fn an_http_span_has_the_method_the_path_and_the_status_and_no_query() {
    let seen = Seen::default();
    let closed = spans_of(list_tags(seen.clone()));
    let queries = seen.0.lock().unwrap().clone();
    assert!(queries.iter().any(|query| !query.is_empty()), "{queries:?}");
    let span = closed.iter().find(|span| span.name == "http").unwrap();
    assert_eq!(span.level, Level::DEBUG);
    assert_eq!(field(span, "method"), Some("GET"));
    assert_eq!(field(span, "path"), Some("\"/v2/team/app/tags/list\""));
    assert_eq!(field(span, "status"), Some("200"));
    let names: Vec<&str> = span.fields.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["method", "path", "status"]);
}
