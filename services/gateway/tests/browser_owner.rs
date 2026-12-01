use edgeagent_contracts::browser_outcome_authorization::research::Subject;
use edgeagent_gateway::browser_owner::{BrowserOwner, OwnerRefusal};
use std::{
    fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{io::AsyncReadExt as _, net::TcpListener};

const AUDIENCE: &str = "11111111111111111111111111111111";

struct Workspace(PathBuf);

impl Workspace {
    fn new(case: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "edgeagent-gateway-owner-{case}-{}",
            std::process::id()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn configured_owner(executable: &Path) -> Result<BrowserOwner, &'static str> {
    let root = executable.parent().ok_or("missing fixture directory")?;
    let settings = |name: &str| match name {
        "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_BINARY"
        | "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_BINARY" => {
            Some(executable.to_string_lossy().into_owned())
        }
        "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_ROOT" => Some(root.to_string_lossy().into_owned()),
        "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_DATABASE_URL"
        | "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_DATABASE_URL" => {
            Some("postgresql://edgeagent@127.0.0.1/edgeagent".into())
        }
        "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_SCHEMA" => Some("research_browser".into()),
        _ => None,
    };
    BrowserOwner::parse(&settings, "operator", AUDIENCE, &"a".repeat(64))
}

#[tokio::test]
async fn installed_owner_uses_exact_scope_and_refuses_nonempty_replies()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = Workspace::new("protocol")?;
    let executable = temp.0.join("owner");
    let schema = "a".repeat(64);
    let script = format!(
        "#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = offline-browser-outcome-authorize ] || exit 75\n\
         [ \"$EDGEAGENT_RESEARCH_SCOPE\" = operator ] || exit 75\n\
         data=$(/bin/cat)\n\
         [ \"$data\" = '{{\"scope\":\"operator\",\"audience\":\"11111111111111111111111111111111\",\"browser_contract\":\"{schema}\",\"subject\":{{\"kind\":\"observation\"}}}}' ] || exit 75\n"
    );
    fs::write(&executable, format!("{script}exit 0\n"))?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    let owner = configured_owner(&executable)?;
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

#[tokio::test]
async fn cancelling_authorization_terminates_the_owner_descendant()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = Workspace::new("cancellation")?;
    let executable = temp.0.join("owner");
    let ready = TcpListener::bind("127.0.0.1:0").await?;
    fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
/bin/cat >/dev/null
/bin/bash -c 'exec 3<>/dev/tcp/127.0.0.1/$1; printf ready >&3; IFS= read -r keepalive <&3' descendant {} &
wait
"#,
            ready.local_addr()?.port()
        ),
    )?;
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    let owner = configured_owner(&executable)?;
    let invocation = tokio::spawn(async move { owner.authorize(Subject::Observation).await });
    let connected = tokio::time::timeout(Duration::from_secs(4), async {
        let (mut socket, _) = ready.accept().await?;
        let mut marker = [0; 5];
        socket.read_exact(&mut marker).await?;
        Ok::<_, std::io::Error>((socket, marker))
    })
    .await;
    invocation.abort();
    assert!(invocation.await.is_err_and(|error| error.is_cancelled()));
    let (mut socket, marker) = connected??;
    assert_eq!(&marker, b"ready");
    let read = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut [0])).await;
    assert_eq!(read??, 0, "owner descendant kept its socket open");
    Ok(())
}
