use thiserror::Error;

#[derive(Debug, Error)]
pub enum PdfPortError {
    #[error("invalid PDF header or structure: {0}")]
    InvalidPdf(String),

    #[error("unsupported PDF feature: {0}")]
    Unsupported(String),

    #[error("compression/decompression error: {0}")]
    Compression(String),

    #[error("missing required PDF object {0} {1} R")]
    MissingObject(u32, u16),

    #[error("not a PDF Portfolio (missing /Collection dictionary)")]
    NotAPortfolio,

    #[error("file not found in portfolio: {0}")]
    FileNotFound(String),

    #[error("folder not found in portfolio: {0}")]
    FolderNotFound(i64),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

pub type Result<T> = std::result::Result<T, PdfPortError>;
