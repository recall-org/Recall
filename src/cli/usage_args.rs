use clap::Args;

use crate::wrapped::WrappedPeriod;

#[derive(Args)]
pub(crate) struct UsageArgs {
    #[arg(long, help = "Output usage report as JSON", conflicts_with = "card")]
    pub(crate) json: bool,
    #[arg(long, requires = "json", help = "Read indexed usage without syncing")]
    pub(crate) no_sync: bool,
    #[arg(long, requires = "json", conflicts_with_all = ["time", "projects"], value_name = "YYYY",
          value_parser = clap::value_parser!(i32).range(1000..=9999),
          help = "Filter usage by local calendar year after deduplication")]
    pub(crate) year: Option<i32>,
    #[arg(long, help = "Filter by comma-separated source ids or labels", conflicts_with = "card")]
    pub(crate) source: Option<String>,
    #[arg(
        long,
        value_parser = crate::query::parse_time_range_arg,
        help = "Filter by time range",
        conflicts_with = "card"
    )]
    pub(crate) time: Option<String>,
    #[arg(
        long,
        help = "Filter by a path, owner/repo, a remote URL, or all",
        conflicts_with_all = ["projects", "sessions_file"]
    )]
    pub(crate) project: Option<String>,
    #[arg(
        long,
        help = "Group usage by project",
        conflicts_with_all = ["card", "project", "sessions_file"]
    )]
    pub(crate) projects: bool,
    #[arg(
        long,
        requires = "json",
        conflicts_with_all = ["year", "project", "projects", "card"],
        value_name = "PATH",
        help = "Read JSONL session selectors from a file or - for stdin"
    )]
    pub(crate) sessions_file: Option<String>,
    #[arg(
        long,
        requires = "sessions_file",
        help = "Expand session seeds downward across native subagents and Confer peers"
    )]
    pub(crate) related: bool,
    #[arg(long, help = "Print a shareable usage stats card")]
    pub(crate) card: bool,
    #[arg(
        long,
        value_enum,
        default_value_t = WrappedPeriod::Week,
        requires = "card",
        help = "Card time window"
    )]
    pub(crate) period: WrappedPeriod,
}
