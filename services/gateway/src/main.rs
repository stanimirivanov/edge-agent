//! EdgeAgent request gateway composition root.

#![forbid(unsafe_code)]

use edgeagent_contracts::{Component, ServiceDescriptor};
use edgeagent_service_runtime::run;
use edgeagent_telemetry::exporter::Telemetry;
use std::process::ExitCode;

const DESCRIPTOR: ServiceDescriptor = ServiceDescriptor::new(
    Component::Gateway,
    "Authenticate requests, accept commands, and compose queries.",
    &["command-intake", "query-composition"],
);

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [mode] if mode == "serve" || mode == "serve-browser") {
        let Ok(telemetry) = Telemetry::start(
            "EDGEAGENT_GATEWAY_OTLP_ENDPOINT",
            "edgeagent.gateway.event-spine",
            "serve",
            Component::Gateway.as_str(),
        ) else {
            eprintln!("gateway telemetry configuration rejected");
            return ExitCode::FAILURE;
        };
        let result = tokio::runtime::Runtime::new()
            .map_err(|_| "gateway runtime unavailable")
            .and_then(|runtime| {
                let read = |name: &str| std::env::var(name).ok();
                if args[0] == "serve-browser" {
                    let config = edgeagent_gateway::browser::BrowserConfig::parse(read)?;
                    runtime.block_on(edgeagent_gateway::browser::serve(config))
                } else {
                    let config = edgeagent_gateway::runtime::Config::parse(read)?;
                    runtime.block_on(edgeagent_gateway::runtime::serve(config))
                }
            });
        if let Some(telemetry) = telemetry {
            telemetry.shutdown();
        }
        if let Err(error) = result {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    } else {
        run(DESCRIPTOR)
    }
}
