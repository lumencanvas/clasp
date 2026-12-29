//! Settings set in the console: held in its data folder, put over the
//! command line at start, tried before they are kept, and applied by
//! restarting the relay in place.

mod boot;
mod check;
pub mod file;
pub mod host;
mod labels;
pub mod merge;
mod paths;
mod render;
pub mod restart;
mod schema;
mod view;

pub use boot::{boot, serve, Start};
