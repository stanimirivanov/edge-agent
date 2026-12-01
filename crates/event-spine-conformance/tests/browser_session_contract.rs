use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SCHEMA: &[u8] = include_bytes!("../../contracts/browser/session/1.0.0/openapi.json");
const MANIFEST: &[u8] = include_bytes!("../../contracts/browser/session/1.0.0/manifest.json");
const PUBLISHED_SHA256: &str = "bc6ffe4232dbfeda02151dafd5e07aa58cd6313d92142c94a07b1d901bfb2458";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    contract: String,
    version: String,
    schema: String,
    sha256: String,
}

#[test]
fn browser_session_publication_binds_exact_bytes_to_four_operations() -> TestResult {
    let publication: Publication = serde_json::from_slice(MANIFEST)?;
    assert_eq!(publication.contract, "edgeagent.gateway.browser.session");
    assert_eq!(publication.version, "1.0.0");
    assert_eq!(publication.schema, "openapi.json");
    let digest: String = Sha256::digest(SCHEMA)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(publication.sha256, digest);
    assert_eq!(publication.sha256, PUBLISHED_SHA256);

    let schema: Value = serde_json::from_slice(SCHEMA)?;
    assert_eq!(schema["info"]["version"], "1.0.0");
    assert_eq!(schema["openapi"], "3.1.2");
    let paths = schema["paths"]
        .as_object()
        .ok_or("missing session path inventory")?;
    let operations = [
        ("/browser/v1/session", "get", "readBrowserSession"),
        ("/browser/v1/session/sign-in", "get", "startBrowserSignIn"),
        (
            "/browser/v1/session/callback",
            "get",
            "completeBrowserSignIn",
        ),
        ("/browser/v1/session/sign-out", "post", "endBrowserSession"),
    ];
    assert_eq!(paths.len(), operations.len());
    for (path, method, operation) in operations {
        assert_eq!(paths[path].as_object().map(serde_json::Map::len), Some(1));
        assert_eq!(paths[path][method]["operationId"], operation);
        let responses = paths[path][method]["responses"]
            .as_object()
            .ok_or("missing session responses")?;
        for entry in responses.values() {
            assert_eq!(
                entry["headers"]["Cache-Control"]["$ref"],
                "#/components/headers/NoStore"
            );
        }
    }
    assert_eq!(
        schema["components"]["headers"]["NoStore"]["schema"]["const"],
        "no-store"
    );
    assert_eq!(
        schema["components"]["headers"]["ResearchLocation"]["schema"]["const"],
        "/research"
    );
    assert_eq!(
        schema["components"]["securitySchemes"],
        json!({
            "GatewaySession": {"type":"apiKey","in":"cookie","name":"__Host-edgeagent_session"},
            "GatewayLoginAttempt": {"type":"apiKey","in":"cookie","name":"__Host-edgeagent_login"}
        })
    );
    assert_eq!(
        paths["/browser/v1/session/sign-out"]["post"]["parameters"][0]["name"],
        "Origin"
    );
    assert_eq!(
        paths["/browser/v1/session/sign-out"]["post"]["parameters"][0]["required"],
        true
    );
    Ok(())
}

#[test]
fn browser_session_responses_expose_only_the_bounded_status() -> TestResult {
    let schema: Value = serde_json::from_slice(SCHEMA)?;
    for (path, status, expected) in [
        ("/browser/v1/session", "200", "authenticated"),
        ("/browser/v1/session", "401", "sign_in_required"),
        ("/browser/v1/session", "403", "access_denied"),
        ("/browser/v1/session", "503", "unavailable"),
        ("/browser/v1/session/callback", "400", "invalid_callback"),
        ("/browser/v1/session/callback", "400", "invalid_request"),
    ] {
        let response = &schema["paths"][path]["get"]["responses"][status]["content"]["application/json"]
            ["schema"];
        assert!(response.is_object(), "{path} {status}");
        let validate = jsonschema::draft202012::new(&json!({
            "components": schema["components"],
            "allOf": [response],
        }))?;
        assert!(
            validate.is_valid(&json!({"status":expected})),
            "{path} {status}"
        );
        assert!(!validate.is_valid(&json!({"status":"other"})));
        for field in [
            "access_token",
            "id_token",
            "refresh_token",
            "subject",
            "code",
            "session_id",
        ] {
            let body = Value::Object(serde_json::Map::from_iter([
                ("status".into(), json!(expected)),
                (field.into(), json!("invented-private-value")),
            ]));
            assert!(!validate.is_valid(&body), "{path} {status} {field}");
        }
    }
    Ok(())
}
