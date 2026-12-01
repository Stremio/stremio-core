use std::{
    collections::{hash_map::Entry, HashMap},
    io::Read,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use flate2::read::DeflateDecoder;

use crate::constants::{SUPPORTER_SUBTITLES_MAX_OFFSET_MS, SUPPORTER_SUBTITLES_OFFSET_STEP_MS};

const BIN_MS: i64 = SUPPORTER_SUBTITLES_OFFSET_STEP_MS;
const MAX_OFFSET_MS: i64 = SUPPORTER_SUBTITLES_MAX_OFFSET_MS;
const MAX_CUE_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_COMPRESSED_BYTES: usize = 6 * 1024;
const MAX_BITMAP_BYTES: usize = 24 * 60 * 60 * 1000 / 250 / 8;
const MAX_SIGNATURE_TRACKS: usize = 6;
const MAX_DECODED_BYTES: usize = 1 + MAX_SIGNATURE_TRACKS * (1 + 4 + MAX_BITMAP_BYTES);
const MIN_ACTIVE_BINS: usize = 30;
const OFFSET_MIN_OVERLAP: i64 = 30;
const OFFSET_MIN_SCORE: f64 = 0.85;
const OFFSET_MIN_MARGIN: f64 = 0.05;
const OFFSET_PEAK_RADIUS: i64 = 750;
const CONTAIN_MIN_SCORE: f64 = 0.90;
const CONTAIN_MIN_OVERLAP: i64 = 40;
const CONTAIN_MIN_MARGIN: f64 = 0.05;
const CONTAIN_SMALL_BINS: usize = 800;
const CONTAIN_START_MEDIAN_MS: f64 = 250.0;
const CONTAIN_START_TOLERANCE_MS: f64 = 375.0;
const CONTAIN_MIN_START_RATIO: f64 = 0.8;
const EVENT_MATCH_TOLERANCE_MS: f64 = 450.0;
const EVENT_MIN_STARTS: usize = 60;
const EVENT_MIN_EVENTS: usize = 60;
const CONSTANT_MAX_IQR_MS: f64 = 1200.0;
const CONSTANT_MAX_SLOPE: f64 = 0.004;
const MIN_RESIDUAL_POINTS: usize = 30;
const CORROBORATE_MIN_SCORE: f64 = 0.85;
const CORROBORATE_MIN_OVERLAP: i64 = 1200;
const CORROBORATE_MIN_REFERENCES: usize = 2;
const CORROBORATE_MAX_OFFSET_DELTA_MS: i64 = 500;

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Reference {
    Range { active: Vec<i64> },
    Event { active: Vec<i64>, events: Vec<f64> },
}

pub(crate) fn decode_signature(value: &str) -> Option<Vec<Reference>> {
    let encoded = value.strip_prefix("v1.")?;
    if encoded.is_empty() {
        return None;
    }
    let compressed = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    if compressed.is_empty() || compressed.len() > MAX_COMPRESSED_BYTES {
        return None;
    }

    let mut body = Vec::new();
    DeflateDecoder::new(compressed.as_slice())
        .take((MAX_DECODED_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .ok()?;
    if body.is_empty() || body.len() > MAX_DECODED_BYTES {
        return None;
    }

    let count = body[0] as usize;
    if count == 0 || count > MAX_SIGNATURE_TRACKS {
        return None;
    }

    let mut offset = 1;
    let mut references = Vec::with_capacity(count);
    for _ in 0..count {
        if offset + 5 > body.len() {
            return None;
        }
        let mode = body[offset];
        offset += 1;
        if mode != 0 && mode != 1 {
            return None;
        }
        let length = u32::from_be_bytes([
            body[offset],
            body[offset + 1],
            body[offset + 2],
            body[offset + 3],
        ]) as usize;
        offset += 4;
        if length == 0 || length > MAX_BITMAP_BYTES || offset + length > body.len() {
            return None;
        }

        let bitmap = &body[offset..offset + length];
        offset += length;

        let mut bins = Vec::new();
        for (byte_index, &byte) in bitmap.iter().enumerate() {
            if byte == 0 {
                continue;
            }
            for bit_index in 0..8 {
                if byte & (1 << bit_index) != 0 {
                    bins.push((byte_index * 8 + bit_index) as i64);
                }
            }
        }
        if bins.len() < MIN_ACTIVE_BINS {
            return None;
        }

        if mode == 1 {
            let events = bins
                .iter()
                .map(|&bin| (bin * BIN_MS) as f64 + BIN_MS as f64 / 2.0)
                .collect();
            references.push(Reference::Event {
                active: dilate_bins(&bins),
                events,
            });
        } else {
            references.push(Reference::Range { active: bins });
        }
    }

    if offset != body.len() {
        return None;
    }

    Some(references)
}

pub(crate) fn parse_subtitle_cues(body: &str) -> Vec<(u64, u64)> {
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    let mut cues = Vec::new();

    for line in body.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let parsed = if let Some(rest) = strip_ascii_prefix_ignore_case(trimmed, "dialogue:") {
            parse_ass_dialogue(rest)
        } else if let Some((left, right)) = trimmed.split_once("-->") {
            parse_srt_or_vtt_timing(left, right)
        } else {
            None
        };

        if let Some((start_ms, end_ms)) = parsed {
            if end_ms > start_ms && end_ms <= MAX_CUE_MS {
                cues.push((start_ms, end_ms));
            }
        }
    }

    cues
}

pub(crate) fn align_cues(references: &[Reference], cues: &[(u64, u64)]) -> Option<i64> {
    if references.is_empty() {
        return None;
    }

    let candidate = CandidateData::from_cues(cues)?;
    let mut alignments = references
        .iter()
        .map(|reference| align_candidate(reference, &candidate))
        .collect::<Vec<_>>();

    if !alignments
        .iter()
        .any(|alignment| alignment.tier != AlignmentTier::None)
    {
        let mut strong = alignments
            .iter()
            .enumerate()
            .filter(|(index, alignment)| {
                matches!(references[*index], Reference::Range { .. })
                    && alignment.containment >= CORROBORATE_MIN_SCORE
                    && alignment.containment_overlap >= CORROBORATE_MIN_OVERLAP
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();

        if strong.len() >= CORROBORATE_MIN_REFERENCES {
            strong.sort_by(|&left, &right| {
                alignments[right]
                    .containment
                    .total_cmp(&alignments[left].containment)
            });
            let best_index = strong[0];
            let best_offset = alignments[best_index].containment_offset_ms;
            let agreeing = strong
                .iter()
                .filter(|&&index| {
                    alignments[index].cmargin > 0.0
                        && (alignments[index].containment_offset_ms - best_offset).abs()
                            <= CORROBORATE_MAX_OFFSET_DELTA_MS
                })
                .count();
            if agreeing >= CORROBORATE_MIN_REFERENCES {
                let best = &mut alignments[best_index];
                best.tier = AlignmentTier::Corroborated;
                best.score = best.containment;
                best.offset_ms = best.containment_offset_ms;
                best.overlap = best.containment_overlap;
            }
        }
    }

    let best = alignments
        .into_iter()
        .filter(|alignment| alignment.tier != AlignmentTier::None)
        .max_by(|left, right| {
            left.score
                .total_cmp(&right.score)
                .then_with(|| left.overlap.cmp(&right.overlap))
                .then_with(|| right.offset_ms.abs().cmp(&left.offset_ms.abs()))
                .then_with(|| right.offset_ms.cmp(&left.offset_ms))
        })?;

    ((-MAX_OFFSET_MS..=MAX_OFFSET_MS).contains(&best.offset_ms)
        && best.offset_ms % SUPPORTER_SUBTITLES_OFFSET_STEP_MS == 0)
        .then_some(best.offset_ms)
}

struct CandidateData {
    activity: Vec<i64>,
    start_activity: Vec<i64>,
    starts: Vec<i64>,
}

impl CandidateData {
    fn from_cues(cues: &[(u64, u64)]) -> Option<Self> {
        let mut intervals = Vec::new();
        let mut starts = Vec::new();
        let mut start_activity = Vec::new();

        for &(start_ms, end_ms) in cues {
            if end_ms <= start_ms || end_ms > MAX_CUE_MS {
                continue;
            }
            let start_ms = start_ms as i64;
            let end_ms = end_ms as i64;
            let start_bin = start_ms / BIN_MS;
            let end_bin = (end_ms - 1) / BIN_MS;
            intervals.push((start_bin, end_bin));
            starts.push(start_ms);
            start_activity.push(start_bin);
        }

        if intervals.is_empty() {
            return None;
        }

        intervals.sort_unstable();
        let mut activity = Vec::new();
        let mut current = intervals[0];
        for &(start_bin, end_bin) in &intervals[1..] {
            if start_bin <= current.1 + 1 {
                current.1 = current.1.max(end_bin);
            } else {
                activity.extend(current.0..=current.1);
                current = (start_bin, end_bin);
            }
        }
        activity.extend(current.0..=current.1);

        starts.sort_unstable();
        start_activity.sort_unstable();
        start_activity.dedup();

        Some(Self {
            activity,
            start_activity,
            starts,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AlignmentTier {
    None,
    Jaccard,
    Containment,
    Event,
    Corroborated,
}

struct CandidateAlignment {
    tier: AlignmentTier,
    score: f64,
    offset_ms: i64,
    overlap: i64,
    containment: f64,
    containment_offset_ms: i64,
    containment_overlap: i64,
    cmargin: f64,
}

struct BinSet {
    base_word: i64,
    words: Vec<u64>,
}

impl BinSet {
    fn from_sorted_bins(bins: &[i64]) -> Self {
        if bins.is_empty() {
            return Self {
                base_word: 0,
                words: Vec::new(),
            };
        }
        let base_word = bins[0].div_euclid(64);
        let last_word = bins[bins.len() - 1].div_euclid(64);
        let mut words = vec![0u64; (last_word - base_word + 1) as usize];
        for &bin in bins {
            let word = (bin.div_euclid(64) - base_word) as usize;
            words[word] |= 1u64 << bin.rem_euclid(64);
        }
        Self { base_word, words }
    }

    fn shifted_intersection(&self, right: &Self, delta_bins: i64) -> i64 {
        let mut count = 0i64;
        for (index, &left_word) in self.words.iter().enumerate() {
            if left_word == 0 {
                continue;
            }
            let absolute_word = self.base_word + index as i64;
            let start = absolute_word * 64 - delta_bins;
            let word_index = start.div_euclid(64) - right.base_word;
            let bit_offset = start.rem_euclid(64) as u32;
            let lo = if word_index >= 0 && (word_index as usize) < right.words.len() {
                right.words[word_index as usize]
            } else {
                0
            };
            let hi_index = word_index + 1;
            let hi = if hi_index >= 0 && (hi_index as usize) < right.words.len() {
                right.words[hi_index as usize]
            } else {
                0
            };
            let shifted = if bit_offset == 0 {
                lo
            } else {
                (lo >> bit_offset) | (hi << (64 - bit_offset))
            };
            count += (left_word & shifted).count_ones() as i64;
        }
        count
    }
}

#[derive(Clone, Copy)]
struct OffsetScore {
    offset_ms: i64,
    score: f64,
    containment: f64,
    overlap: i64,
}

#[derive(Default)]
struct EstimatedAlignment {
    offset_ms: i64,
    score: f64,
    overlap: i64,
    margin: f64,
    containment: f64,
    containment_offset_ms: i64,
    containment_overlap: i64,
    cmargin: f64,
}

fn is_better_score(candidate: OffsetScore, current: OffsetScore) -> bool {
    if candidate.score != current.score {
        candidate.score > current.score
    } else if candidate.offset_ms.abs() != current.offset_ms.abs() {
        candidate.offset_ms.abs() < current.offset_ms.abs()
    } else {
        candidate.offset_ms < current.offset_ms
    }
}

fn is_better_containment(candidate: OffsetScore, current: OffsetScore) -> bool {
    if candidate.containment != current.containment {
        candidate.containment > current.containment
    } else if candidate.offset_ms.abs() != current.offset_ms.abs() {
        candidate.offset_ms.abs() < current.offset_ms.abs()
    } else {
        candidate.offset_ms < current.offset_ms
    }
}

fn estimate_alignment(
    reference: &[i64],
    candidate: &[i64],
    containment_candidate: bool,
) -> EstimatedAlignment {
    if reference.is_empty() || candidate.is_empty() {
        return EstimatedAlignment::default();
    }

    let ref_set = BinSet::from_sorted_bins(reference);
    let cand_set = BinSet::from_sorted_bins(candidate);
    let smaller = if containment_candidate {
        candidate.len() as i64
    } else {
        reference.len().min(candidate.len()) as i64
    };
    let score_at = |offset_ms: i64| -> OffsetScore {
        let intersection = ref_set.shifted_intersection(&cand_set, offset_ms / BIN_MS);
        let union = reference.len() as i64 + candidate.len() as i64 - intersection;
        OffsetScore {
            offset_ms,
            score: if union > 0 {
                intersection as f64 / union as f64
            } else {
                0.0
            },
            containment: if smaller > 0 {
                intersection as f64 / smaller as f64
            } else {
                0.0
            },
            overlap: intersection,
        }
    };

    let mut scores = HashMap::new();
    let mut best: Option<OffsetScore> = None;
    let mut best_contain: Option<OffsetScore> = None;

    let mut offset_ms = -MAX_OFFSET_MS;
    while offset_ms <= MAX_OFFSET_MS {
        let result = score_at(offset_ms);
        scores.insert(offset_ms, result);
        if best.map_or(true, |current| is_better_score(result, current)) {
            best = Some(result);
        }
        if best_contain.map_or(true, |current| is_better_containment(result, current)) {
            best_contain = Some(result);
        }
        offset_ms += 1000;
    }

    let mut best = match best {
        Some(best) => best,
        None => return EstimatedAlignment::default(),
    };
    let mut best_contain = match best_contain {
        Some(best_contain) => best_contain,
        None => return EstimatedAlignment::default(),
    };

    let centers = if best.offset_ms == best_contain.offset_ms {
        vec![best.offset_ms]
    } else {
        vec![best.offset_ms, best_contain.offset_ms]
    };

    for center in centers {
        let mut fine = (center - OFFSET_PEAK_RADIUS).max(-MAX_OFFSET_MS);
        let fine_end = (center + OFFSET_PEAK_RADIUS).min(MAX_OFFSET_MS);
        while fine <= fine_end {
            if let Entry::Vacant(entry) = scores.entry(fine) {
                let result = score_at(fine);
                entry.insert(result);
                if is_better_score(result, best) {
                    best = result;
                }
                if is_better_containment(result, best_contain) {
                    best_contain = result;
                }
            }
            fine += BIN_MS;
        }
    }

    let mut runner_up_score = 0.0f64;
    let mut runner_up_contain = 0.0f64;
    for result in scores.values() {
        if (result.offset_ms - best.offset_ms).abs() > OFFSET_PEAK_RADIUS
            && result.score > runner_up_score
        {
            runner_up_score = result.score;
        }
        if (result.offset_ms - best_contain.offset_ms).abs() > OFFSET_PEAK_RADIUS
            && result.containment > runner_up_contain
        {
            runner_up_contain = result.containment;
        }
    }

    EstimatedAlignment {
        offset_ms: best.offset_ms,
        score: best.score,
        overlap: best.overlap,
        margin: best.score - runner_up_score,
        containment: best_contain.containment,
        containment_offset_ms: best_contain.offset_ms,
        containment_overlap: best_contain.overlap,
        cmargin: best_contain.containment - runner_up_contain,
    }
}

fn align_candidate(reference: &Reference, candidate: &CandidateData) -> CandidateAlignment {
    match reference {
        Reference::Event { active, events } => {
            if let Some((match_ratio, offset_ms)) = event_verify(active, events, candidate) {
                let overlap = round_half_up(match_ratio * candidate.starts.len() as f64) as i64;
                CandidateAlignment {
                    tier: AlignmentTier::Event,
                    score: match_ratio,
                    offset_ms,
                    overlap,
                    containment: match_ratio,
                    containment_offset_ms: offset_ms,
                    containment_overlap: overlap,
                    cmargin: 1.0,
                }
            } else {
                CandidateAlignment {
                    tier: AlignmentTier::None,
                    score: 0.0,
                    offset_ms: 0,
                    overlap: 0,
                    containment: 0.0,
                    containment_offset_ms: 0,
                    containment_overlap: 0,
                    cmargin: 0.0,
                }
            }
        }
        Reference::Range { active } => {
            let alignment = estimate_alignment(active, &candidate.activity, false);
            if alignment.overlap >= OFFSET_MIN_OVERLAP
                && alignment.score >= OFFSET_MIN_SCORE
                && alignment.margin >= OFFSET_MIN_MARGIN
            {
                return CandidateAlignment {
                    tier: AlignmentTier::Jaccard,
                    score: alignment.score,
                    offset_ms: alignment.offset_ms,
                    overlap: alignment.overlap,
                    containment: alignment.containment,
                    containment_offset_ms: alignment.containment_offset_ms,
                    containment_overlap: alignment.containment_overlap,
                    cmargin: alignment.cmargin,
                };
            }
            if alignment.containment >= CONTAIN_MIN_SCORE
                && alignment.containment_overlap >= CONTAIN_MIN_OVERLAP
                && alignment.cmargin >= CONTAIN_MIN_MARGIN
                && small_reference_holds(active, candidate, alignment.containment_offset_ms)
            {
                return CandidateAlignment {
                    tier: AlignmentTier::Containment,
                    score: alignment.containment,
                    offset_ms: alignment.containment_offset_ms,
                    overlap: alignment.containment_overlap,
                    containment: alignment.containment,
                    containment_offset_ms: alignment.containment_offset_ms,
                    containment_overlap: alignment.containment_overlap,
                    cmargin: alignment.cmargin,
                };
            }
            CandidateAlignment {
                tier: AlignmentTier::None,
                score: alignment.score,
                offset_ms: alignment.offset_ms,
                overlap: alignment.overlap,
                containment: alignment.containment,
                containment_offset_ms: alignment.containment_offset_ms,
                containment_overlap: alignment.containment_overlap,
                cmargin: alignment.cmargin,
            }
        }
    }
}

fn event_verify(active: &[i64], events: &[f64], candidate: &CandidateData) -> Option<(f64, i64)> {
    if candidate.starts.len() < EVENT_MIN_STARTS || events.len() < EVENT_MIN_EVENTS {
        return None;
    }

    let coarse = estimate_alignment(active, &candidate.start_activity, true);
    let shift = coarse.containment_offset_ms as f64;
    let mut points = Vec::new();
    let mut event_index = 0usize;

    for &start_ms in &candidate.starts {
        let start = start_ms as f64;
        let target = start + shift;
        while event_index + 1 < events.len() && events[event_index + 1] <= target {
            event_index += 1;
        }
        let mut best_delta = target - events[event_index];
        if event_index + 1 < events.len() {
            let next_delta = target - events[event_index + 1];
            if next_delta.abs() < best_delta.abs() {
                best_delta = next_delta;
            }
        }
        if best_delta.abs() <= EVENT_MATCH_TOLERANCE_MS {
            points.push((start, best_delta - shift));
        }
    }

    let match_ratio = points.len() as f64 / candidate.starts.len() as f64;
    let span = events[events.len() - 1] - events[0];
    let chance = if span > 0.0 {
        (events.len() as f64 * 2.0 * EVENT_MATCH_TOLERANCE_MS / span).min(0.9)
    } else {
        0.9
    };
    let floor = (chance + 0.2).max(0.5);
    let offset_ms = classify_constant_residuals(&points, match_ratio, floor)?;

    (coarse.cmargin >= CONTAIN_MIN_MARGIN && offset_ms.abs() <= MAX_OFFSET_MS)
        .then_some((match_ratio, offset_ms))
}

fn classify_constant_residuals(
    points: &[(f64, f64)],
    match_ratio: f64,
    match_floor: f64,
) -> Option<i64> {
    if match_ratio < match_floor || points.len() < MIN_RESIDUAL_POINTS {
        return None;
    }

    let mut residuals = points.iter().map(|point| point.1).collect::<Vec<_>>();
    residuals.sort_by(f64::total_cmp);
    let offset_median = quantile(&residuals, 0.5);
    let iqr = quantile(&residuals, 0.75) - quantile(&residuals, 0.25);
    if iqr > CONSTANT_MAX_IQR_MS {
        return None;
    }

    if let Some(slope) = robust_line_slope(points) {
        if slope.abs() > CONSTANT_MAX_SLOPE {
            return None;
        }
    }

    Some(-(round_half_up(offset_median / BIN_MS as f64) as i64) * BIN_MS)
}

fn robust_line_slope(points: &[(f64, f64)]) -> Option<f64> {
    let mut slopes = Vec::new();
    let step = (points.len() / 120).max(1);
    let inner_step = step.max(60);
    let mut a = 0;
    while a < points.len() {
        let mut b = a + inner_step;
        while b < points.len() {
            let dx = points[b].0 - points[a].0;
            if dx > 60_000.0 {
                slopes.push((points[b].1 - points[a].1) / dx);
            }
            b += inner_step;
        }
        a += step;
    }

    if slopes.is_empty() {
        return None;
    }

    slopes.sort_by(f64::total_cmp);
    Some(quantile(&slopes, 0.5))
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let position = (sorted.len() - 1) as f64 * q;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    sorted[lower] + (sorted[upper] - sorted[lower]) * (position - lower as f64)
}

fn round_half_up(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn small_reference_holds(
    reference_active: &[i64],
    candidate: &CandidateData,
    offset_ms: i64,
) -> bool {
    if reference_active.len() >= candidate.activity.len().min(CONTAIN_SMALL_BINS) {
        return true;
    }
    let reference_starts = run_starts(reference_active);
    if reference_starts.is_empty() || candidate.starts.is_empty() {
        return false;
    }
    let candidate_starts = candidate
        .starts
        .iter()
        .map(|&start| (start + offset_ms) as f64)
        .collect::<Vec<_>>();
    let distances = start_distances(&reference_starts, &candidate_starts);
    let middle = distances.len() / 2;
    let median = if distances.len() % 2 == 1 {
        distances[middle]
    } else {
        (distances[middle - 1] + distances[middle]) / 2.0
    };
    let within_tolerance = distances
        .iter()
        .filter(|&&distance| distance <= CONTAIN_START_TOLERANCE_MS)
        .count();

    (within_tolerance as f64) >= (reference_starts.len() as f64) * CONTAIN_MIN_START_RATIO
        && median <= CONTAIN_START_MEDIAN_MS
}

fn run_starts(bins: &[i64]) -> Vec<f64> {
    let mut starts = Vec::new();
    for (index, &bin) in bins.iter().enumerate() {
        if index == 0 || bins[index - 1] != bin - 1 {
            starts.push((bin * BIN_MS) as f64 + BIN_MS as f64 / 2.0);
        }
    }
    starts
}

fn start_distances(starts: &[f64], targets: &[f64]) -> Vec<f64> {
    let mut distances = Vec::with_capacity(starts.len());
    let mut index = 0usize;
    for &start in starts {
        while index + 1 < targets.len() && targets[index + 1] <= start {
            index += 1;
        }
        let mut distance = (start - targets[index]).abs();
        if index + 1 < targets.len() {
            distance = distance.min((targets[index + 1] - start).abs());
        }
        distances.push(distance);
    }
    distances.sort_by(f64::total_cmp);
    distances
}

fn dilate_bins(bins: &[i64]) -> Vec<i64> {
    let mut active = Vec::with_capacity(bins.len() * 3);
    for &bin in bins {
        active.push(bin - 1);
        active.push(bin);
        active.push(bin + 1);
    }
    active.sort_unstable();
    active.dedup();
    active
}

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    input
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &input[prefix.len()..])
}

fn parse_srt_or_vtt_timing(left: &str, right: &str) -> Option<(u64, u64)> {
    let start = parse_srt_or_vtt_timestamp(left.trim())?;
    let end_token = right.split_whitespace().next()?;
    let end = parse_srt_or_vtt_timestamp(end_token)?;
    Some((start, end))
}

fn parse_srt_or_vtt_timestamp(token: &str) -> Option<u64> {
    let mut parts = token.split(':');
    let first = parts.next()?;
    let second = parts.next()?;
    let (hours, minutes, sec_frac) = match (parts.next(), parts.next()) {
        (None, None) => (0u64, parse_exact_digits(first, 2)?, second),
        (Some(third), None) => (
            parse_ranged_digits(first, 1, 3)?,
            parse_exact_digits(second, 2)?,
            third,
        ),
        _ => return None,
    };

    let (seconds_str, millis_str) = sec_frac.split_once(['.', ','])?;
    let seconds = parse_exact_digits(seconds_str, 2)?;
    let millis = parse_exact_digits(millis_str, 3)?;
    if minutes >= 60 || seconds >= 60 || millis >= 1000 {
        return None;
    }

    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + millis)
}

fn parse_ass_dialogue(rest: &str) -> Option<(u64, u64)> {
    let mut fields = rest.splitn(4, ',');
    let _layer = fields.next()?;
    let start = parse_ass_timestamp(fields.next()?.trim())?;
    let end = parse_ass_timestamp(fields.next()?.trim())?;
    Some((start, end))
}

fn parse_ass_timestamp(token: &str) -> Option<u64> {
    let mut parts = token.split(':');
    let hours = parse_ranged_digits(parts.next()?, 1, 3)?;
    let minutes = parse_exact_digits(parts.next()?, 2)?;
    let sec_frac = parts.next()?;
    if parts.next().is_some() {
        return None;
    }

    let (seconds_str, frac_str) = sec_frac.split_once(['.', ','])?;
    let seconds = parse_exact_digits(seconds_str, 2)?;
    let millis = match frac_str.len() {
        2 => parse_exact_digits(frac_str, 2)? * 10,
        3 => parse_exact_digits(frac_str, 3)?,
        _ => return None,
    };
    if minutes >= 60 || seconds >= 60 || millis >= 1000 {
        return None;
    }

    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + millis)
}

fn parse_exact_digits(value: &str, len: usize) -> Option<u64> {
    if value.len() != len || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn parse_ranged_digits(value: &str, min_len: usize, max_len: usize) -> Option<u64> {
    if !(min_len..=max_len).contains(&value.len())
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    value.parse().ok()
}
