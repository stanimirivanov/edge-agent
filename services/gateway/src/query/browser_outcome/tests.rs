use super::super::ProjectorClient;
use axum::{Router, http::StatusCode, routing::get};
use edgeagent_contracts::research::{
    AbstentionReason, EvidenceRef, RankedCandidate, ResearchAbstention, ResearchArtifact,
    ResearchRecord, ResearchRequest, Unavailable,
};
use serde_json::{Value, json};
use std::time::Duration;

const SCOPE: &str = "private-scope";
const ID: &str = "request.1";
const STATUS_PATH: &str = "/internal/v1/research-requests/private-scope/request.1";
const OUTCOME_PATH: &str = "/internal/v1/research-requests/private-scope/request.1/outcome";
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct Projector {
    client: ProjectorClient,
    task: tokio::task::JoinHandle<()>,
}

impl Projector {
    async fn serve(outcome: (StatusCode, Vec<u8>), status: (StatusCode, Vec<u8>)) -> Result<Self> {
        let router = Router::new()
            .route(OUTCOME_PATH, get(move || reply(outcome.clone())))
            .route(STATUS_PATH, get(move || reply(status.clone())));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let client = ProjectorClient::new(&format!("http://{}", listener.local_addr()?))?;
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self { client, task })
    }

    async fn outcome(status: StatusCode, bytes: Vec<u8>) -> Result<Self> {
        Self::serve((status, bytes), (StatusCode::INTERNAL_SERVER_ERROR, vec![])).await
    }
}

impl Drop for Projector {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn reply((status, bytes): (StatusCode, Vec<u8>)) -> impl axum::response::IntoResponse {
    (status, [("content-type", "application/json")], bytes)
}

fn request(decision_at_ms: i64) -> ResearchRequest {
    ResearchRequest {
        request_id: ID.into(),
        scope: SCOPE.into(),
        implementation: "ab".repeat(32),
        configuration: "cd".repeat(32),
        decision_at_ms,
        lookback_sessions: 20,
        instruments: vec!["EXAMPLE".into()],
    }
}

#[tokio::test]
async fn projects_only_abstention_fields_and_binds_the_exact_owner_subject() -> Result {
    let abstention = ResearchRecord::Abstention(ResearchAbstention {
        request: request(123),
        reason: AbstentionReason::InsufficientHistory,
    });
    let projector = Projector::outcome(StatusCode::OK, abstention.canonical_bytes()?).await?;
    let outcome = projector.client.browser_outcome(SCOPE, ID).await?;
    assert_eq!(outcome.status, StatusCode::OK);
    assert_eq!(
        outcome.body,
        json!({"status":"abstained","request_id":ID,"decision_at_ms":123,"reason":"insufficient_history"})
    );
    assert_eq!(
        serde_json::to_value(outcome.subject)?,
        json!({"kind":"abstention","request_id":ID,"digest":"72f0c9b875f2a595296beaae5570530b12a3910387eea363c7e9fca9a71b1a3d"})
    );
    Ok(())
}

fn artifact(score_ppm: i64, expires_at_ms: i64) -> ResearchRecord {
    ResearchRecord::Artifact(ResearchArtifact {
        request: request(123),
        ranking: vec![RankedCandidate {
            instrument: "EXAMPLE".into(),
            score_ppm,
        }],
        evidence: vec![EvidenceRef {
            instrument: "EXAMPLE".into(),
            digest: "ef".repeat(32),
            available_at_ms: 120,
        }],
        expires_at_ms,
        explanation: "internal-owner-description".into(),
        scenarios: Unavailable::NotQualified,
    })
}

#[tokio::test]
async fn projects_only_artifact_fields_with_the_exact_record_digest_and_browser_safe_integers()
-> Result {
    const DIGEST: &str = "5e96199993b1c6691ecc1cc32e161cf0d866b2afa069fede7c736ba1e08e45a1";
    let score = -9_007_199_254_740_991_i64;
    let expiry = 9_007_199_254_740_991_i64;
    let projector =
        Projector::outcome(StatusCode::OK, artifact(score, expiry).canonical_bytes()?).await?;
    let outcome = projector.client.browser_outcome(SCOPE, ID).await?;
    assert_eq!(outcome.status, StatusCode::OK);
    assert_eq!(
        outcome.body,
        json!({
            "status":"artifact",
            "request_id":ID,
            "artifact_digest":DIGEST,
            "decision_at_ms":123,
            "expires_at_ms":expiry,
            "ranking":[{"instrument":"EXAMPLE","score_ppm":score}],
            "evidence":[{"instrument":"EXAMPLE","digest":"ef".repeat(32),"available_at_ms":120}],
        })
    );
    assert_eq!(
        serde_json::to_value(outcome.subject)?,
        json!({"kind":"artifact","request_id":ID,"digest":DIGEST})
    );

    for (score, expiry) in [(score - 1, expiry), (0, expiry + 1)] {
        let projector =
            Projector::outcome(StatusCode::OK, artifact(score, expiry).canonical_bytes()?).await?;
        assert!(projector.client.browser_outcome(SCOPE, ID).await.is_err());
    }

    let projector = Projector::outcome(StatusCode::OK, artifact(0, 124).canonical_bytes()?).await?;
    let outcome = projector.client.browser_outcome(SCOPE, ID).await?;
    outcome.ensure_fresh(|| Some(Duration::from_millis(123)))?;
    assert!(
        outcome
            .ensure_fresh(|| Some(Duration::from_millis(124)))
            .is_err()
    );
    assert!(outcome.ensure_fresh(|| None).is_err());
    Ok(())
}

#[tokio::test]
async fn closes_only_on_matching_lifecycle_metadata_and_binds_the_exact_fact() -> Result {
    let view = json!({
        "scope": SCOPE,
        "request_id": ID,
        "projection_revision": 3,
        "status": "corrected",
        "applied_delivery_key": "owner-event",
        "decision": "ef".repeat(32),
        "lifecycle": {
            "scope": SCOPE,
            "request_id": ID,
            "artifact": "be".repeat(32),
            "revision": 1,
            "effective_at_ms": 250,
            "change": {"transition": "corrected", "replacement": "ac".repeat(32)},
        }
    });
    let closed = |status| {
        (
            StatusCode::GONE,
            json!({"status":status}).to_string().into_bytes(),
        )
    };
    let metadata = |view: &Value| (StatusCode::OK, view.to_string().into_bytes());
    let projector = Projector::serve(closed("corrected"), metadata(&view)).await?;
    let outcome = projector.client.browser_outcome(SCOPE, ID).await?;
    assert_eq!(outcome.status, StatusCode::GONE);
    assert_eq!(
        outcome.body,
        json!({"status":"corrected","request_id":ID,"effective_at_ms":250})
    );
    assert_eq!(
        serde_json::to_value(outcome.subject)?,
        json!({"kind":"lifecycle","request_id":ID,"digest":"38a8b7b92a5e9aa8ebd38bde4c14af7256cd1acc2f95941ccd1357e012e905b3"})
    );

    let projector = Projector::serve(closed("expired"), metadata(&view)).await?;
    assert!(projector.client.browser_outcome(SCOPE, ID).await.is_err());
    let projector = Projector::outcome(StatusCode::GONE, closed("corrected").1).await?;
    assert!(projector.client.browser_outcome(SCOPE, ID).await.is_err());
    for (field, invalid) in [
        ("scope", json!("foreign")),
        ("request_id", json!("other")),
        ("revision", json!(2)),
        ("effective_at_ms", json!(9_007_199_254_740_992_i64)),
    ] {
        let mut bad = view.clone();
        bad["lifecycle"][field] = invalid;
        let projector = Projector::serve(closed("corrected"), metadata(&bad)).await?;
        assert!(projector.client.browser_outcome(SCOPE, ID).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn preserves_distinct_scoped_observations_and_rejects_mismatched_upstream_states() -> Result {
    for (status, observed) in [
        (StatusCode::ACCEPTED, "pending"),
        (StatusCode::NOT_FOUND, "not_observed"),
        (StatusCode::CONFLICT, "gap"),
    ] {
        let body = json!({"status":observed});
        let projector = Projector::outcome(status, serde_json::to_vec(&body)?).await?;
        let outcome = projector.client.browser_outcome(SCOPE, ID).await?;
        assert_eq!(outcome.status, status);
        assert_eq!(outcome.body, body);
        assert_eq!(
            serde_json::to_value(outcome.subject)?,
            json!({"kind":"observation"})
        );
    }

    for (status, body) in [
        (
            StatusCode::ACCEPTED,
            br#"{"status":"not_observed"}"#.as_slice(),
        ),
        (StatusCode::NOT_FOUND, br#"{"status":"gap"}"#.as_slice()),
        (
            StatusCode::CONFLICT,
            br#"{"status":"gap","scope":"foreign"}"#.as_slice(),
        ),
        (StatusCode::GONE, br#"{"status":"gap"}"#.as_slice()),
        (
            StatusCode::FORBIDDEN,
            br#"{"status":"forbidden"}"#.as_slice(),
        ),
    ] {
        let projector = Projector::outcome(status, body.to_vec()).await?;
        assert!(projector.client.browser_outcome(SCOPE, ID).await.is_err());
    }
    Ok(())
}
