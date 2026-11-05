//! Tool registry, outer-sandbox gateway and (later) web search.

mod kill; // retarget Task 3
pub use kill::KillSwitch; // retarget Task 3
// v0 Task 5
pub mod gateway;
pub mod tools;
pub use gateway::{Dispatch, Gateway, GatewayRecord, ToolOutcome, ToolRequest};
