//! Who is talking on the call: what the call app's window shows, glanced at every second or two
//! while a meeting records, and later matched against the "Others" lines.
//!
//! Zoom gives each video tile an accessibility label, "Pat Lee, Computer audio unmuted, Video
//! on", and no "speaking" flag. Two things still point at the speaker: in speaker view the
//! speaker's tile is far bigger than the rest, and when only one remote person is unmuted, the
//! remote voice is theirs. A line gets a name only when the glances during it agree; otherwise it
//! stays "Others", since a wrong name is worse than none. The names stay in the note's folder on
//! this Mac.

use crate::notes::TranscriptSegment;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The file in a note's folder that holds the glances, one JSON object a line.
pub const FILE: &str = "speakers.jsonl";
/// How often the window is read while a meeting records.
pub const EVERY_SECONDS: f64 = 1.5;

/// One video tile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    pub name: String,
    pub unmuted: bool,
    /// Its size on screen in square points, for telling speaker view's big tile apart.
    pub area: f64,
}

/// One look at the call window, `t` seconds into the note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Glance {
    pub t: f64,
    /// John's own name in the call app, so his tile is never taken for someone else's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub me: Option<String>,
    pub tiles: Vec<Tile>,
}

/// A Zoom tile's label as a tile: "Pat Lee (she/her), Computer audio unmuted, Video on". The
/// name is everything before the audio part, which a name with a comma in it survives.
pub fn parse_zoom_tile(label: &str, area: f64) -> Option<Tile> {
    let parts: Vec<&str> = label.split(", ").collect();
    let audio = parts.iter().position(|p| p.to_lowercase().contains("audio"))?;
    if audio == 0 {
        return None;
    }
    let name = clean_name(&parts[..audio].join(", "));
    if name.is_empty() {
        return None;
    }
    let unmuted = parts[audio].to_lowercase().contains("unmuted");
    Some(Tile { name, unmuted, area })
}

/// A display name without the pronouns and tags Zoom shows after it: "Pat Lee (she/her)" is
/// "Pat Lee".
pub fn clean_name(name: &str) -> String {
    let mut n = name.trim().to_string();
    while n.ends_with(')') {
        match n.rfind('(') {
            Some(i) => n = n[..i].trim_end().to_string(),
            None => break,
        }
    }
    n
}

/// Whether two names are the same person: the same words, or the same first name when one of
/// them is a first name alone.
fn same_person(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    if a == b {
        return true;
    }
    let (fa, fb) = (a.split_whitespace().next().unwrap_or(""), b.split_whitespace().next().unwrap_or(""));
    !fa.is_empty() && fa == fb && (a.split_whitespace().count() == 1 || b.split_whitespace().count() == 1)
}

/// Who this glance says is talking, if it says: speaker view's big tile, else the one remote
/// person unmuted, else the one remote person on the call. Each with its weight as evidence.
fn pointed_at(g: &Glance) -> Option<(&str, u32)> {
    let mine = |t: &&Tile| g.me.as_deref().is_some_and(|me| same_person(me, &t.name));
    let remote: Vec<&Tile> = g.tiles.iter().filter(|t| !mine(t)).collect();
    if remote.len() == 1 {
        return Some((&remote[0].name, 2));
    }
    let mut by_size: Vec<&Tile> = g.tiles.iter().collect();
    by_size.sort_by(|a, b| b.area.total_cmp(&a.area));
    if let [big, next, ..] = by_size.as_slice() {
        if big.area >= 2.0 * next.area && !mine(big) {
            return Some((&big.name, 2));
        }
    }
    let unmuted: Vec<&&Tile> = remote.iter().filter(|t| t.unmuted).collect();
    if let [only] = unmuted.as_slice() {
        return Some((&only.name, 1));
    }
    None
}

/// The person the glances during `start..end` agree on: at least two thirds of the evidence.
pub fn who_spoke(start: f64, end: f64, glances: &[Glance]) -> Option<String> {
    let mut votes: HashMap<&str, u32> = HashMap::new();
    let mut total = 0;
    for g in glances.iter().filter(|g| g.t >= start - EVERY_SECONDS && g.t <= end + EVERY_SECONDS) {
        if let Some((name, weight)) = pointed_at(g) {
            *votes.entry(name).or_default() += weight;
            total += weight;
        }
    }
    let (name, n) = votes.into_iter().max_by_key(|(_, n)| *n)?;
    (n * 3 >= total * 2).then(|| name.to_string())
}

/// The transcript with each "Others" line that the glances can place given its speaker's name.
pub fn name_others(segments: &[TranscriptSegment], glances: &[Glance]) -> Vec<TranscriptSegment> {
    segments
        .iter()
        .map(|s| {
            let mut s = s.clone();
            if s.speaker == super::OTHERS {
                if let Some(name) = who_spoke(s.start, s.end, glances) {
                    s.speaker = name;
                }
            }
            s
        })
        .collect()
}

/// The glances in a note's file, skipping any line a crash cut short.
pub fn parse(text: &str) -> Vec<Glance> {
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(name: &str, unmuted: bool, area: f64) -> Tile {
        Tile { name: name.into(), unmuted, area }
    }
    fn glance(t: f64, tiles: Vec<Tile>) -> Glance {
        Glance { t, me: Some("Jo Doe".into()), tiles }
    }

    #[test]
    fn a_zoom_tile_label_gives_its_name_and_mic() {
        assert_eq!(parse_zoom_tile("Pat Lee (she/her), Computer audio unmuted, Video on", 10.0), Some(tile("Pat Lee", true, 10.0)));
        assert_eq!(parse_zoom_tile("Lee, Pat, Computer audio muted, Video off", 1.0), Some(tile("Lee, Pat", false, 1.0)));
        assert_eq!(parse_zoom_tile("Sam, Phone audio unmuted", 1.0).map(|t| t.unmuted), Some(true));
        assert_eq!(parse_zoom_tile("View options, Multi-speaker", 1.0), None);
        assert_eq!(parse_zoom_tile("Computer audio muted, Video off", 1.0), None);
    }

    #[test]
    fn speaker_views_big_tile_is_the_speaker() {
        let g = vec![
            glance(10.0, vec![tile("Pat Lee", true, 400_000.0), tile("Sam Roe", true, 20_000.0), tile("Jo Doe", true, 20_000.0)]),
            glance(11.5, vec![tile("Pat Lee", true, 400_000.0), tile("Sam Roe", true, 20_000.0), tile("Jo Doe", true, 20_000.0)]),
        ];
        assert_eq!(who_spoke(10.0, 12.0, &g).as_deref(), Some("Pat Lee"));
    }

    #[test]
    fn johns_own_big_tile_names_nobody() {
        let g = vec![glance(10.0, vec![tile("Jo Doe", true, 400_000.0), tile("Pat Lee", true, 20_000.0), tile("Sam Roe", true, 20_000.0)])];
        assert_eq!(who_spoke(10.0, 11.0, &g), None);
    }

    #[test]
    fn the_one_remote_person_unmuted_is_the_speaker() {
        let g = vec![glance(10.0, vec![tile("Pat Lee", false, 1.0), tile("Sam Roe", true, 1.0), tile("Jo Doe", true, 1.0)])];
        assert_eq!(who_spoke(10.0, 11.0, &g).as_deref(), Some("Sam Roe"));
    }

    #[test]
    fn gallery_with_everyone_unmuted_names_nobody() {
        let g = vec![glance(10.0, vec![tile("Pat Lee", true, 1.0), tile("Sam Roe", true, 1.0), tile("Jo Doe", true, 1.0)])];
        assert_eq!(who_spoke(10.0, 11.0, &g), None);
    }

    #[test]
    fn a_one_on_one_is_always_the_other_person() {
        let g = vec![glance(10.0, vec![tile("Pat Lee", false, 1.0), tile("Jo Doe", true, 1.0)])];
        assert_eq!(who_spoke(9.0, 12.0, &g).as_deref(), Some("Pat Lee"));
    }

    #[test]
    fn glances_that_disagree_name_nobody() {
        let big = |name: &str, t: f64| glance(t, vec![tile(name, true, 400_000.0), tile("Other Person", true, 1.0), tile("Jo Doe", true, 1.0)]);
        let g = vec![big("Pat Lee", 10.0), big("Sam Roe", 11.5), big("Pat Lee", 13.0), big("Sam Roe", 14.5)];
        assert_eq!(who_spoke(10.0, 15.0, &g), None);
    }

    #[test]
    fn only_others_lines_get_names_and_lines_without_glances_keep_others() {
        let g = vec![glance(10.0, vec![tile("Pat Lee", true, 1.0), tile("Jo Doe", true, 1.0)])];
        let segs = vec![
            TranscriptSegment::new(9.5, 11.0, "Others", "Hello."),
            TranscriptSegment::new(10.0, 11.0, "You", "Hi."),
            TranscriptSegment::new(60.0, 62.0, "Others", "Later."),
        ];
        let named: Vec<String> = name_others(&segs, &g).into_iter().map(|s| s.speaker).collect();
        assert_eq!(named, ["Pat Lee", "You", "Others"]);
    }

    #[test]
    fn a_cut_off_last_line_is_skipped() {
        let text = format!("{}\n{{\"t\": 3.0, \"til", serde_json::to_string(&glance(1.0, vec![])).unwrap());
        assert_eq!(parse(&text).len(), 1);
    }
}
