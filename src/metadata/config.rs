use serde::Deserialize;

const DEFAULT_MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

fn default_true() -> bool {
    true
}

/// Runtime metadata collection settings combining field toggles and size caps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MetadataRuntimeConfig {
    pub fields: MetadataConfig,
    pub max_file_bytes: u64,
}

impl Default for MetadataRuntimeConfig {
    fn default() -> Self {
        Self {
            fields: MetadataConfig::default(),
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

/// Top-level `[metadata]` section in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataConfig {
    #[serde(rename = "type")]
    pub show_type: bool,
    pub size: bool,
    pub permissions: bool,
    pub owner: bool,
    pub modified: bool,

    pub octal_permissions: bool,
    pub created: bool,
    pub accessed: bool,
    pub inode: bool,
    pub hard_links: bool,
    pub full_path: bool,

    pub directory: MetadataDirectoryConfig,
    pub symlink: MetadataSymlinkConfig,
    pub text: MetadataTextConfig,
    pub image: MetadataImageConfig,
    pub pdf: MetadataPdfConfig,
    pub document: MetadataDocumentConfig,
    pub video: MetadataVideoConfig,
}

impl Default for MetadataConfig {
    fn default() -> Self {
        Self {
            show_type: true,
            size: true,
            permissions: true,
            owner: true,
            modified: true,
            octal_permissions: false,
            created: false,
            accessed: false,
            inode: false,
            hard_links: false,
            full_path: false,
            directory: MetadataDirectoryConfig::default(),
            symlink: MetadataSymlinkConfig::default(),
            text: MetadataTextConfig::default(),
            image: MetadataImageConfig::default(),
            pdf: MetadataPdfConfig::default(),
            document: MetadataDocumentConfig::default(),
            video: MetadataVideoConfig::default(),
        }
    }
}

impl MetadataConfig {
    /// Returns `true` when at least one `fs::symlink_metadata` extra stat field is enabled.
    pub const fn needs_extra_lstat(&self) -> bool {
        self.created || self.accessed || (cfg!(unix) && (self.inode || self.hard_links))
    }
}

/// Directory-specific metadata toggles (`[metadata.directory]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataDirectoryConfig {
    pub item_count: bool,
}

impl Default for MetadataDirectoryConfig {
    fn default() -> Self {
        Self { item_count: true }
    }
}

/// Symlink-specific metadata toggles (`[metadata.symlink]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataSymlinkConfig {
    pub target: bool,
    pub target_status: bool,
}

impl Default for MetadataSymlinkConfig {
    fn default() -> Self {
        Self {
            target: true,
            target_status: true,
        }
    }
}

/// Text-file metadata toggles (`[metadata.text]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataTextConfig {
    pub line_count: bool,
    pub line_endings: bool,
}

impl Default for MetadataTextConfig {
    fn default() -> Self {
        Self {
            line_count: true,
            line_endings: true,
        }
    }
}

impl MetadataTextConfig {
    /// Returns `true` when any text inspection row is enabled.
    pub const fn any_enabled(&self) -> bool {
        self.line_count || self.line_endings
    }
}

/// Image header and EXIF metadata toggles (`[metadata.image]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataImageConfig {
    pub dimensions: bool,
    pub format: bool,
    pub aspect_ratio: bool,
    pub color_space: bool,
    pub bit_depth: bool,
    pub compression: bool,
    pub chroma_subsampling: bool,
    pub exif_camera: bool,
    pub exif_date_taken: bool,
    pub exif_exposure: bool,
    pub exif_orientation: bool,
}

impl Default for MetadataImageConfig {
    fn default() -> Self {
        Self {
            dimensions: true,
            format: true,
            aspect_ratio: false,
            color_space: true,
            bit_depth: true,
            compression: false,
            chroma_subsampling: false,
            exif_camera: false,
            exif_date_taken: false,
            exif_exposure: false,
            exif_orientation: false,
        }
    }
}

impl MetadataImageConfig {
    /// Returns `true` when any lightweight image header property is enabled.
    pub const fn any_header_enabled(&self) -> bool {
        self.dimensions
            || self.format
            || self.aspect_ratio
            || self.color_space
            || self.bit_depth
            || self.compression
            || self.chroma_subsampling
    }

    /// Returns `true` when any EXIF tag is enabled.
    pub const fn any_exif_enabled(&self) -> bool {
        self.exif_camera || self.exif_date_taken || self.exif_exposure || self.exif_orientation
    }
}

/// PDF metadata toggles (`[metadata.pdf]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataPdfConfig {
    #[serde(default = "default_true")]
    pub author: bool,
    #[serde(default = "default_true")]
    pub title: bool,
    #[serde(default = "default_true")]
    pub subject: bool,
    #[serde(default = "default_true")]
    pub keywords: bool,
    #[serde(default = "default_true")]
    pub creator: bool,
    pub producer: bool,
    #[serde(default = "default_true")]
    pub version: bool,
    #[serde(default = "default_true")]
    pub page_count: bool,
    #[serde(default = "default_true")]
    pub security: bool,
    pub source: bool,
}

impl Default for MetadataPdfConfig {
    fn default() -> Self {
        Self {
            author: true,
            title: true,
            subject: true,
            keywords: true,
            creator: true,
            producer: false,
            version: true,
            page_count: true,
            security: true,
            source: false,
        }
    }
}

impl MetadataPdfConfig {
    /// Returns `true` when any PDF metadata field is enabled.
    pub const fn any_enabled(&self) -> bool {
        self.author
            || self.title
            || self.subject
            || self.keywords
            || self.creator
            || self.producer
            || self.version
            || self.page_count
            || self.security
            || self.source
    }
}

/// Office & OpenDocument (`.docx`, `.odt`, `.doc`) metadata toggles (`[metadata.document]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataDocumentConfig {
    #[serde(default = "default_true")]
    pub title: bool,
    #[serde(default = "default_true")]
    pub author: bool,
    #[serde(default = "default_true")]
    pub subject: bool,
    #[serde(default = "default_true")]
    pub keywords: bool,
    #[serde(default = "default_true")]
    pub creator: bool,
    #[serde(default = "default_true")]
    pub page_count: bool,
    #[serde(default = "default_true")]
    pub word_count: bool,
    #[serde(default = "default_true")]
    pub security: bool,
}

impl Default for MetadataDocumentConfig {
    fn default() -> Self {
        Self {
            title: true,
            author: true,
            subject: true,
            keywords: true,
            creator: true,
            page_count: true,
            word_count: true,
            security: true,
        }
    }
}

impl MetadataDocumentConfig {
    /// Returns `true` when any document metadata field is enabled.
    pub const fn any_enabled(&self) -> bool {
        self.title
            || self.author
            || self.subject
            || self.keywords
            || self.creator
            || self.page_count
            || self.word_count
            || self.security
    }
}

/// Video metadata toggles (`[metadata.video]`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(default)]
pub struct MetadataVideoConfig {
    #[serde(default = "default_true")]
    pub duration: bool,
    #[serde(default = "default_true")]
    pub resolution: bool,
    #[serde(default = "default_true")]
    pub codec: bool,
    pub frame_rate: bool,
    pub bitrate: bool,
}

impl Default for MetadataVideoConfig {
    fn default() -> Self {
        Self {
            duration: true,
            resolution: true,
            codec: true,
            frame_rate: false,
            bitrate: false,
        }
    }
}

impl MetadataVideoConfig {
    /// Returns `true` when any video metadata field is enabled.
    pub const fn any_enabled(&self) -> bool {
        self.duration || self.resolution || self.codec || self.frame_rate || self.bitrate
    }
}
