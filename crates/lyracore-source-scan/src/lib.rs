//! Scans of the source, and the Architecture Tests that use them. Nothing here depends on the
//! Module, so `scripts/check scans` runs the Architecture Tests without building it.

pub mod source_scan;
pub mod test_scan;

#[cfg(test)]
mod publish_safety;
/// The lists the restart Architecture Test checks, compiled from the file the Module keeps them in.
#[cfg(test)]
#[path = "../../../module/src/restart_tables.rs"]
mod restart_tables;
#[cfg(test)]
mod tripwires;
