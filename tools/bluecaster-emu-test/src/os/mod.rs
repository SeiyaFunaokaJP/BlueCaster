//! What differs between systems, mostly calls std has no way for: ending
//! everything a case started, also what its programs started themselves,
//! reading what Windows encrypted, and connecting to the core.
//! The only unsafe code of the crate.

#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use unix::{Connection, Group, kill, read_secret, terminate};
#[cfg(windows)]
pub use windows::{Connection, Group, kill, read_secret, terminate};
