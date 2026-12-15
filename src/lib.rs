pub mod cite;
pub mod config;
pub mod corrections;
pub mod export;
pub mod gather;
pub mod git;
pub mod guards;
pub mod mask;
pub mod model;
pub mod outline;
pub mod propose;
pub mod relate;
pub mod report;
pub mod runnables;
pub mod serve;
pub mod steps;

pub type Result<T> = std::result::Result<T, String>;
