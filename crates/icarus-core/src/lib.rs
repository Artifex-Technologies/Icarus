//! Icarus's core: ROM images, what their numbers mean (definitions) and the formulas between stored and real values. No
//! communication with a vehicle happens here (that is `icarus-obd`), so everything in this crate is safe to try on a file.

pub mod a2l;
pub mod block;
pub mod checksum;
pub mod dbc;
pub mod def;
pub mod diag;
pub mod edit;
pub mod expr;
pub mod history;
pub mod identity;
pub mod mapunits;
pub mod moddata;
pub mod rom;
pub mod romxml;
pub mod sidecar;
pub mod table;
pub mod tires;
pub mod version;
pub mod xdf;
