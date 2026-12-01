use edgeagent_contracts::browser_outcome_authorization::research::Subject;
use edgeagent_gateway::browser_owner::{BrowserOwner, OwnerRefusal};
use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn installed_owner_uses_exact_scope_and_refuses_nonempty_replies()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = Workspace(
        std::env::temp_dir().join(format!("edgeagent-gateway-owner-{}", std::process::id())),
    );
    fs::create_dir(&temp.0)?;
    let executable = temp.0.join("owner");
    let schema = "a".repeat(64);
    let settings = |name: &str| match name {
        "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_BINARY"
        | "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_BINARY" => {
            Some(executable.to_string_lossy().into_owned())
        }
        "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_ROOT" => Some(temp.0.to_string_lossy().into_owned()),
        "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_DATABASE_URL"
        | "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_DATABASE_URL" => {
            Some("postgresql://edgeagent@127.0.0.1/edgeagent".into())
        }
        "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_SCHEMA" => Some("research_browser".into()),
        _ => None,
    };
    let script = format!(
        "#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = offline-browser-outcome-authorize ] || exit 75\n\
         [ \"$EDGEAGENT_RESEARCH_SCOPE\" = operator ] || exit 75\n\
         data=$(/bin/cat)\n\
         [ \"$data\" = '{{\"scope\":\"operator\",\"audience\":\"11111111111111111111111111111111\",\"browser_contract\":\"{schema}\",\"subject\":{{\"kind\":\"observation\"}}}}' ] || exit 75\n"
    );
    fs::write(&executable, format!("{script}exit 0\n"))?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    let owner = BrowserOwner::parse(
        &settings,
        "operator",
        "11111111111111111111111111111111",
        &schema,
    )?;
    assert_eq!(owner.authorize(Subject::Observation).await, Ok(()));
    for (response, expected) in [
        ("exit 77", OwnerRefusal::Denied),
        ("exit 75", OwnerRefusal::Unavailable),
        ("printf unexpected", OwnerRefusal::Unavailable),
        ("printf unexpected; exit 77", OwnerRefusal::Unavailable),
    ] {
        fs::write(&executable, format!("{script}{response}\n"))?;
        assert_eq!(owner.authorize(Subject::Observation).await, Err(expected));
    }
    Ok(())
}
