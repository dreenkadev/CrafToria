pub mod codec;
pub mod document;
pub mod media;
pub mod service;

pub use document::{DocumentExtractOptions, DocumentFormat, ExtractedDocument, extract_document};
pub use media::{
    AudioFormat, ImageFormat, ValidatedAudio, ValidatedImage, decode_inline_media,
    validate_audio_bytes, validate_image_bytes,
};
pub use service::{
    AnalyzeImageInput, AudioTranscriptOutcome, GenerateImageInput, GeneratedImageOutcome,
    MediaSource, MultimodalService, PreparedAudio, PreparedImage, SpeechSynthesisOutcome,
    SynthesizeSpeechInput, TranscribeAudioInput, VisionAnalysisOutcome,
};
