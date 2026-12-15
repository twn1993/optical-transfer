//! Static offline viewer HTML (no external network resources).

/// The self-contained viewer page. It loads `grid-data.js` from the same
/// directory and renders the grid canvas with integer CSS scaling.
pub const VIEWER_HTML: &str = include_str!("viewer.html");
