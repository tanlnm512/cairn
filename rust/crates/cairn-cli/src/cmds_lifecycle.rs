//! Lifecycle/ops commands (system status/sync/metrics/report, upgrade,
//! uninstall, version).

mod metrics;
mod report;
mod status;
mod sync;
#[cfg(test)]
mod tests;
mod uninstall;
mod upgrade;
mod version;

pub(crate) use metrics::gather_quality;
pub use metrics::{MetricsArgs, run_metrics};
pub use report::{ReportArgs, run_report};
pub use status::{StatusArgs, run_status};
pub use sync::{BuildRun, SyncArgs, plain_progress_draw, record_build_run, run_sync};
pub use uninstall::{UninstallArgs, run_uninstall};
pub use upgrade::{UpgradeArgs, run_upgrade};
pub use version::run_version;
