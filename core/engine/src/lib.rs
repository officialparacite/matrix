//! `matrix-engine`: pure, UI-agnostic Rust engine for Matrix.
pub mod graph;
pub mod kdl_nodes;
pub mod nodes;
pub mod ops;
pub mod preview;
pub mod protocol;
pub mod quoting;
pub mod session;
pub mod shfmt;

#[cfg(test)]
mod tests;
