//! clasp-bench: a load generator for CLASP routers and relays.
//!
//! One process drives many connections, each a small task on the raw
//! codec. A [`Scenario`](scenario::Scenario) says what they do; the
//! [`Report`](report::Report) has connect and delivery latency (HDR
//! histograms), throughput, sequence gaps, the client's own CPU use (to
//! tell a saturated client from a saturated router) and, for a local
//! router, its memory per connection.

pub mod compare;
pub mod conn;
pub mod payload;
pub mod probe;
pub mod report;
pub mod run;
pub mod sampler;
pub mod scenario;
pub mod stats;
