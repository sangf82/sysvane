//! The UI's plain logic, ported from `desktop/src` (TypeScript) to work directly on `sysvane_wire`
//! types. No UI toolkit and no Node binding: the GPUI UI calls it directly.

#![forbid(unsafe_code)]

pub mod format;
pub mod held;
pub mod metrics;
pub mod notice;
pub mod series;
pub mod table;
pub use sysvane_wire as wire;
