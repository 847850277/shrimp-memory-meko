pub mod showcase;
use crate::{domain::PromptRun, service::Engine, web};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, State},
    http::{Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
type ApiResult<T> = Result<Json<T>, ApiError>;
pub struct ApiError(anyhow::Error);
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        tracing::warn!(error=%self.0,"API operation failed");
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error":"upstream operation failed; evidence not acknowledged"})),
        )
            .into_response()
    }
}
async fn authorize(
    State(engine): State<Arc<Engine>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if let Some(token) = &engine.store.config.ingest_token {
        let supplied = request
            .headers()
            .get("authorization")
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .unwrap_or("");
        let different = supplied.len() != token.len()
            || supplied
                .bytes()
                .zip(token.bytes())
                .fold(0u8, |a, (x, y)| a | (x ^ y))
                != 0;
        if different {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"authentication required"})),
            )
                .into_response();
        }
    }
    next.run(request).await
}
pub fn router(engine: Arc<Engine>) -> Router {
    let api = Router::new()
        .route("/api/v1/prompt-runs", post(ingest))
        .route("/api/v1/projects", get(projects))
        .route("/api/v1/projects/{project}/tree", get(tree))
        .route("/api/v1/projects/{project}/runs/{run_id}", get(source))
        .route_layer(middleware::from_fn_with_state(engine.clone(), authorize));
    Router::new()
        .merge(api)
        .route(
            "/health",
            get(|| async {
                Json(json!({"status":"ok","service":"shrimp-memory-meko","health_kind":"liveness"}))
            }),
        )
        .route("/", get(web::ui))
        .route("/ui", get(web::ui))
        .route("/ui/", get(web::ui))
        .layer(DefaultBodyLimit::max(2_000_000))
        .with_state(engine)
}
async fn ingest(State(engine): State<Arc<Engine>>, Json(run): Json<PromptRun>) -> Response {
    if run.validate().is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid prompt run"})),
        )
            .into_response();
    }
    // Raw ingestion does not wait for an LLM batch; only the two workers share a project lock.
    match engine.store.ingest(&run).await {
        Ok(source) => {
            engine.wake.notify_one();
            (StatusCode::ACCEPTED,Json(json!({"run_id":run.run_id,"conversation_id":source.conversation_id,"message_id":source.message_id,"writer_agent_id":source.writer_agent_id}))).into_response()
        }
        Err(e) => ApiError(e).into_response(),
    }
}
async fn projects(State(engine): State<Arc<Engine>>) -> ApiResult<Value> {
    Ok(Json(json!({"projects":engine.store.projects().await?})))
}
async fn tree(State(engine): State<Arc<Engine>>, Path(project): Path<String>) -> ApiResult<Value> {
    let mut topics: BTreeMap<String, Value> = BTreeMap::new();
    for card in engine.store.cards(&project).await? {
        let t=topics.entry(card.card.topic_key.clone()).or_insert_with(||json!({"topic_key":card.card.topic_key,"topic_title":if card.card.topic_title.is_empty(){"未归类"}else{&card.card.topic_title},"cards":[]}));
        t["cards"]
            .as_array_mut()
            .expect("array")
            .push(serde_json::to_value(card).map_err(anyhow::Error::from)?);
    }
    Ok(Json(
        json!({"project":project,"topics":topics.into_values().collect::<Vec<_>>()}),
    ))
}
async fn source(
    State(engine): State<Arc<Engine>>,
    Path((project, id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    Ok(match engine.store.source_run(&project, &id).await? {
        Some(run) => Json(run).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"run not found"})),
        )
            .into_response(),
    })
}
