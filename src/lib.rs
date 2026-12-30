//! Everything that does not touch Windows: decoding, learning, stick maths,
//! config, and the engine that ties them together.
pub mod config;
pub mod decode;
pub mod engine;
pub mod sim;
pub mod stick;
pub mod stream;
pub mod tracker;
pub mod update;
