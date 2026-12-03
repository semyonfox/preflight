#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{tool} not found: install ffmpeg or set {env}")]
    ToolNotFound {
        tool: &'static str,
        env: &'static str,
    },

    #[error("{tool} failed ({status}): {stderr}")]
    ToolFailed {
        tool: &'static str,
        status: String,
        stderr: String,
    },

    // the cause goes in the message rather than the source chain: the cli
    // prints the chain and the app doesn't, and once in each is enough
    #[error("could not parse {what}: {cause}")]
    Json {
        what: &'static str,
        cause: serde_json::Error,
    },

    #[error("{what}: {detail}")]
    Probe { what: &'static str, detail: String },

    #[error("preset {path}: {cause}")]
    Preset { path: String, cause: String },

    #[error("unknown preset {0}: run `preflight presets` to list the bundled ones")]
    UnknownPreset(String),

    #[error("{0} has no audio stream")]
    NoAudio(String),

    #[error("audio stream {requested} doesn't exist: the file has {available}")]
    AudioStreamOutOfRange { requested: usize, available: usize },

    #[error("cancelled")]
    Cancelled,

    /// a bug: an analyser panicked. never a cancel, so the app says so
    #[error("the {what} analysis stopped unexpectedly: {detail}")]
    Crashed { what: &'static str, detail: String },

    #[error("{0} looks like a still picture, not a film")]
    NotAFilm(String),

    #[error("couldn't make the fixed copy: {0}")]
    Fix(String),

    #[error("couldn't make a preview: {0}")]
    Preview(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}
