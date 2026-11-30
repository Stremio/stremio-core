use crate::types::resource::Stream;
use crate::types::stream_presets::StreamPresetsBucket;
use std::cmp::Ordering;

pub trait StreamSortingUtils {
    /// Extract searchable content from Stream (filename, title, name)
    fn get_searchable_content(&self) -> Option<String>;

    /// Compare two streams based on active preset's include rules
    fn compare_by_preset(&self, other: &Self, stream_presets: &StreamPresetsBucket) -> Ordering;
}

impl StreamSortingUtils for Stream {
    fn get_searchable_content(&self) -> Option<String> {
        let mut content = String::new();

        if let Some(ref filename) = self.behavior_hints.filename {
            content.push_str(filename);
            content.push(' ');
        }

        if let Some(ref binge_group) = self.behavior_hints.binge_group {
            content.push_str(binge_group);
            content.push(' ');
        }

        if let Some(ref description) = self.description {
            content.push_str(description);
            content.push(' ');
        }

        if let Some(ref name) = self.name {
            content.push_str(name);
        }

        if content.is_empty() {
            None
        } else {
            Some(content.to_lowercase())
        }
    }

    fn compare_by_preset(&self, other: &Self, stream_presets: &StreamPresetsBucket) -> Ordering {
        let Some((_, active_preset)) = stream_presets.get_active_preset() else {
            return Ordering::Equal;
        };

        let self_content = self.get_searchable_content();
        let other_content = other.get_searchable_content();

        match (self_content, other_content) {
            (Some(self_content), Some(other_content)) => {
                let self_include_pos = active_preset
                    .include
                    .iter()
                    .position(|pattern| self_content.contains(&pattern.to_lowercase()));
                let other_include_pos = active_preset
                    .include
                    .iter()
                    .position(|pattern| other_content.contains(&pattern.to_lowercase()));

                match (self_include_pos, other_include_pos) {
                    (Some(self_pos), Some(other_pos)) => self_pos.cmp(&other_pos),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }
}

pub fn sort_streams_by_preset(
    streams: &mut [Stream],
    stream_presets: &StreamPresetsBucket,
    has_premium: bool,
) {
    if has_premium && stream_presets.has_active_preset() {
        streams.sort_by(|a, b| a.compare_by_preset(b, stream_presets));
    }
}

pub trait StreamFilteringUtils {
    fn matches_preset(&self, stream_presets: &StreamPresetsBucket) -> bool;
}

impl StreamFilteringUtils for Stream {
    fn matches_preset(&self, stream_presets: &StreamPresetsBucket) -> bool {
        let Some((_, active_preset)) = stream_presets.get_active_preset() else {
            return true;
        };

        let Some(content) = self.get_searchable_content() else {
            return active_preset.include.is_empty() && active_preset.exclude.is_empty();
        };

        for pattern in &active_preset.exclude {
            if content.contains(&pattern.to_lowercase()) {
                return false;
            }
        }

        if !active_preset.include.is_empty() {
            return active_preset
                .include
                .iter()
                .any(|pattern| content.contains(&pattern.to_lowercase()));
        }
        true
    }
}

pub fn filter_streams_by_preset(
    streams: &mut Vec<Stream>,
    stream_presets: &StreamPresetsBucket,
    has_premium: bool,
) {
    if has_premium && stream_presets.has_active_preset() {
        streams.retain(|stream| stream.matches_preset(stream_presets));
    }
}
