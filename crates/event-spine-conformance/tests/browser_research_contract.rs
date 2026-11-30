use std::{error::Error, fs, path::Path};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type TestResult = Result<(), Box<dyn Error>>;
const READ_PATH: &str = "/browser/v1/research-requests/{request_id}/outcome";
const CONTRACT: &str = "edgeagent.gateway.browser.research-outcome";
const VERSION: &str = "1.0.0";
const PUBLISHED_SHA256: &str = "834a3eb812d0f631b9a8503a27d34f7268d06e83fd2f6b070adcbd1f61c514f0";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    contract: String,
    version: String,
    schema: String,
    sha256: String,
}

fn bundle_file(name: &str) -> std::io::Result<Vec<u8>> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../contracts/browser/research-outcome/1.0.0")
            .join(name),
    )
}

fn response_validator(
    schema: &Value,
    status: &str,
) -> Result<jsonschema::Validator, Box<dyn Error>> {
    let body = &schema["paths"][READ_PATH]["get"]["responses"][status]["content"]["application/json"]
        ["schema"];
    if !body.is_object() {
        return Err(
            std::io::Error::other(format!("missing JSON response schema for {status}")).into(),
        );
    }
    Ok(jsonschema::draft202012::new(&json!({
        "components": schema["components"],
        "allOf": [body],
    }))?)
}

fn artifact_example() -> Value {
    json!({
        "status": "artifact",
        "request_id": "research-018",
        "artifact_digest": "a".repeat(64),
        "decision_at_ms": 1_796_051_400_000_i64,
        "expires_at_ms": 1_796_053_200_000_i64,
        "ranking": [{"instrument": "ARXQ", "score_ppm": 120}],
        "evidence": [{"instrument": "ARXQ", "digest": "b".repeat(64), "available_at_ms": 1_796_051_310_000_i64}],
    })
}

#[test]
fn browser_research_publication_binds_exact_bytes_to_one_read_operation() -> TestResult {
    let bytes = bundle_file("openapi.json")?;
    let publication: Publication = serde_json::from_slice(&bundle_file("manifest.json")?)?;
    let schema: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(publication.contract, CONTRACT);
    assert_eq!(publication.version, VERSION);
    assert_eq!(publication.schema, "openapi.json");
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(publication.sha256, digest);
    assert_eq!(publication.sha256, PUBLISHED_SHA256);
    assert_eq!(schema["info"]["version"], VERSION);
    assert_eq!(schema["openapi"], "3.1.2");
    assert_eq!(
        schema["paths"].as_object().map(serde_json::Map::len),
        Some(1)
    );
    assert_eq!(
        schema["paths"][READ_PATH]
            .as_object()
            .map(serde_json::Map::len),
        Some(1)
    );

    let artifact = artifact_example();
    assert!(response_validator(&schema, "200")?.is_valid(&artifact));
    Ok(())
}

#[test]
fn browser_closed_outcome_contains_only_lifecycle_metadata() -> TestResult {
    let schema = serde_json::from_slice(&bundle_file("openapi.json")?)?;
    let validator = response_validator(&schema, "410")?;
    let expired = json!({
        "status": "expired",
        "request_id": "research-018",
        "effective_at_ms": 1_796_053_200_000_i64,
    });
    assert!(validator.is_valid(&expired));
    for (field, value) in [
        ("scope", json!("synthetic-scope")),
        ("artifact_digest", json!("a".repeat(64))),
        ("ranking", json!([{"instrument": "ARXQ", "score_ppm": 120}])),
        ("evidence", json!([{"digest": "b".repeat(64)}])),
        ("replacement", json!("c".repeat(64))),
    ] {
        let mut leaked = expired.clone();
        leaked[field] = value;
        assert!(!validator.is_valid(&leaked), "closed view allowed {field}");
    }
    assert!(!validator.is_valid(&json!({"status": "expired", "request_id": "research-018"})));
    assert!(!response_validator(&schema, "200")?.is_valid(&expired));
    Ok(())
}

#[test]
fn browser_projection_observations_and_access_failures_are_distinct() -> TestResult {
    let schema: Value = serde_json::from_slice(&bundle_file("openapi.json")?)?;
    let operation = &schema["paths"][READ_PATH]["get"];
    assert_eq!(
        operation["x-edgeagent-authorization"],
        json!({
            "verified_identity_required": true,
            "scope": "derived_from_verified_identity",
            "current_disclosure_authorization_required": true,
        })
    );
    assert_eq!(
        operation["parameters"],
        json!([{
            "name": "request_id",
            "in": "path",
            "required": true,
            "schema": {"$ref": "#/components/schemas/RequestId"},
        }])
    );
    let cases = [
        ("202", "pending"),
        ("400", "invalid_request"),
        ("401", "unauthenticated"),
        ("403", "forbidden"),
        ("404", "not_observed"),
        ("409", "gap"),
        ("503", "unavailable"),
    ];
    assert_eq!(
        operation["responses"].as_object().map(serde_json::Map::len),
        Some(cases.len() + 2)
    );
    for (http_status, observation) in cases {
        let validator = response_validator(&schema, http_status)?;
        assert!(validator.is_valid(&json!({"status": observation})));
        assert!(!validator.is_valid(&json!({"status": observation, "detail": "private"})));
        for (_, different) in cases {
            assert_eq!(
                validator.is_valid(&json!({"status": different})),
                observation == different
            );
        }
    }
    for response in operation["responses"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, value)| value)
    {
        assert_eq!(
            response["headers"]["Cache-Control"]["$ref"],
            "#/components/headers/NoStore"
        );
    }
    assert_eq!(
        schema["components"]["headers"]["NoStore"]["schema"]["const"],
        "no-store"
    );
    Ok(())
}

#[test]
fn browser_read_shapes_reject_private_fields_and_unsafe_values() -> TestResult {
    let schema: Value = serde_json::from_slice(&bundle_file("openapi.json")?)?;
    let validator = response_validator(&schema, "200")?;
    let abstention = json!({
        "status": "abstained",
        "request_id": "research-021",
        "decision_at_ms": 1_796_051_400_000_i64,
        "reason": "insufficient_history",
    });
    assert!(validator.is_valid(&abstention));

    for (path, value) in [
        ("/status", json!("not_observed")),
        ("/request_id", json!("..")),
        ("/request_id", json!("synthetic/foreign")),
        ("/request_id", json!("request\n")),
        ("/request_id", json!("a".repeat(65))),
        ("/artifact_digest", json!("A".repeat(64))),
        ("/decision_at_ms", json!(9_007_199_254_740_992_u64)),
        ("/ranking/0/score_ppm", json!(0.125)),
        ("/evidence", json!([])),
    ] {
        let mut invalid = artifact_example();
        *invalid
            .pointer_mut(path)
            .ok_or_else(|| std::io::Error::other("invalid fixture field"))? = value;
        assert!(!validator.is_valid(&invalid), "accepted invalid {path}");
    }
    let mut leaked = artifact_example();
    leaked["evidence"][0]["source_url"] = json!("https://example.invalid/evidence");
    assert!(!validator.is_valid(&leaked));
    for field in ["scope", "explanation", "configuration", "raw_evidence"] {
        let mut leaked = artifact_example();
        leaked[field] = json!("private");
        assert!(!validator.is_valid(&leaked), "accepted {field}");
    }
    let mut leaked = abstention.clone();
    leaked["reason"] = json!("provider_private_diagnostic");
    assert!(!validator.is_valid(&leaked));
    leaked = abstention;
    leaked["artifact_digest"] = json!("a".repeat(64));
    assert!(!validator.is_valid(&leaked));
    Ok(())
}
