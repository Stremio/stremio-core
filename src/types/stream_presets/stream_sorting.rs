use crate::types::resource::Stream;
use crate::types::stream_presets::StreamPresetsBucket;
use std::cmp::Ordering;

pub trait StreamSortingUtils {
    /// Extract keyword from Stream behavior_hints.filename
    fn get_keyword(&self) -> Option<String>;

    /// Compare two streams based on active preset's keywords
    fn compare_by_preset(&self, other: &Self, stream_presets: &StreamPresetsBucket) -> Ordering;
}

impl StreamSortingUtils for Stream {
    fn get_keyword(&self) -> Option<String> {
        // We'll return the filename itself so we can search for keywords within it
        self.behavior_hints.filename.clone()
    }

    fn compare_by_preset(&self, other: &Self, stream_presets: &StreamPresetsBucket) -> Ordering {
        // If no active preset, treat streams as equal
        let Some(active_preset_id) = &stream_presets.active_preset_id else {
            return Ordering::Equal;
        };

        // Find the active preset
        let Some(active_preset) = stream_presets
            .presets
            .iter()
            .find(|p| &p.id == active_preset_id)
        else {
            return Ordering::Equal;
        };

        // Get filenames for both streams
        let self_filename = self.get_keyword();
        let other_filename = other.get_keyword();

        match (self_filename, other_filename) {
            (Some(self_filename), Some(other_filename)) => {
                // Find which keywords from the preset appear in each filename
                let self_keyword_pos = active_preset
                    .keywords
                    .iter()
                    .position(|keyword| self_filename.contains(keyword));
                let other_keyword_pos = active_preset
                    .keywords
                    .iter()
                    .position(|keyword| other_filename.contains(keyword));

                match (self_keyword_pos, other_keyword_pos) {
                    (Some(self_pos), Some(other_pos)) => self_pos.cmp(&other_pos),
                    (Some(_), None) => Ordering::Less, // Self filename contains a preset keyword, other doesn't
                    (None, Some(_)) => Ordering::Greater, // Other filename contains a preset keyword, self doesn't
                    (None, None) => Ordering::Equal, // Neither filename contains preset keywords
                }
            }
            (Some(_), None) => Ordering::Less, // Self has filename, other doesn't
            (None, Some(_)) => Ordering::Greater, // Other has filename, self doesn't
            (None, None) => Ordering::Equal,   // Neither has filename
        }
    }
}

pub fn sort_streams_by_preset(
    streams: &mut [Stream],
    stream_presets: &StreamPresetsBucket,
    has_premium: bool,
) {
    if has_premium && stream_presets.active_preset_id.is_some() {
        streams.sort_by(|a, b| a.compare_by_preset(b, stream_presets));
    }
}

pub trait StreamFilteringUtils {
    /// Check if stream filename contains any of the preset keywords
    fn matches_preset(&self, stream_presets: &StreamPresetsBucket) -> bool;
}

impl StreamFilteringUtils for Stream {
    fn matches_preset(&self, stream_presets: &StreamPresetsBucket) -> bool {
        // If no active preset, include all streams
        let Some(active_preset_id) = &stream_presets.active_preset_id else {
            return true;
        };

        // Find the active preset
        let Some(active_preset) = stream_presets
            .presets
            .iter()
            .find(|p| &p.id == active_preset_id)
        else {
            return true;
        };

        // If no filename, exclude the stream
        let Some(filename) = &self.behavior_hints.filename else {
            return false;
        };

        // Check if filename contains any of the preset keywords
        active_preset
            .keywords
            .iter()
            .any(|keyword| filename.contains(keyword))
    }
}

pub fn filter_streams_by_preset(
    streams: &mut Vec<Stream>,
    stream_presets: &StreamPresetsBucket,
    has_premium: bool,
) {
    if has_premium && stream_presets.active_preset_id.is_some() {
        streams.retain(|stream| stream.matches_preset(stream_presets));
    }
}
