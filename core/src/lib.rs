//! The Assistant's core: talks to FastFlowLM, runs the agent loop and tools,
//! and keeps memory, skills and chats. `assistantd` exposes it over D-Bus.

pub mod activity;
pub mod agent;
pub mod chat_eval;
pub mod context;
pub mod eval;
pub mod flm;
pub mod mcp;
pub mod paths;
pub mod reminders;
pub mod repair;
pub mod search;
pub mod service;
pub mod store;
pub mod tool;
pub mod tools;

#[cfg(test)]
mod fake_flm;
