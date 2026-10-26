//! REK Video Clipper services, independent of the editor: YouTube download (yt-dlp), caption
//! transcripts, and the local AI that finds a section in a transcript (llama.cpp server).
//! Nothing here depends on the editor crates, so it is unit-testable on its own.
pub mod gpu;
pub mod job;
pub mod llm;
pub mod models;
pub mod options;
pub mod paths;
pub mod projectfs;
pub mod subs;
pub mod transcript;
pub mod ytdlp;
