//! The largest numbers a flow can ask for.

pub const MAX_STATES: usize = 100;
pub const MAX_RETRIES: i64 = 10;
pub const MAX_PARALLEL: i64 = 64;
pub const FOREACH_MAX: i64 = 256;
pub const MAX_TRANSITIONS: i64 = 10_000;
pub const MAX_CHILDREN: i64 = 1_000_000;
pub const MAX_ENTRIES: i64 = 1_000_000;
/// A command step is a single call, and the Claude Code engine cuts it at ten minutes.
pub const MAX_COMMAND_MS: u64 = 9 * 60 * 1000;
pub const MAX_COMMAND_CHARS: usize = 2000;
