use edgeagent_contracts::{
    browser_outcome_authorization::{MAX_PERMIT_BYTES, MAX_REQUEST_BYTES, Permit, Request},
    evidence::EvidenceDigest,
};
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const REQUEST: &str = concat!(
    "{\"data\":{\"acquisition\":\"11111111111111111111111111111111\",",
    "\"artifact\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",",
    "\"audience\":\"22222222222222222222222222222222\",",
    "\"browser_contract\":\"834a3eb812d0f631b9a8503a27d34f7268d06e83fd2f6b070adcbd1f61c514f0\",",
    "\"decision\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",",
    "\"decision_at_ms\":100,",
    "\"evidence\":\"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\",",
    "\"operation\":\"33333333333333333333333333333333\",",
    "\"publication\":\"dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\",",
    "\"request_id\":\"request-01\",\"scope\":\"offline\"},",
    "\"kind\":\"market-data.browser-outcome.request.v1\"}\n"
);

#[test]
fn owner_request_has_one_canonical_version_and_disclosure_purpose() -> TestResult {
    let request = Request::decode(REQUEST.as_bytes())?;
    assert_eq!(request.canonical_bytes()?, REQUEST.as_bytes());
    assert_eq!(request.scope, "offline");
    assert_eq!(request.request_id, "request-01");
    assert_eq!(request.decision_at_ms, 100);
    for rejected in [
        REQUEST.replace("browser-outcome", "model-disclosure"),
        REQUEST.replace("request.v1", "request.v2"),
        REQUEST.replace("\"scope\":", "\"rights_scope\":\"claimed\",\"scope\":"),
        REQUEST.replace("\"scope\":", "\"scope\":\"foreign\",\"scope\":"),
        REQUEST.replace("request-01", ".."),
        REQUEST.replace("request-01", "offline/request-01"),
        REQUEST.replace("request-01", &"x".repeat(65)),
        REQUEST.replace("33333333333333333333333333333333", &"0".repeat(32)),
        REQUEST.replace(&"c".repeat(64), &"0".repeat(64)),
        REQUEST.replace("\"decision_at_ms\":100", "\"decision_at_ms\":-1"),
        format!(" {REQUEST}"),
        REQUEST.trim_end().into(),
    ] {
        assert!(Request::decode(rejected.as_bytes()).is_err());
    }
    assert!(Request::decode(&vec![b' '; MAX_REQUEST_BYTES + 1]).is_err());
    Ok(())
}

#[test]
fn owner_snapshot_requires_exact_operation_and_current_disclosure_bindings() -> TestResult {
    let request = Request::decode(REQUEST.as_bytes())?;
    let permit = Permit {
        request: request.clone(),
        rights_scope: EvidenceDigest::new(&"e".repeat(64))?,
        review_revision: 2,
        checked_at_ms: 101,
        expires_at_ms: 112,
        review_until_ms: 120,
        retention_until_ms: 112,
    };
    let bytes = permit.canonical_bytes()?;
    let permit = Permit::decode(&bytes)?;
    permit.bind(&request, 101)?;
    permit.bind(&request, 111)?;
    assert!(permit.bind(&request, 100).is_err());
    assert!(permit.bind(&request, 112).is_err());

    for (field, different) in [
        ("operation", json!("4".repeat(32))),
        ("scope", json!("other-scope")),
        ("request_id", json!("request-02")),
        ("artifact", json!("4".repeat(64))),
        ("decision", json!("4".repeat(64))),
        ("decision_at_ms", json!(99)),
        ("acquisition", json!("4".repeat(32))),
        ("publication", json!("4".repeat(64))),
        ("evidence", json!("4".repeat(64))),
        ("audience", json!("4".repeat(32))),
        ("browser_contract", json!("4".repeat(64))),
    ] {
        let mut subject = serde_json::to_value(&request)?;
        subject[field] = different;
        let changed: Request = serde_json::from_value(subject)?;
        changed.canonical_bytes()?;
        assert!(permit.bind(&changed, 101).is_err(), "substituted {field}");
    }

    let text = String::from_utf8(bytes)?;
    for rejected in [
        text.replace("browser-outcome.permit.v1", "model-disclosure.permit.v1"),
        text.replace("\"review_revision\":2", "\"review_revision\":0"),
        text.replace("\"checked_at_ms\":101", "\"checked_at_ms\":99"),
        text.replace("\"expires_at_ms\":112", "\"expires_at_ms\":101"),
        text.replace("\"expires_at_ms\":112", "\"expires_at_ms\":113"),
        text.replace("\"review_until_ms\":120", "\"review_until_ms\":111"),
        text.replace(&"e".repeat(64), &"0".repeat(64)),
        text.replace(
            "\"retention_until_ms\":",
            "\"unknown\":true,\"retention_until_ms\":",
        ),
        format!(" {text}"),
    ] {
        assert!(Permit::decode(rejected.as_bytes()).is_err());
    }
    assert!(Permit::decode(REQUEST.as_bytes()).is_err());
    assert!(Permit::decode(&vec![b' '; MAX_PERMIT_BYTES + 1]).is_err());
    Ok(())
}
