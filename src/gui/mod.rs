// ============================================================================
// Module:       gui
// Description:  The window: its parts, and the state they share.
//
// Dependencies: the modules below
// ============================================================================

//! The window.
//!
//! [`run`] opens it, [`app`] holds its state and lays it out, and each
//! other module draws one part. The parts take what they show by reference
//! and report what was clicked; only [`app::App`] changes anything.

mod agents;
pub mod app;
mod asks;
mod desk;
mod errands;
mod inspector;
mod lanes;
mod launch;
mod map;
mod marks;
mod review;
pub mod run;
mod table;
mod theme;
mod thread;
mod transport;
