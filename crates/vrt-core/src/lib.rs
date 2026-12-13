//! VRT core library.
//!
//! The core knows nothing about specific targets. It talks to targets only
//! through the [`adapter::Adapter`] contract, reads and writes test assets only
//! through the [`store`] traits, and reports progress as [`runner::RunEvent`]s
//! so that the CLI and the (future) GUI can share every piece of logic.

pub mod adapter;
pub mod authoring;
pub mod cancel;
pub mod catalog;
pub mod compare;
pub mod envkey;
pub mod model;
pub mod pe;
pub mod proc;
pub mod record;
pub mod report;
pub mod result;
pub mod rpc;
pub mod runner;
pub mod stabilize;
pub mod store;
pub mod template;
pub mod vars;
pub mod xvfb;

pub use image::RgbaImage;
