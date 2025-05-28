use crate::types::resource::Stream;
use crate::types::stream_presets::StreamPresetsBucket;
use std::cmp::Ordering;
use std::path::Path;

pub trait StreamSortingUtils {
    /// Extract keyword from Stream behavior_hints.filename
    fn get_keyword(&self) -> Option<String>;

    /// Compare two streams based on active preset's keywords
    fn compare_by_preset(&self, other: &Self, stream_presets: &StreamPresetsBucket) -> Ordering;
}

impl StreamSortingUtils for Stream {
    fn get_keyword(&self) -> Option<String> {
        self.behavior_hints.filename.as_ref().and_then(|filename| {
            Path::new(filename)
                .extension()
                .map(|ext| ext.to_string_lossy().to_lowercase())
                .map(|ext| ext.to_string())
        })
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

        // Get keywords for both streams
        let self_keyword = self.get_keyword();
        let other_keyword = other.get_keyword();

        match (self_keyword, other_keyword) {
            (Some(self_keyword), Some(other_keyword)) => {
                // Find positions of keywords in preset's keywords list
                let self_pos = active_preset
                    .keywords
                    .iter()
                    .position(|k| k == &self_keyword);
                let other_pos = active_preset
                    .keywords
                    .iter()
                    .position(|k| k == &other_keyword);

                match (self_pos, other_pos) {
                    (Some(self_pos), Some(other_pos)) => self_pos.cmp(&other_pos),
                    (Some(_), None) => Ordering::Less, // Self keyword is in preset, other isn't
                    (None, Some(_)) => Ordering::Greater, // Other keyword is in preset, self isn't
                    (None, None) => Ordering::Equal,   // Neither keyword is in preset
                }
            }
            (Some(_), None) => Ordering::Less, // Self has keyword, other doesn't
            (None, Some(_)) => Ordering::Greater, // Other has keyword, self doesn't
            (None, None) => Ordering::Equal,   // Neither has keyword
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
