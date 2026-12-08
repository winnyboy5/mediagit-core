// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Image metadata extraction and analysis
//!
//! Supports:
//! - EXIF metadata (camera settings, GPS, timestamps)
//! - IPTC metadata (copyright, keywords, captions)
//! - XMP metadata (extended metadata)
//! - Format detection (PNG, JPEG, TIFF, WebP)
//! - Perceptual hashing for visual similarity detection

use crate::error::{MediaError, Result};
use image::{GenericImageView, ImageFormat};
use image_hasher::{HashAlg, HasherConfig};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use tracing::{debug, info, instrument, warn};

/// Image format enumeration
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SupportedImageFormat {
    Png,
    Jpeg,
    Tiff,
    WebP,
}

impl SupportedImageFormat {
    /// Detect format from file extension
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "tif" | "tiff" => Some(Self::Tiff),
            "webp" => Some(Self::WebP),
            _ => None,
        }
    }

    /// Convert to image crate format
    pub fn to_image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Tiff => ImageFormat::Tiff,
            Self::WebP => ImageFormat::WebP,
        }
    }
}

/// Complete image metadata including EXIF, IPTC, XMP, and perceptual hash
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageMetadata {
    /// Image dimensions
    pub width: u32,
    pub height: u32,

    /// Image format
    pub format: SupportedImageFormat,

    /// File size in bytes
    pub file_size: u64,

    /// EXIF metadata
    pub exif: Option<ExifMetadata>,

    /// IPTC metadata (keywords, copyright, etc.)
    pub iptc: Option<IptcMetadata>,

    /// XMP metadata (extended metadata)
    pub xmp: Option<XmpMetadata>,

    /// Color space information
    pub color_space: Option<String>,

    /// Bits per channel
    pub bit_depth: Option<u8>,

    /// Perceptual hash for visual similarity detection
    pub perceptual_hash: PerceptualHash,
}

/// Perceptual hash for image similarity detection
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerceptualHash {
    /// Hash algorithm used
    pub algorithm: HashAlgorithm,

    /// Hash value as base64 string
    pub hash_value: String,

    /// Hash bit size
    pub hash_size: u32,
}

impl PerceptualHash {
    /// Calculate similarity score (0.0 = completely different, 1.0 = identical)
    pub fn similarity(&self, other: &PerceptualHash) -> Option<f64> {
        if self.algorithm != other.algorithm || self.hash_size != other.hash_size {
            return None;
        }

        // image_hasher uses base64 encoding, calculate Hamming distance
        let hash_a = image_hasher::ImageHash::<Vec<u8>>::from_base64(&self.hash_value).ok()?;
        let hash_b = image_hasher::ImageHash::<Vec<u8>>::from_base64(&other.hash_value).ok()?;
        let hamming_distance = hash_a.dist(&hash_b);

        let max_distance = self.hash_size * self.hash_size;
        Some(1.0 - (hamming_distance as f64 / max_distance as f64))
    }
}

/// Hash algorithm used for perceptual hashing
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HashAlgorithm {
    /// Mean hash (average hash)
    Mean,
    /// Gradient hash
    Gradient,
    /// Double gradient hash (most robust for photos)
    DoubleGradient,
    /// Vertical gradient hash
    VertGradient,
    /// Block hash
    Blockhash,
}

/// EXIF metadata extracted from image
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExifMetadata {
    /// Camera make
    pub make: Option<String>,

    /// Camera model
    pub model: Option<String>,

    /// Lens information
    pub lens_model: Option<String>,

    /// ISO speed
    pub iso: Option<u32>,

    /// Exposure time (shutter speed)
    pub exposure_time: Option<String>,

    /// F-number (aperture)
    pub f_number: Option<f64>,

    /// Focal length
    pub focal_length: Option<f64>,

    /// Date/time original
    pub datetime_original: Option<String>,

    /// GPS latitude
    pub gps_latitude: Option<f64>,

    /// GPS longitude
    pub gps_longitude: Option<f64>,

    /// GPS altitude
    pub gps_altitude: Option<f64>,

    /// Image orientation
    pub orientation: Option<u32>,

    /// Software used
    pub software: Option<String>,

    /// Additional raw fields
    pub raw_fields: HashMap<String, String>,
}

/// IPTC metadata for image cataloging
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IptcMetadata {
    /// Keywords/tags
    pub keywords: Vec<String>,

    /// Caption/description
    pub caption: Option<String>,

    /// Copyright notice
    pub copyright: Option<String>,

    /// Creator/photographer
    pub creator: Option<String>,

    /// Credit line
    pub credit: Option<String>,

    /// Source
    pub source: Option<String>,

    /// City
    pub city: Option<String>,

    /// Country
    pub country: Option<String>,
}

/// XMP metadata (extensible metadata)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XmpMetadata {
    /// Rating (0-5 stars typically)
    pub rating: Option<u8>,

    /// Color label
    pub color_label: Option<String>,

    /// Edit history
    pub history: Vec<String>,

    /// Additional XMP fields
    pub raw_fields: HashMap<String, String>,
}

/// Image metadata parser
pub struct ImageMetadataParser;

impl ImageMetadataParser {
    /// Parse complete image metadata from file
    #[instrument(skip(data), fields(size = data.len()))]
    pub async fn parse(data: &[u8], filename: &str) -> Result<ImageMetadata> {
        debug!("Parsing image metadata for {}", filename);

        // Detect format
        let format = Self::detect_format(data, filename)?;
        debug!("Detected format: {:?}", format);

        // Parse basic image information
        let img =
            image::load_from_memory(data).map_err(|e| MediaError::ImageError(e.to_string()))?;

        let (width, height) = img.dimensions();
        let file_size = data.len() as u64;

        // Calculate perceptual hash
        info!("Calculating perceptual hash for {}", filename);
        let perceptual_hash = Self::calculate_perceptual_hash(&img)?;
        debug!(
            "Perceptual hash calculated: {} (algorithm: {:?})",
            perceptual_hash.hash_value, perceptual_hash.algorithm
        );

        // Extract EXIF if present
        let exif = Self::extract_exif(data).await.ok();

        // Extract IPTC if present
        let iptc = Self::extract_iptc(data).await.ok();

        // Extract XMP if present
        let xmp = Self::extract_xmp(data).await.ok();

        // Determine color space
        let color_space = Some(format!("{:?}", img.color()));

        // Bit depth (simplified)
        let bit_depth = Some(8); // Most common, could be detected more accurately

        Ok(ImageMetadata {
            width,
            height,
            format,
            file_size,
            exif,
            iptc,
            xmp,
            color_space,
            bit_depth,
            perceptual_hash,
        })
    }

    /// Width, height and lowercase format name from the header only: no pixel
    /// decode, no hash, no EXIF. For one-line summaries (`status`, `show`).
    pub fn header_dims(data: &[u8], filename: &str) -> Result<(u32, u32, String)> {
        let format = Self::detect_format(data, filename)?;
        let (w, h) = image::ImageReader::new(Cursor::new(data))
            .with_guessed_format()
            .map_err(|e| MediaError::ImageError(e.to_string()))?
            .into_dimensions()
            .map_err(|e| MediaError::ImageError(e.to_string()))?;
        Ok((w, h, format!("{format:?}").to_lowercase()))
    }

    /// Calculate perceptual hash for an image
    fn calculate_perceptual_hash(img: &image::DynamicImage) -> Result<PerceptualHash> {
        // Use DoubleGradient (DCT-like) for best robustness
        let hasher = HasherConfig::new()
            .hash_size(8, 8) // 8x8 = 64-bit hash
            .hash_alg(HashAlg::DoubleGradient)
            .to_hasher();

        // With image 0.23 matching img_hash 3.2, DynamicImage works directly
        let hash = hasher.hash_image(img);
        let hash_value = hash.to_base64();

        Ok(PerceptualHash {
            algorithm: HashAlgorithm::DoubleGradient,
            hash_value,
            hash_size: 8,
        })
    }

    /// Detect image format from data
    fn detect_format(data: &[u8], filename: &str) -> Result<SupportedImageFormat> {
        // Try extension first
        // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- no fs access (extension only)
        if let Some(ext) = Path::new(filename).extension()
            && let Some(format) = SupportedImageFormat::from_extension(ext.to_str().unwrap_or(""))
        {
            return Ok(format);
        }

        // Detect from magic bytes
        let format =
            image::guess_format(data).map_err(|e| MediaError::ImageError(e.to_string()))?;

        match format {
            ImageFormat::Png => Ok(SupportedImageFormat::Png),
            ImageFormat::Jpeg => Ok(SupportedImageFormat::Jpeg),
            ImageFormat::Tiff => Ok(SupportedImageFormat::Tiff),
            ImageFormat::WebP => Ok(SupportedImageFormat::WebP),
            _ => Err(MediaError::UnsupportedFormat(format!("{:?}", format))),
        }
    }

    /// Extract EXIF metadata
    #[instrument(skip(data))]
    async fn extract_exif(data: &[u8]) -> Result<ExifMetadata> {
        let mut cursor = Cursor::new(data);
        let exif_reader = exif::Reader::new();

        let exif = exif_reader
            .read_from_container(&mut cursor)
            .map_err(|e| MediaError::ExifError(e.to_string()))?;

        let mut metadata = ExifMetadata {
            make: None,
            model: None,
            lens_model: None,
            iso: None,
            exposure_time: None,
            f_number: None,
            focal_length: None,
            datetime_original: None,
            gps_latitude: None,
            gps_longitude: None,
            gps_altitude: None,
            orientation: None,
            software: None,
            raw_fields: HashMap::new(),
        };

        // Extract common fields
        for field in exif.fields() {
            let tag = field.tag;
            let value = field.display_value().to_string();

            match tag {
                exif::Tag::Make => metadata.make = Some(value),
                exif::Tag::Model => metadata.model = Some(value),
                exif::Tag::LensModel => metadata.lens_model = Some(value),
                exif::Tag::PhotographicSensitivity => {
                    metadata.iso = value.parse().ok();
                }
                exif::Tag::ExposureTime => metadata.exposure_time = Some(value),
                exif::Tag::FNumber => {
                    metadata.f_number = value.parse().ok();
                }
                exif::Tag::FocalLength => {
                    metadata.focal_length = value.parse().ok();
                }
                exif::Tag::DateTimeOriginal => metadata.datetime_original = Some(value),
                exif::Tag::Orientation => {
                    metadata.orientation = value.parse().ok();
                }
                exif::Tag::Software => metadata.software = Some(value),
                _ => {
                    // Store other fields
                    metadata.raw_fields.insert(format!("{:?}", tag), value);
                }
            }
        }

        debug!(
            "Extracted EXIF metadata with {} raw fields",
            metadata.raw_fields.len()
        );
        Ok(metadata)
    }

    /// Extract IPTC metadata from image data
    /// IPTC-IIM is typically stored in JPEG APP13 segment with "Photoshop 3.0" marker
    #[instrument(skip(data))]
    async fn extract_iptc(data: &[u8]) -> Result<IptcMetadata> {
        let mut metadata = IptcMetadata {
            keywords: Vec::new(),
            caption: None,
            copyright: None,
            creator: None,
            credit: None,
            source: None,
            city: None,
            country: None,
        };

        // Look for IPTC data in JPEG APP13 segment
        // Marker: 0xFF 0xED followed by "Photoshop 3.0\0" and "8BIM" blocks
        if let Some(iptc_data) = Self::find_iptc_segment(data) {
            // Parse IPTC-IIM records
            // Format: 0x1C (marker) + record_number (1 byte) + dataset_number (1 byte) + size (2 bytes) + data
            let mut pos = 0;
            while pos + 5 <= iptc_data.len() {
                if iptc_data[pos] != 0x1C {
                    pos += 1;
                    continue;
                }

                let record = iptc_data[pos + 1];
                let dataset = iptc_data[pos + 2];
                let size = u16::from_be_bytes([iptc_data[pos + 3], iptc_data[pos + 4]]) as usize;

                if pos + 5 + size > iptc_data.len() {
                    break;
                }

                let value_data = &iptc_data[pos + 5..pos + 5 + size];
                if let Ok(value) = String::from_utf8(value_data.to_vec()) {
                    // Record 2 contains application records
                    if record == 2 {
                        match dataset {
                            25 => metadata.keywords.push(value),     // Keywords
                            120 => metadata.caption = Some(value),   // Caption
                            116 => metadata.copyright = Some(value), // Copyright
                            80 => metadata.creator = Some(value),    // By-line (creator)
                            110 => metadata.credit = Some(value),    // Credit
                            115 => metadata.source = Some(value),    // Source
                            90 => metadata.city = Some(value),       // City
                            101 => metadata.country = Some(value),   // Country
                            _ => {}
                        }
                    }
                }

                pos += 5 + size;
            }
        }

        if !metadata.keywords.is_empty() || metadata.caption.is_some() {
            debug!(
                "Extracted IPTC metadata with {} keywords",
                metadata.keywords.len()
            );
        }

        Ok(metadata)
    }

    /// Find IPTC segment in JPEG data
    fn find_iptc_segment(data: &[u8]) -> Option<&[u8]> {
        // Look for APP13 marker (0xFF 0xED) followed by "Photoshop 3.0\0"
        let photoshop_marker = b"Photoshop 3.0\0";
        let iptc_marker = b"8BIM\x04\x04"; // IPTC-IIM resource ID

        for i in 0..data.len().saturating_sub(14) {
            if data[i] == 0xFF && data[i + 1] == 0xED {
                // Found APP13
                if i + 4 + photoshop_marker.len() <= data.len() {
                    let segment_len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
                    if i + 4 + segment_len <= data.len() {
                        let segment = &data[i + 4..i + 4 + segment_len];
                        // Look for 8BIM marker within segment
                        for j in 0..segment.len().saturating_sub(6) {
                            if segment[j..].starts_with(iptc_marker) {
                                // Found IPTC block, return data after header
                                let header_len = 12; // Approximate header size
                                if j + header_len < segment.len() {
                                    return Some(&segment[j + header_len..]);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// Extract XMP metadata from image data
    /// XMP is stored as XML in JPEG APP1 segment with "http://ns.adobe.com/xap/1.0/" namespace
    #[instrument(skip(data))]
    async fn extract_xmp(data: &[u8]) -> Result<XmpMetadata> {
        let mut metadata = XmpMetadata {
            rating: None,
            color_label: None,
            history: Vec::new(),
            raw_fields: HashMap::new(),
        };

        // Look for XMP data in JPEG APP1 segment
        let xmp_marker = b"http://ns.adobe.com/xap/1.0/\0";

        for i in 0..data.len().saturating_sub(xmp_marker.len() + 4) {
            if data[i] == 0xFF && data[i + 1] == 0xE1 {
                // Found APP1
                let segment_len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
                if i + 4 + segment_len <= data.len() {
                    let segment = &data[i + 4..i + 4 + segment_len];
                    if segment.starts_with(xmp_marker) {
                        // Extract XMP XML
                        let xmp_xml = &segment[xmp_marker.len()..];
                        if let Ok(xmp_str) = std::str::from_utf8(xmp_xml) {
                            // Parse rating (xmp:Rating)
                            if let Some(rating) = Self::extract_xmp_field(xmp_str, "xmp:Rating") {
                                metadata.rating = rating.parse().ok();
                            }

                            // Parse color label (xmp:Label)
                            if let Some(label) = Self::extract_xmp_field(xmp_str, "xmp:Label") {
                                metadata.color_label = Some(label);
                            }

                            // Parse history entries (stEvt:action in xmpMM:History)
                            let history_re =
                                regex_lite::Regex::new(r#"stEvt:action="([^"]+)""#).ok();
                            if let Some(re) = history_re {
                                for cap in re.captures_iter(xmp_str) {
                                    if let Some(action) = cap.get(1) {
                                        metadata.history.push(action.as_str().to_string());
                                    }
                                }
                            }

                            // Extract other common fields
                            for field in &[
                                "dc:creator",
                                "dc:title",
                                "dc:description",
                                "photoshop:Credit",
                            ] {
                                if let Some(value) = Self::extract_xmp_field(xmp_str, field) {
                                    metadata.raw_fields.insert(field.to_string(), value);
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }

        if metadata.rating.is_some() || !metadata.history.is_empty() {
            debug!(
                "Extracted XMP metadata with {} history entries",
                metadata.history.len()
            );
        }

        Ok(metadata)
    }

    /// Extract a field value from XMP XML
    fn extract_xmp_field(xmp: &str, field: &str) -> Option<String> {
        // Try attribute format: field="value"
        let attr_pattern = format!(r#"{}="([^"]+)""#, field);
        if let Ok(re) = regex_lite::Regex::new(&attr_pattern)
            && let Some(cap) = re.captures(xmp)
            && let Some(m) = cap.get(1)
        {
            return Some(m.as_str().to_string());
        }

        // Try element format: <field>value</field>
        let elem_pattern = format!(r#"<{}[^>]*>([^<]+)</{}>"#, field, field);
        if let Ok(re) = regex_lite::Regex::new(&elem_pattern)
            && let Some(cap) = re.captures(xmp)
            && let Some(m) = cap.get(1)
        {
            return Some(m.as_str().to_string());
        }

        None
    }

    /// Compare two image metadata for merge intelligence
    pub fn compare_metadata(
        base: &ImageMetadata,
        ours: &ImageMetadata,
        theirs: &ImageMetadata,
    ) -> MetadataComparison {
        MetadataComparison {
            dimensions_changed: (ours.width, ours.height) != (base.width, base.height)
                || (theirs.width, theirs.height) != (base.width, base.height),
            format_changed: ours.format != base.format || theirs.format != base.format,
            size_delta_ours: ours.file_size as i64 - base.file_size as i64,
            size_delta_theirs: theirs.file_size as i64 - base.file_size as i64,
            both_modified_exif: base.exif.is_some() && ours.exif.is_some() && theirs.exif.is_some(),
        }
    }

    /// Check if two images can be auto-merged based on perceptual similarity
    ///
    /// Auto-merge is possible when:
    /// - Images are visually identical (high perceptual similarity)
    /// - Only metadata has changed (EXIF, IPTC, XMP)
    /// - Dimensions remain the same
    ///
    /// Similarity threshold: 0.95 (95% similar for auto-merge)
    pub fn can_auto_merge(
        base: &ImageMetadata,
        ours: &ImageMetadata,
        theirs: &ImageMetadata,
    ) -> MergeDecision {
        const SIMILARITY_THRESHOLD: f64 = 0.95;

        // Check dimensions - must match for auto-merge
        if (ours.width, ours.height) != (base.width, base.height)
            || (theirs.width, theirs.height) != (base.width, base.height)
        {
            warn!("Image dimensions changed - manual review required");
            return MergeDecision::ManualReview(vec![
                "Image dimensions changed - dimensions must match for auto-merge".to_string(),
            ]);
        }

        // Calculate perceptual similarity
        let ours_similarity = ours
            .perceptual_hash
            .similarity(&base.perceptual_hash)
            .unwrap_or(0.0);

        let theirs_similarity = theirs
            .perceptual_hash
            .similarity(&base.perceptual_hash)
            .unwrap_or(0.0);

        debug!(
            "Perceptual similarity - ours: {:.2}%, theirs: {:.2}%",
            ours_similarity * 100.0,
            theirs_similarity * 100.0
        );

        // If both versions are visually similar to base (only metadata changed)
        if ours_similarity >= SIMILARITY_THRESHOLD && theirs_similarity >= SIMILARITY_THRESHOLD {
            // Check if the visual content is the same in both versions
            let ours_theirs_similarity = ours
                .perceptual_hash
                .similarity(&theirs.perceptual_hash)
                .unwrap_or(0.0);

            if ours_theirs_similarity >= SIMILARITY_THRESHOLD {
                info!(
                    "Images are visually identical ({:.2}% similarity) - auto-merge metadata",
                    ours_theirs_similarity * 100.0
                );
                return MergeDecision::AutoMerge;
            }
        }

        // If either version has significant visual changes, require manual review
        let mut conflicts = Vec::new();

        if ours_similarity < SIMILARITY_THRESHOLD {
            conflicts.push(format!(
                "Ours version has significant visual changes ({:.2}% similarity to base)",
                ours_similarity * 100.0
            ));
        }

        if theirs_similarity < SIMILARITY_THRESHOLD {
            conflicts.push(format!(
                "Theirs version has significant visual changes ({:.2}% similarity to base)",
                theirs_similarity * 100.0
            ));
        }

        if conflicts.is_empty() {
            conflicts.push("Images are visually different - manual review required".to_string());
        }

        warn!("Image conflicts detected: {:?}", conflicts);
        MergeDecision::ManualReview(conflicts)
    }

    /// Merge image metadata (prefer 'ours' version with intelligent merging)
    pub fn merge_metadata(
        _base: &ImageMetadata,
        ours: &ImageMetadata,
        theirs: &ImageMetadata,
    ) -> Result<ImageMetadata> {
        info!("Merging image metadata - preferring 'ours' version with intelligent merge");

        // Start with 'ours' as base
        let mut merged = ours.clone();

        // Merge EXIF metadata intelligently
        if let (Some(ours_exif), Some(theirs_exif)) = (&ours.exif, &theirs.exif) {
            let mut merged_exif = ours_exif.clone();

            // Prefer non-None values from theirs if ours is None
            if merged_exif.make.is_none() {
                merged_exif.make = theirs_exif.make.clone();
            }
            if merged_exif.model.is_none() {
                merged_exif.model = theirs_exif.model.clone();
            }
            if merged_exif.lens_model.is_none() {
                merged_exif.lens_model = theirs_exif.lens_model.clone();
            }
            if merged_exif.software.is_none() {
                merged_exif.software = theirs_exif.software.clone();
            }

            // Merge raw_fields - combine both
            for (key, value) in &theirs_exif.raw_fields {
                merged_exif
                    .raw_fields
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }

            merged.exif = Some(merged_exif);
        } else if theirs.exif.is_some() {
            // If ours has no EXIF but theirs does, use theirs
            merged.exif = theirs.exif.clone();
        }

        // Merge IPTC metadata
        if let (Some(ours_iptc), Some(theirs_iptc)) = (&ours.iptc, &theirs.iptc) {
            let mut merged_iptc = ours_iptc.clone();

            // Merge keywords - combine both
            let mut keywords_set: std::collections::HashSet<String> =
                ours_iptc.keywords.iter().cloned().collect();
            keywords_set.extend(theirs_iptc.keywords.iter().cloned());
            merged_iptc.keywords = keywords_set.into_iter().collect();

            // Prefer non-None values
            if merged_iptc.caption.is_none() {
                merged_iptc.caption = theirs_iptc.caption.clone();
            }
            if merged_iptc.copyright.is_none() {
                merged_iptc.copyright = theirs_iptc.copyright.clone();
            }
            if merged_iptc.creator.is_none() {
                merged_iptc.creator = theirs_iptc.creator.clone();
            }

            merged.iptc = Some(merged_iptc);
        } else if theirs.iptc.is_some() {
            merged.iptc = theirs.iptc.clone();
        }

        // Merge XMP metadata
        if let (Some(ours_xmp), Some(theirs_xmp)) = (&ours.xmp, &theirs.xmp) {
            let mut merged_xmp = ours_xmp.clone();

            // Prefer ours rating unless theirs is higher
            if let Some(theirs_rating) = theirs_xmp.rating {
                if let Some(ours_rating) = ours_xmp.rating {
                    merged_xmp.rating = Some(ours_rating.max(theirs_rating));
                } else {
                    merged_xmp.rating = Some(theirs_rating);
                }
            }

            // Combine edit history
            let mut history_set: std::collections::HashSet<String> =
                ours_xmp.history.iter().cloned().collect();
            history_set.extend(theirs_xmp.history.iter().cloned());
            merged_xmp.history = history_set.into_iter().collect();

            // Merge raw_fields
            for (key, value) in &theirs_xmp.raw_fields {
                merged_xmp
                    .raw_fields
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }

            merged.xmp = Some(merged_xmp);
        } else if theirs.xmp.is_some() {
            merged.xmp = theirs.xmp.clone();
        }

        Ok(merged)
    }
}

/// Image merge decision
#[derive(Debug, Clone)]
pub enum MergeDecision {
    /// Images are visually identical, can auto-merge metadata
    AutoMerge,
    /// Images have visual differences, needs manual review
    ManualReview(Vec<String>),
}

/// Result of metadata comparison for merge decisions
#[derive(Debug, Clone)]
pub struct MetadataComparison {
    /// Whether image dimensions changed
    pub dimensions_changed: bool,

    /// Whether format changed
    pub format_changed: bool,

    /// Size change in ours branch
    pub size_delta_ours: i64,

    /// Size change in theirs branch
    pub size_delta_theirs: i64,

    /// Both sides modified EXIF
    pub both_modified_exif: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_detection() {
        assert_eq!(
            SupportedImageFormat::from_extension("png"),
            Some(SupportedImageFormat::Png)
        );
        assert_eq!(
            SupportedImageFormat::from_extension("jpg"),
            Some(SupportedImageFormat::Jpeg)
        );
        assert_eq!(
            SupportedImageFormat::from_extension("webp"),
            Some(SupportedImageFormat::WebP)
        );
    }

    #[tokio::test]
    async fn header_dims_match_full_parse() {
        let img = image::RgbImage::from_pixel(7, 3, image::Rgb([10, 20, 30]));
        for (fmt, name) in [(ImageFormat::Png, "a.png"), (ImageFormat::Jpeg, "a.jpg")] {
            let mut buf = Cursor::new(Vec::new());
            img.write_to(&mut buf, fmt).unwrap();
            let data = buf.into_inner();
            let full = ImageMetadataParser::parse(&data, name).await.unwrap();
            let (w, h, f) = ImageMetadataParser::header_dims(&data, name).unwrap();
            assert_eq!((w, h), (full.width, full.height), "{name}");
            assert_eq!(f, format!("{:?}", full.format).to_lowercase(), "{name}");
        }
    }

    #[tokio::test]
    async fn test_metadata_structure() {
        // Test that metadata structures serialize properly
        let metadata = ImageMetadata {
            width: 1920,
            height: 1080,
            format: SupportedImageFormat::Png,
            file_size: 1024,
            exif: None,
            iptc: None,
            xmp: None,
            color_space: Some("RGB".to_string()),
            bit_depth: Some(8),
            perceptual_hash: PerceptualHash {
                algorithm: HashAlgorithm::DoubleGradient,
                hash_value: "test_hash_value".to_string(),
                hash_size: 8,
            },
        };

        let json = serde_json::to_string(&metadata).unwrap();
        assert!(json.contains("1920"));
        assert!(json.contains("Png"));
        assert!(json.contains("DoubleGradient"));
    }
}
