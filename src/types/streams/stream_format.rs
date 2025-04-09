use crate::types::profile::StreamFormatPreference;
use crate::types::resource::Stream;
use std::cmp::Ordering;
use std::path::Path;

pub trait StreamFormatUtils {
    /// Extract file format from Stream behavior_hints.filename
    fn get_format(&self) -> Option<String>;

    /// Compare two streams based on format preferences
    fn compare_by_format(
        &self,
        other: &Self,
        format_preferences: &[StreamFormatPreference],
    ) -> Ordering;
}

impl StreamFormatUtils for Stream {
    fn get_format(&self) -> Option<String> {
        self.behavior_hints.filename.as_ref().and_then(|filename| {
            Path::new(filename)
                .extension()
                .map(|ext| ext.to_string_lossy().to_lowercase())
                .map(|ext| ext.to_string())
        })
    }

    fn compare_by_format(
        &self,
        other: &Self,
        format_preferences: &[StreamFormatPreference],
    ) -> Ordering {
        let self_format = self.get_format();
        let other_format = other.get_format();

        match (self_format, other_format) {
            (Some(self_format), Some(other_format)) => {
                // Find priorities for both formats
                let self_pref = format_preferences
                    .iter()
                    .find(|pref| pref.format == self_format && pref.enabled);

                let other_pref = format_preferences
                    .iter()
                    .find(|pref| pref.format == other_format && pref.enabled);

                match (self_pref, other_pref) {
                    (Some(self_pref), Some(other_pref)) => {
                        // Lower priority number means higher priority
                        self_pref.priority.cmp(&other_pref.priority)
                    }
                    (Some(_), None) => Ordering::Less, // Self has preference, other doesn't
                    (None, Some(_)) => Ordering::Greater, // Other has preference, self doesn't
                    (None, None) => Ordering::Equal,   // Neither has preference
                }
            }
            (Some(_), None) => Ordering::Less, // Self has format, other doesn't
            (None, Some(_)) => Ordering::Greater, // Other has format, self doesn't
            (None, None) => Ordering::Equal,   // Neither has format
        }
    }
}

pub fn sort_streams_by_format(
    streams: &mut [Stream],
    format_preferences: &[StreamFormatPreference],
    has_premium: bool,
) {
    if has_premium && !format_preferences.is_empty() {
        streams.sort_by(|a, b| a.compare_by_format(b, format_preferences));
    }
}
