//! Holds the conversation from the test plan with a real model, using recorded
//! speech and a simulated player, and judges the result.

mod conversation;
mod player;
mod speech;

pub use conversation::{Report, Verdict, converse};
pub use speech::Speech;
