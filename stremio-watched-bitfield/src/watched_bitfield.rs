use crate::{BitField8, Error};
use std::{
    fmt::{self, Display},
    str::FromStr,
    sync::{Arc, OnceLock},
};

/// (De)Serializable field that tracks which videos have been watched
/// and the latest one watched.
///
/// This is a [`WatchedBitField`] compatible field, (de)serialized
/// without the knowledge of `videos_ids`.
///
/// `{anchor:video_id}:{anchor_length}:{bitfield8}`
///
/// # Examples
///
/// ```
/// use stremio_watched_bitfield::WatchedField;
///
/// // `tt2934286:1:5` - anchor video id
/// // `5` - anchor video length
/// // `eJyTZwAAAEAAIA==` - BitField8
///
/// let watched = "tt2934286:1:5:5:eJyTZwAAAEAAIA=="
///     .parse::<WatchedField>()
///     .expect("Should parse");
/// ```
#[derive(Clone)]
pub struct WatchedField {
    /// The anchor video id
    ///
    /// Indicates which is the last watched video id.
    anchor_video: String,
    /// The length from the beginning of the `BitField8` to the last
    /// watched video.
    anchor_length: usize,
    bitfield: BitField8,
    serialized: Arc<OnceLock<String>>,
}

impl WatchedField {
    /// The last watched video in the original list, if the field has any watched videos.
    pub fn watched_anchor(&self) -> Option<&str> {
        let index = self.anchor_length.checked_sub(1)?;
        self.bitfield
            .get(index)
            .then_some(self.anchor_video.as_str())
    }

    fn serialized(&self) -> Result<&str, std::io::Error> {
        if let Some(serialized) = self.serialized.get() {
            return Ok(serialized);
        }
        let bitfield = String::try_from(&self.bitfield)?;
        let serialized = format!("{}:{}:{}", self.anchor_video, self.anchor_length, bitfield);
        Ok(self.serialized.get_or_init(|| serialized))
    }
}

impl fmt::Debug for WatchedField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WatchedField")
            .field("anchor_video", &self.anchor_video)
            .field("anchor_length", &self.anchor_length)
            .field("bitfield", &self.bitfield)
            .finish()
    }
}

impl PartialEq for WatchedField {
    fn eq(&self, other: &Self) -> bool {
        self.anchor_video == other.anchor_video
            && self.anchor_length == other.anchor_length
            && self.bitfield == other.bitfield
    }
}

impl Eq for WatchedField {}

impl Display for WatchedField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.serialized().map_err(|_| fmt::Error)?)
    }
}

impl From<WatchedBitField> for WatchedField {
    fn from(watched_bit_field: WatchedBitField) -> Self {
        let last_id = watched_bit_field.bitfield.last_index_of(true).unwrap_or(0);
        let last_video_id = watched_bit_field
            .video_ids
            .get(last_id)
            .map_or_else(|| "undefined".to_string(), |id| id.clone());

        Self {
            anchor_video: last_video_id,
            anchor_length: last_id + 1,
            bitfield: watched_bit_field.bitfield,
            serialized: Arc::default(),
        }
    }
}

impl FromStr for WatchedField {
    type Err = Error;

    fn from_str(string: &str) -> Result<Self, Self::Err> {
        // serialized is formed by {id}:{len}:{serializedBuf}, but since {id} might contain : we have to pop gradually and then keep the rest
        let mut components = string.split(':').collect::<Vec<&str>>();

        if components.len() < 3 {
            return Err(Error("Not enough components".to_string()));
        }
        let bitfield_buf = components
            .pop()
            .ok_or("Cannot obtain the serialized data")?
            .to_string();

        let anchor_length = components
            .pop()
            .ok_or("Cannot obtain the length field")?
            .parse::<usize>()?;
        let anchor_video_id = components.join(":");

        let bitfield = BitField8::try_from((bitfield_buf, None))?;

        Ok(Self {
            bitfield,
            anchor_video: anchor_video_id,
            anchor_length,
            serialized: Arc::new(OnceLock::from(string.to_owned())),
        })
    }
}

/// Tracks which videos have been watched.
///
/// Serialized in the format `{id}:{len}:{serializedBuf}` but since `{id}`
/// might contain `:` we pop gradually and then keep the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedBitField {
    bitfield: BitField8,
    video_ids: Arc<[String]>,
    indices_by_id: Arc<[usize]>,
}

impl WatchedBitField {
    pub fn construct_from_array(arr: Vec<bool>, video_ids: Vec<String>) -> WatchedBitField {
        let mut bitfield = BitField8::new(video_ids.len());
        for (i, val) in arr.iter().enumerate() {
            bitfield.set(i, *val);
        }

        Self::new(bitfield, video_ids)
    }

    pub fn new(bitfield: BitField8, video_ids: Vec<String>) -> WatchedBitField {
        let mut indices_by_id: Vec<_> = (0..video_ids.len()).collect();
        indices_by_id.sort_by(|&a, &b| video_ids[a].cmp(&video_ids[b]));
        Self {
            bitfield,
            video_ids: video_ids.into(),
            indices_by_id: indices_by_id.into(),
        }
    }

    pub fn construct_with_videos(
        watched_field: WatchedField,
        video_ids: Vec<String>,
    ) -> Result<WatchedBitField, Error> {
        // We can shift the bitmap in any direction, as long as we can find the anchor video
        if let Some(anchor_video_idx) = video_ids
            .iter()
            .position(|s| s == &watched_field.anchor_video)
        {
            // TODO: replace with `usize` and `checked_sub` when more tests are added for negative ids
            let offset = watched_field.anchor_length as i32 - anchor_video_idx as i32 - 1;
            let bitfield = watched_field.bitfield;

            // in case of an previous empty array, this will be 0
            if offset != 0 {
                // Resize the buffer
                let len = video_ids.len();
                let mut resized_wbf = Self::new(BitField8::new(len), video_ids);

                // rewrite the old buf into the new one, applying the offset
                for i in 0..len {
                    // TODO: Check what will happen if we change it to `usize`
                    let id_in_prev = i as i32 + offset;
                    if id_in_prev >= 0 && (id_in_prev as usize) < bitfield.length {
                        resized_wbf.set(i, bitfield.get(id_in_prev as usize));
                    }
                }
                Ok(resized_wbf)
            } else {
                let bitfield = BitField8::new_with_values(bitfield.values, Some(video_ids.len()));
                Ok(Self::new(bitfield, video_ids))
            }
        } else {
            // videoId could not be found, return a totally blank buf
            Ok(Self::new(BitField8::new(video_ids.len()), video_ids))
        }
    }

    pub fn construct_and_resize(
        serialized: &str,
        video_ids: Vec<String>,
    ) -> Result<WatchedBitField, Error> {
        // note: videoIds.length could only be >= from serialized lastLength
        // should we assert?
        // we might also wanna assert that the bitfield.length for the returned wb is the same sa videoIds.length

        let watched_field = serialized.parse()?;

        Self::construct_with_videos(watched_field, video_ids)
    }

    pub fn get(&self, idx: usize) -> bool {
        self.bitfield.get(idx)
    }

    fn video_position(&self, video_id: &str) -> Option<usize> {
        let at = self
            .indices_by_id
            .partition_point(|&index| self.video_ids[index].as_str() < video_id);
        self.indices_by_id
            .get(at)
            .copied()
            .filter(|&index| self.video_ids[index] == video_id)
    }

    pub fn get_video(&self, video_id: &str) -> bool {
        if let Some(pos) = self.video_position(video_id) {
            self.bitfield.get(pos)
        } else {
            false
        }
    }
    pub fn all_watched(&self) -> bool {
        // self.video_ids.iter()
        todo!()
    }

    pub fn set(&mut self, idx: usize, v: bool) {
        self.bitfield.set(idx, v);
    }

    pub fn set_video(&mut self, video_id: &str, v: bool) {
        if let Some(pos) = self.video_position(video_id) {
            self.bitfield.set(pos, v);
        }
    }
}

impl fmt::Display for WatchedBitField {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let packed = String::try_from(&self.bitfield).expect("bitfield failed to compress");
        let last_id = self.bitfield.last_index_of(true).unwrap_or(0);
        let last_video_id = self
            .video_ids
            .get(last_id)
            .map_or("undefined", |id| id.as_str());

        write!(f, "{}:{}:{}", last_video_id, last_id + 1, packed)
    }
}

impl From<WatchedBitField> for BitField8 {
    fn from(watched: WatchedBitField) -> Self {
        watched.bitfield
    }
}

/// Module containing all the impls of the `serde` feature
#[cfg(feature = "serde")]
mod serde {
    use std::str::FromStr;

    use serde::{de, ser, Serialize};

    use super::WatchedField;

    impl<'de> serde::Deserialize<'de> for WatchedField {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            let serialized = String::deserialize(deserializer)?;

            WatchedField::from_str(&serialized).map_err(de::Error::custom)
        }
    }

    impl Serialize for WatchedField {
        fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            serializer.serialize_str(self.serialized().map_err(ser::Error::custom)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{BitField8, WatchedBitField, WatchedField};

    #[test]
    fn parse_and_modify() {
        let videos = [
            "tt2934286:1:1",
            "tt2934286:1:2",
            "tt2934286:1:3",
            "tt2934286:1:4",
            "tt2934286:1:5",
            "tt2934286:1:6",
            "tt2934286:1:7",
            "tt2934286:1:8",
            "tt2934286:1:9",
        ];
        let watched = "tt2934286:1:5:5:eJyTZwAAAEAAIA==";
        let mut wb = WatchedBitField::construct_and_resize(
            watched,
            videos.iter().map(|v| v.to_string()).collect(),
        )
        .unwrap();

        assert!(wb.get_video("tt2934286:1:5"));
        assert!(!wb.get_video("tt2934286:1:6"));

        assert_eq!(watched, wb.to_string());

        wb.set_video("tt2934286:1:6", true);
        assert!(wb.get_video("tt2934286:1:6"));
    }

    #[test]
    fn construct_from_array() {
        let arr = vec![false; 500];
        let mut video_ids = vec![];
        for i in 1..500 {
            video_ids.push(format!("tt2934286:1:{}", i));
        }
        let mut wb = WatchedBitField::construct_from_array(arr, video_ids.clone());

        // All should be false
        for (i, val) in video_ids.iter().enumerate() {
            assert!(!wb.get(i));
            assert!(!wb.get_video(val));
        }

        // Set half to true
        for (i, _val) in video_ids.iter().enumerate() {
            wb.set(i, i % 2 == 0);
        }

        // Serialize and deserialize to new structure
        let watched = wb.to_string();
        let wb2 = WatchedBitField::construct_and_resize(
            &watched,
            video_ids.iter().map(|v| v.to_string()).collect(),
        )
        .unwrap();

        // Half should still be true
        for (i, val) in video_ids.iter().enumerate() {
            assert_eq!(wb2.get(i), i % 2 == 0);
            assert_eq!(wb2.get_video(val), i % 2 == 0);
        }
    }

    #[test]
    fn shorter_catalog_preserves_watch_state_near_the_anchor() {
        let video_ids: Vec<String> = (1..=10).map(|i| format!("tt0:1:{i}")).collect();
        let mut watched = WatchedBitField::construct_from_array(vec![], video_ids.clone());
        watched.set_video("tt0:1:8", true);
        watched.set_video("tt0:1:9", true);

        let field: WatchedField = watched.into();
        let latest_videos =
            WatchedBitField::construct_with_videos(field, video_ids[7..].to_vec()).unwrap();

        assert!(latest_videos.get_video("tt0:1:8"));
        assert!(latest_videos.get_video("tt0:1:9"));
        assert!(!latest_videos.get_video("tt0:1:10"));
    }

    #[test]
    fn to_string_empty() {
        let watched = WatchedBitField::construct_from_array(vec![], vec![]);
        let serialized = watched.to_string();
        assert_eq!(serialized, "undefined:1:eJwDAAAAAAE=");
    }

    #[test]
    #[cfg(feature = "serde")]
    fn test_watched_field_de_serialize() {
        let string = "tt7767422:3:8:24:eJz7//8/AAX9Av4=";
        let json_value = serde_json::json!(string);

        let expected = string.parse::<WatchedField>().expect("Should parse field");

        let actual_from_json = serde_json::from_value::<WatchedField>(json_value.clone())
            .expect("Should deserialize ");
        assert_eq!(expected, actual_from_json);
        assert_eq!("eJz7//8/AAX9Av4=", &actual_from_json.bitfield.to_string());
        assert_eq!(24, actual_from_json.anchor_length);
        assert_eq!("tt7767422:3:8", actual_from_json.anchor_video);

        let actual_to_json = serde_json::to_value(&expected).expect("Should serialize");
        assert_eq!(json_value, actual_to_json);
    }

    #[test]
    fn deserialize_empty() {
        let watched = WatchedBitField::construct_and_resize("undefined:1:eJwDAAAAAAE=", vec![]);
        assert_eq!(watched, Ok(WatchedBitField::new(BitField8::new(0), vec![])));
    }

    #[test]
    fn repeated_video_ids_use_the_first_position() {
        let original = WatchedBitField::construct_from_array(
            vec![false, false, true],
            vec!["z".into(), "a".into(), "z".into()],
        );
        let mut updated = original.clone();
        assert!(!original.get_video("z"));
        updated.set_video("z", true);
        assert!(updated.get(0));
        assert!(!original.get(0));
        updated.set_video("z", false);
        assert!(updated.get(2));
        assert!(!updated.get_video("missing"));
    }

    #[test]
    fn watched_field_anchor_points_to_last_watched_video() {
        let video_ids: Vec<String> = (1..=20).map(|i| format!("tt0:1:{}", i)).collect();
        let mut watched = WatchedBitField::construct_from_array(vec![], video_ids);
        watched.set_video("tt0:1:16", true);

        let field: WatchedField = watched.into();
        let serialized = field.to_string();
        assert!(
            serialized.starts_with("tt0:1:16:16:"),
            "anchor should point to the last watched video, got: {}",
            serialized
        );
    }

    fn watched_bit_field(serialized: &str) -> WatchedBitField {
        let video_ids = (1..=16).map(|i| format!("tt2934286:1:{}", i)).collect();
        WatchedBitField::construct_and_resize(serialized, video_ids).unwrap()
    }

    #[test]
    fn watched_field_from_bitfield_serializes_in_storage_format() {
        let serialized = "tt2934286:1:5:5:eJyTZwAAAEAAIA==";
        let field = WatchedField::from(watched_bit_field(serialized));

        assert_eq!(field.to_string(), serialized);
        assert_eq!(field.to_string(), serialized);
        #[cfg(feature = "serde")]
        assert_eq!(
            serde_json::to_value(&field).unwrap(),
            serde_json::json!(serialized)
        );
    }

    #[test]
    fn watched_field_equality_ignores_serialization_state() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WatchedField>();

        let serialized = "tt2934286:1:5:5:eJyTZwAAAEAAIA==";
        let parsed = serialized.parse::<WatchedField>().unwrap();
        let built = WatchedField::from(watched_bit_field(serialized));
        let built_clone = built.clone();

        assert_eq!(parsed, built);
        assert_eq!(built.to_string(), parsed.to_string());
        assert_eq!(parsed, built);
        assert_eq!(built_clone, parsed);
        assert_eq!(built_clone.to_string(), serialized);
    }
}
