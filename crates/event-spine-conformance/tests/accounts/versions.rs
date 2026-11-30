//! Actual service binaries against retained data in the same upgraded database.
use super::{Command, Database, Error, Scenario, Stdio, ddl};
use edgeagent_audit_projector::{account::AccountStore, evaluation::RetainedReport};
use edgeagent_simulation_postgres::hex;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{DirBuilderExt as _, MetadataExt as _},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::UnixStream,
    process::Child,
    time::timeout,
};

impl Database {
    pub async fn prove_reader_rollback(
        &self,
        owner: &mut Database,
        plan: [u8; 32],
        report: &RetainedReport,
        expected_checkpoint: &[u8],
    ) -> Result<(), Error> {
        let checkpoint = owner
            .evaluation_page(None, 1, 1)
            .await?
            .samples
            .into_iter()
            .next()
            .ok_or("missing genesis continuation")?;
        // The private writer fixture uses p08_ names. The deployed reader
        // commands validate their own schema namespaces. Keep the same tables,
        // rows and grants while moving only this fixture's schema into sim_.
        let name = format!("sim_{}", owner.schema);
        ddl(
            &mut owner.connection,
            format!("ALTER SCHEMA {} RENAME TO {name}", owner.schema),
        )
        .await?;
        owner.schema = name;
        ddl(
            &mut owner.connection,
            format!("SET search_path TO {}", owner.schema),
        )
        .await?;

        let scratch = Sockets::new(&owner.schema)?;
        let scenario = Scenario::new(&owner.case)?;
        let context = scenario.context(1)?;
        let manifest = scratch.path.join("manifest");
        std::fs::write(&manifest, scenario.run_manifest().canonical_bytes())?;
        let owner_socket = scratch.path.join("owner.sock");
        let report_socket = scratch.path.join("report.sock");
        let uid = std::fs::metadata(&scratch.path)?.uid().to_string();
        let schema = self.projector_schema(false);

        // Read the report before switching the reader executables and again
        // afterwards. Both reads go through the real retained-report command.
        self.check_report(&schema, &report_socket, &uid, plan, report)
            .await?;
        for (owner_index, (simulator, projectors)) in [
            (
                "EDGEAGENT_PREVIOUS_SIMULATOR",
                [
                    "EDGEAGENT_PREVIOUS_PROJECTOR",
                    "EDGEAGENT_CURRENT_PROJECTOR",
                ],
            ),
            (
                "EDGEAGENT_CURRENT_SIMULATOR",
                [
                    "EDGEAGENT_CURRENT_PROJECTOR",
                    "EDGEAGENT_PREVIOUS_PROJECTOR",
                ],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut process = command(simulator, "serve-account-history")?
                .env("EDGEAGENT_POSTGRES_URL", owner.reader_url(&owner.role))
                .env("EDGEAGENT_SIMULATOR_SCHEMA", &owner.schema)
                .env("EDGEAGENT_ACCOUNT_HISTORY_SOCKET", &owner_socket)
                .env("EDGEAGENT_ACCOUNT_HISTORY_UID", &uid)
                .env("EDGEAGENT_ACCOUNT_HISTORY_PRINCIPAL", format!("{:032x}", 1))
                .env("EDGEAGENT_ACCOUNT_HISTORY_ACCOUNT", context.account())
                .env(
                    "EDGEAGENT_ACCOUNT_HISTORY_CONFIGURATION",
                    hex(&context.configuration().bytes()),
                )
                .env("EDGEAGENT_ACCOUNT_HISTORY_MANIFEST", &manifest)
                .spawn()?;
            let first = request(
                &owner_socket,
                &mut process,
                json!({"version":1,"kind":"evaluation","limit":1}),
            )
            .await?;
            let first: Value = serde_json::from_slice(&first)?;
            assert_eq!(first["owner_revision"], 9);
            assert_eq!(
                first["records"][0]["checkpoint"],
                hex(&checkpoint.checkpoint)
            );
            assert_eq!(
                first["records"][0]["frame"],
                serde_json::to_value(&checkpoint.frame)?
            );

            for (reader_index, projector) in projectors.into_iter().enumerate() {
                let scope = format!("matrix-{owner_index}-{reader_index}");
                let mut reader =
                    self.projector_command(projector, "offline-account-catch-up", &schema)?;
                reader
                    .env("EDGEAGENT_PROJECTOR_SCOPE", &scope)
                    .env("EDGEAGENT_PROJECTOR_ACCOUNT", context.account())
                    .env("EDGEAGENT_PROJECTOR_ACCOUNT_OWNER_UID", &uid)
                    .env("EDGEAGENT_PROJECTOR_ACCOUNT_SOCKET", &owner_socket);
                let result = timeout(Duration::from_secs(20), reader.output()).await??;
                if !result.status.success() {
                    return Err(format!(
                        "mixed-version catch-up failed: {simulator} / {projector}"
                    )
                    .into());
                }
                assert_eq!(result.stdout, b"9\n");
                let store =
                    AccountStore::new(self.account_projector_pool(false).await?, scope, 8193)?;
                let rebuilt = store
                    .read(&checkpoint.frame)
                    .await?
                    .ok_or("matrix checkpoint missing")?;
                assert_eq!(rebuilt.checkpoint()?, expected_checkpoint);
                if owner_index == 1 && reader_index == 1 {
                    // Also resume the already-persisted checkpoint after rolling
                    // the projector executable back with the current owner live.
                    let resumed = timeout(
                        Duration::from_secs(20),
                        reader.env("EDGEAGENT_PROJECTOR_SCOPE", "offline").output(),
                    )
                    .await??;
                    assert!(resumed.status.success());
                    assert_eq!(resumed.stdout, b"9\n");
                }
            }
            process.kill().await?;
            std::fs::remove_file(&owner_socket)?;
        }
        let legacy = timeout(
            Duration::from_secs(10),
            command("EDGEAGENT_PREVIOUS_PROJECTOR", "serve-evaluation-reports")?.output(),
        )
        .await??;
        assert!(!legacy.status.success());
        assert!(legacy.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&legacy.stderr)
                .contains("unsupported command: serve-evaluation-reports")
        );
        self.check_report(&schema, &report_socket, &uid, plan, report)
            .await
    }

    fn reader_url(&self, role: &str) -> String {
        self.url.replace(
            "edgeagent:edgeagent-local-postgres@",
            &format!("{role}:p08-public-fixture-only@"),
        )
    }

    fn projector_command(&self, binary: &str, mode: &str, schema: &str) -> Result<Command, Error> {
        let mut cmd = command(binary, mode)?;
        cmd.env(
            "EDGEAGENT_POSTGRES_URL",
            self.reader_url(&format!("{schema}_reader")),
        )
        .env("EDGEAGENT_PROJECTOR_SCHEMA", schema)
        .env("EDGEAGENT_PROJECTOR_SCOPE", "offline");
        Ok(cmd)
    }

    async fn check_report(
        &self,
        schema: &str,
        path: &Path,
        uid: &str,
        plan: [u8; 32],
        report: &RetainedReport,
    ) -> Result<(), Error> {
        let mut process = self
            .projector_command(
                "EDGEAGENT_CURRENT_PROJECTOR",
                "serve-evaluation-reports",
                schema,
            )?
            .env("EDGEAGENT_PROJECTOR_EVALUATION_SOCKET", path)
            .env("EDGEAGENT_PROJECTOR_EVALUATION_OPERATOR_UID", uid)
            .spawn()?;
        let bytes = request(
            path,
            &mut process,
            json!({"version":1,"scope":"offline","plan_digest":hex(&plan)}),
        )
        .await?;
        let boundary = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or("report header missing")?;
        let header: Value = serde_json::from_slice(&bytes[..boundary])?;
        assert_eq!(header["status"], "complete");
        assert_eq!(header["report_digest"], hex(&report.digest));
        assert_eq!(&bytes[boundary + 1..], report.bytes);
        process.kill().await?;
        std::fs::remove_file(path)?;
        Ok(())
    }
}

fn command(binary: &str, mode: &str) -> Result<Command, Error> {
    let mut command = Command::new(
        std::env::var_os(binary)
            .ok_or("use the account-admission-processes gate to build pinned binaries")?,
    );
    command
        .arg(mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(command)
}

async fn request(path: &Path, child: &mut Child, request: Value) -> Result<Vec<u8>, Error> {
    timeout(Duration::from_secs(12), async {
        let mut stream = loop {
            if let Ok(stream) = UnixStream::connect(path).await {
                break stream;
            }
            if let Some(status) = child.try_wait()? {
                let mut diagnostic = String::new();
                if let Some(stderr) = child.stderr.take() {
                    stderr.take(1024).read_to_string(&mut diagnostic).await?;
                }
                return Err(format!(
                    "compatibility listener exited {status}: {}",
                    diagnostic.trim()
                )
                .into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        stream.write_all(&serde_json::to_vec(&request)?).await?;
        stream.shutdown().await?;
        let mut bytes = Vec::new();
        stream.take(2 * 1024 * 1024).read_to_end(&mut bytes).await?;
        Ok(bytes)
    })
    .await?
}

struct Sockets {
    path: PathBuf,
}

impl Sockets {
    fn new(schema: &str) -> Result<Self, Error> {
        let path = std::env::temp_dir().join(format!("versions_{schema}"));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self { path })
    }
}

impl Drop for Sockets {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
