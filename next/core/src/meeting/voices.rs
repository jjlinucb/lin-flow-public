//! Who is talking in "Others", by voice. The call track mixes every remote voice into one, and in
//! gallery view Zoom's window says only who is unmuted, often two or three people at once. So
//! after a call the Others lines are grouped by voice (`crate::voice` makes each line's voice
//! into 256 numbers), and each voice is named two ways:
//!
//! - From the call window: a person can only be speaking while unmuted, so a voice's name is the
//!   one person who was unmuted through nearly all of its lines, once the names other voices have
//!   already claimed are taken out.
//! - From voices met before: coworkers are on call after call, so a voice named clearly once is
//!   kept as a voiceprint (`LIBRARY_FILE`, on this Mac only) and recognized in later calls when
//!   that person is on the call.
//!
//! A voice gets a name only when one of those is clear, and two voices never get the same name
//! unless they sound alike enough to be one person split in two; anything unclear stays
//! "Others", since a wrong name is worse than none.

use super::speakers::{Glance, Tile};
use crate::notes::TranscriptSegment;
use crate::voice::cosine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The note's file with its voices and which lines are whose.
pub const FILE: &str = "voices.json";
/// The voiceprints of people met before, in the app's folder.
pub const LIBRARY_FILE: &str = "voices-library.json";

/// Two lines whose voices are at least this alike are put in one voice.
pub const SAME_VOICE: f32 = 0.5;
/// Two stretches either side of a pause in one line are two people below this likeness. Lower
/// than `SAME_VOICE`: a short stretch is a noisier sample of a voice, and a wrong cut costs the
/// speech model its context.
pub const TURN_VOICE: f32 = 0.35;

/// The whole-file pass's test for a line changing hands (`regions::turns`): both sides long enough
/// to hear, and their voices less alike than `TURN_VOICE`.
pub fn differ(model: &crate::voice::SpeakerModel) -> impl Fn(&[f32], &[f32]) -> bool + Sync + '_ {
    move |a, b| match (model.embed(a), model.embed(b)) {
        (Some(x), Some(y)) => crate::voice::cosine(&x, &y) < TURN_VOICE,
        _ => false,
    }
}
/// A voice and a voiceprint at least this alike are the same person, when no other voiceprint of
/// someone on the call comes within `PRINT_MARGIN`.
pub const PRINT_MATCH: f32 = 0.55;
pub const PRINT_MARGIN: f32 = 0.1;
/// A name fits a voice when the person was unmuted for at least this share of its talk.
pub const UNMUTED_SHARE: f64 = 0.9;
/// Below this share of a voice's talk unmuted, a voiceprint's match is not believed either.
pub const PRINT_UNMUTED_SHARE: f64 = 0.6;
/// An unnamed voice with at least this much talk is shown as "Voice 1", "Voice 2"…, so John can
/// tell the voices apart and name one; shorter ones stay "Others".
pub const LABEL_SECONDS: f64 = 15.0;
/// The least talk a voice needs, in seconds, before its name is learned into the library.
pub const LEARN_SECONDS: f64 = 20.0;
/// A short unnamed voice this much like a named one is that person: a few seconds of talk make a
/// rough voice, so one person's short lines scatter into voices of their own (a one-on-one on
/// 2026-12-15 came out as 21 voices, 20 of them a line or two of the same person).
pub const STRAY_VOICE: f32 = 0.4;
/// A stray is told from a voice of its own by having less talk than this.
pub const STRAY_SECONDS: f64 = LABEL_SECONDS;

/// How many seconds of talk a voiceprint stands for at most, so newer calls still move it.
const PRINT_SECONDS_CAP: f64 = 600.0;

/// One voice in a note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Voice {
    /// Unit vector, the mean of its lines' voices.
    pub vector: Vec<f32>,
    pub seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// How the name was found: "window", "voiceprint", "john" (he gave it), or "near" (a short
    /// voice that sounds like a named one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
}

/// A note's voices and the Others lines each one spoke, by the line's start and end.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NoteVoices {
    pub model: String,
    pub voices: Vec<Voice>,
    /// (start, end, index into `voices`).
    pub lines: Vec<(f64, f64, usize)>,
    /// The voiceprints have learned from this note, so a later pass over it teaches nothing more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub learned: bool,
}

impl NoteVoices {
    /// The voice of the line `start..end`, as an index into `voices`.
    pub fn voice_at(&self, start: f64, end: f64) -> Option<usize> {
        self.lines.iter().find(|(s, e, _)| (s - start).abs() < 0.05 && (e - end).abs() < 0.05).map(|l| l.2)
    }

    /// The name this note's voices give the line `start..end`, if any.
    pub fn name_of(&self, start: f64, end: f64) -> Option<&str> {
        self.voices.get(self.voice_at(start, end)?)?.name.as_deref()
    }

    /// What the line `start..end` is shown as: its voice's name, or "Voice N" for an unnamed
    /// voice with enough talk, numbered by when each first spoke.
    pub fn label_of(&self, start: f64, end: f64) -> Option<String> {
        let v = self.voice_at(start, end)?;
        if let Some(name) = &self.voices.get(v)?.name {
            return Some(name.clone());
        }
        self.unnamed_labels().into_iter().find(|(u, _)| *u == v).map(|(_, l)| l)
    }

    /// Each unnamed voice with enough talk and its "Voice N", in order of first line.
    pub fn unnamed_labels(&self) -> Vec<(usize, String)> {
        let mut firsts: Vec<(f64, usize)> = (0..self.voices.len())
            .filter(|v| self.voices[*v].name.is_none() && self.voices[*v].seconds >= LABEL_SECONDS)
            .filter_map(|v| self.lines.iter().filter(|l| l.2 == v).map(|l| l.0).min_by(f64::total_cmp).map(|t| (t, v)))
            .collect();
        firsts.sort_by(|a, b| a.0.total_cmp(&b.0));
        firsts.into_iter().enumerate().map(|(i, (_, v))| (v, format!("Voice {}", i + 1))).collect()
    }

    /// The voices shown as `label`: those named it, or the unnamed one labelled it.
    pub fn shown_as(&self, label: &str) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.voices.len()).filter(|v| self.voices[*v].name.as_deref().is_some_and(|n| n == label)).collect();
        out.extend(self.unnamed_labels().into_iter().filter(|(_, l)| l == label).map(|(v, _)| v));
        out
    }
}

/// A person's voiceprint, learned from calls where their voice was named clearly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Print {
    pub name: String,
    pub vector: Vec<f32>,
    pub seconds: f64,
    pub model: String,
    pub updated: String,
}

/// A line to place, with its voice.
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub vector: Vec<f32>,
}

fn mean_unit(vectors: &[&[f32]], weights: &[f64]) -> Vec<f32> {
    let n = vectors.first().map_or(0, |v| v.len());
    let mut sum = vec![0f32; n];
    for (v, w) in vectors.iter().zip(weights) {
        sum.iter_mut().zip(v.iter()).for_each(|(s, x)| *s += x * *w as f32);
    }
    crate::voice::unit(&sum).unwrap_or(sum)
}

/// Groups lines by voice: average linkage, merging the two most alike groups until none are at
/// least `SAME_VOICE` alike. Returns each line's group.
pub fn cluster(lines: &[Line]) -> Vec<usize> {
    let n = lines.len();
    let mut groups: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    let sim: Vec<Vec<f32>> = (0..n).map(|i| (0..n).map(|j| cosine(&lines[i].vector, &lines[j].vector)).collect()).collect();
    loop {
        let mut best: Option<(f32, usize, usize)> = None;
        for a in 0..groups.len() {
            for b in a + 1..groups.len() {
                let sim = &sim;
                let total: f32 = groups[a].iter().flat_map(|i| groups[b].iter().map(move |j| sim[*i][*j])).sum();
                let avg = total / (groups[a].len() * groups[b].len()) as f32;
                if avg >= SAME_VOICE && best.is_none_or(|(s, _, _)| avg > s) {
                    best = Some((avg, a, b));
                }
            }
        }
        let Some((_, a, b)) = best else { break };
        let moved = groups.remove(b);
        groups[a].extend(moved);
    }
    let mut out = vec![0; n];
    for (g, members) in groups.iter().enumerate() {
        for i in members {
            out[*i] = g;
        }
    }
    out
}

fn same_person(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    if a == b {
        return true;
    }
    let (fa, fb) = (a.split_whitespace().next().unwrap_or(""), b.split_whitespace().next().unwrap_or(""));
    !fa.is_empty() && fa == fb && (a.split_whitespace().count() == 1 || b.split_whitespace().count() == 1)
}

fn remote(g: &Glance) -> impl Iterator<Item = &Tile> {
    g.tiles.iter().filter(move |t| !g.me.as_deref().is_some_and(|me| same_person(me, &t.name)))
}

/// For each remote person seen, the share of `lines`' talk during which they were unmuted. A
/// line counts for a person when any glance during it shows them unmuted. Lines with no glance
/// count for nobody and are left out of the share.
fn unmuted_shares(lines: &[(f64, f64)], glances: &[Glance]) -> (BTreeMap<String, f64>, f64) {
    let mut by_name: BTreeMap<String, f64> = BTreeMap::new();
    let mut seen = 0.0;
    let pad = super::speakers::EVERY_SECONDS;
    for (s, e) in lines {
        let during: Vec<&Glance> = glances.iter().filter(|g| g.t >= s - pad && g.t <= e + pad).collect();
        if during.is_empty() {
            continue;
        }
        let len = (e - s).max(0.1);
        seen += len;
        let names: BTreeSet<&str> = during.iter().flat_map(|g| remote(g).filter(|t| t.unmuted).map(|t| t.name.as_str())).collect();
        for n in names {
            *by_name.entry(n.to_string()).or_default() += len;
        }
    }
    let shares = by_name.into_iter().map(|(n, t)| (n, if seen > 0.0 { t / seen } else { 0.0 })).collect();
    (shares, seen)
}

/// Everyone the window showed besides John, plus the invitees: who a voice may be.
pub fn people_on_call(glances: &[Glance], invited: &[String], me: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: &str| {
        if !n.trim().is_empty() && !me.is_some_and(|m| same_person(m, n)) && !out.iter().any(|o| same_person(o, n)) {
            out.push(n.to_string());
        }
    };
    for g in glances {
        for t in remote(g) {
            add(&t.name);
        }
    }
    invited.iter().for_each(|n| add(n));
    out
}

/// Groups the lines into voices and names the ones that can be named clearly. `people` is who
/// may be speaking (`people_on_call`); `prints` are voiceprints from earlier calls.
pub fn place(lines: &[Line], glances: &[Glance], people: &[String], prints: &[Print], model: &str) -> NoteVoices {
    let group_of = cluster(lines);
    let groups = group_of.iter().max().map_or(0, |m| m + 1);
    let mut voices: Vec<Voice> = Vec::new();
    let mut spans: Vec<Vec<(f64, f64)>> = Vec::new();
    for g in 0..groups {
        let members: Vec<&Line> = lines.iter().zip(&group_of).filter(|(_, x)| **x == g).map(|(l, _)| l).collect();
        let vecs: Vec<&[f32]> = members.iter().map(|l| l.vector.as_slice()).collect();
        let lens: Vec<f64> = members.iter().map(|l| (l.end - l.start).max(0.1)).collect();
        voices.push(Voice { vector: mean_unit(&vecs, &lens), seconds: lens.iter().sum(), name: None, how: None });
        spans.push(members.iter().map(|l| (l.start, l.end)).collect());
    }
    let shares: Vec<(BTreeMap<String, f64>, f64)> = spans.iter().map(|s| unmuted_shares(s, glances)).collect();
    let share = |v: usize, name: &str| -> Option<f64> {
        let (by, seen) = &shares[v];
        (*seen > 0.0).then(|| by.iter().find(|(n, _)| same_person(n, name)).map_or(0.0, |(_, s)| *s))
    };
    let on_call = |name: &str| people.iter().find(|p| same_person(p, name)).cloned();

    // 1. Voiceprints: a voice that clearly sounds like someone on the call, and was not muted.
    for (v, voice) in voices.iter_mut().enumerate() {
        let mut scored: Vec<(f32, String)> = prints.iter().filter(|p| p.model == model).filter_map(|p| Some((cosine(&voice.vector, &p.vector), on_call(&p.name)?))).collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        if let Some((best, name)) = scored.first() {
            let next = scored.get(1).map_or(-1.0, |s| s.0);
            if *best >= PRINT_MATCH && best - next >= PRINT_MARGIN && share(v, name).is_none_or(|s| s >= PRINT_UNMUTED_SHARE) {
                voice.name = Some(name.clone());
                voice.how = Some("voiceprint".into());
            }
        }
    }
    // 2. The window: repeatedly name a voice whose only fitting person is not yet taken.
    loop {
        let taken: Vec<String> = voices.iter().filter_map(|v| v.name.clone()).collect();
        let mut named_one = false;
        // The voices with the most talk claim their names first: a stray line's voice should
        // never take a name from the person who did most of the talking.
        let mut order: Vec<usize> = (0..voices.len()).collect();
        order.sort_by(|a, b| voices[*b].seconds.total_cmp(&voices[*a].seconds));
        for v in order {
            if voices[v].name.is_some() {
                continue;
            }
            let fits: Vec<&String> = people.iter().filter(|p| !taken.iter().any(|t| same_person(t, p))).filter(|p| share(v, p).is_some_and(|s| s >= UNMUTED_SHARE)).collect();
            if let [only] = fits.as_slice() {
                voices[v].name = Some((*only).clone());
                voices[v].how = Some("window".into());
                named_one = true;
                break;
            }
        }
        if !named_one {
            break;
        }
    }
    // 3. Never two different-sounding voices under one name: keep the name on the voice with
    //    the most talk, and on any voice that sounds like it; the rest go back to Others.
    for v in 0..voices.len() {
        let Some(name) = voices[v].name.clone() else { continue };
        let same: Vec<usize> = (0..voices.len()).filter(|u| voices[*u].name.as_deref().is_some_and(|n| same_person(n, &name))).collect();
        if same.len() < 2 {
            continue;
        }
        let keep = *same.iter().max_by(|a, b| voices[**a].seconds.total_cmp(&voices[**b].seconds)).unwrap();
        for u in same {
            if u != keep && cosine(&voices[u].vector, &voices[keep].vector) < SAME_VOICE * 0.8 {
                voices[u].name = None;
                voices[u].how = None;
            }
        }
    }
    // 4. Strays: a short unnamed voice takes the name of the named voice it sounds like, when it
    //    is clearly nearer that one than any other person's and that person was not muted.
    let named: Vec<usize> = (0..voices.len()).filter(|v| voices[*v].name.is_some()).collect();
    for v in 0..voices.len() {
        if voices[v].name.is_some() || voices[v].seconds >= STRAY_SECONDS {
            continue;
        }
        let mut near: Vec<(f32, usize)> = named.iter().map(|u| (cosine(&voices[v].vector, &voices[*u].vector), *u)).collect();
        near.sort_by(|a, b| b.0.total_cmp(&a.0));
        let Some((best, u)) = near.first().copied() else { continue };
        let name = voices[u].name.clone().unwrap_or_default();
        let next = near.iter().find(|(_, w)| !voices[*w].name.as_deref().is_some_and(|n| same_person(n, &name))).map_or(-1.0, |n| n.0);
        if best >= STRAY_VOICE && best - next >= PRINT_MARGIN && share(v, &name).is_none_or(|s| s >= PRINT_UNMUTED_SHARE) {
            voices[v].name = Some(name);
            voices[v].how = Some("near".into());
        }
    }
    let lines_out = lines.iter().zip(&group_of).map(|(l, g)| (l.start, l.end, *g)).collect();
    NoteVoices { model: model.to_string(), voices, lines: lines_out, learned: false }
}

/// The voice of every Others line long enough to have one, from the call's 16 kHz audio.
/// `call_audio` starts `from` seconds into the call, so a live pass can read only the part with
/// its new lines. `keep_going` is asked between lines, so a long note can be given up on.
pub fn lines_of(segments: &[TranscriptSegment], call_audio: &[f32], from: f64, model: &crate::voice::SpeakerModel, keep_going: &(dyn Fn() -> bool + Sync)) -> Vec<Line> {
    let rate = crate::voice::SAMPLE_RATE as f64;
    let todo: Vec<&TranscriptSegment> = segments.iter().filter(|s| s.speaker == super::OTHERS && s.end - s.start >= crate::voice::MIN_SECONDS).collect();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
    let chunk = todo.len().div_ceil(threads).max(1);
    let mut out: Vec<Line> = std::thread::scope(|scope| {
        let handles: Vec<_> = todo
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    let mut mine = Vec::new();
                    for s in part {
                        if !keep_going() {
                            break;
                        }
                        let at = |t: f64| (((t - from).max(0.0) * rate) as usize).min(call_audio.len());
                        let (a, b) = (at(s.start), at(s.end));
                        if let Some(vector) = model.embed(&call_audio[a..b]) {
                            mine.push(Line { start: s.start, end: s.end, vector });
                        }
                    }
                    mine
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// The transcript with each Others line its voice names. Lines the voices leave unnamed fall back
/// on the window alone (`speakers::who_spoke`).
pub fn name_others(segments: &[TranscriptSegment], voices: Option<&NoteVoices>, glances: &[Glance]) -> Vec<TranscriptSegment> {
    segments
        .iter()
        .map(|s| {
            let mut s = s.clone();
            if s.speaker == super::OTHERS {
                let by_voice = voices.and_then(|v| v.label_of(s.start, s.end));
                // A "Voice N" is only a fallback: the window naming the line outright wins.
                let named = match by_voice {
                    Some(l) if voices.is_some_and(|v| v.name_of(s.start, s.end).is_some()) => Some(l),
                    other => super::speakers::who_spoke(s.start, s.end, glances).or(other),
                };
                if let Some(name) = named {
                    s.speaker = name;
                }
            }
            s
        })
        .collect()
}

/// The library after learning from a note: each voice named from the window with enough talk
/// moves its person's voiceprint toward it, weighted by seconds. Voices named only by their
/// voiceprint teach nothing, so a wrong print cannot reinforce itself.
pub fn learn(library: &[Print], voices: &NoteVoices, today: &str) -> Vec<Print> {
    let mut out: Vec<Print> = library.to_vec();
    for v in &voices.voices {
        let (Some(name), Some("window")) = (v.name.as_deref(), v.how.as_deref()) else { continue };
        if v.seconds < LEARN_SECONDS {
            continue;
        }
        match out.iter_mut().find(|p| same_person(&p.name, name) && p.model == voices.model) {
            Some(p) => {
                let (old, new) = (p.seconds.min(PRINT_SECONDS_CAP), v.seconds);
                p.vector = mean_unit(&[&p.vector, &v.vector], &[old, new]);
                p.seconds = (old + new).min(PRINT_SECONDS_CAP);
                p.updated = today.to_string();
                if name.len() > p.name.len() {
                    p.name = name.to_string();
                }
            }
            None => out.push(Print { name: name.to_string(), vector: v.vector.clone(), seconds: v.seconds.min(PRINT_SECONDS_CAP), model: voices.model.clone(), updated: today.to_string() }),
        }
    }
    out
}

/// Names John gave voices in an earlier pass (`how` "john") put back on a new pass: each goes to
/// the voice that sounds most like it, if any is at least `SAME_VOICE` alike, over whatever name
/// the window or a voiceprint gave that voice, and any other voice holding that name that does not
/// sound like it loses it. John's word beats the guesses.
pub fn keep_johns(placed: &mut NoteVoices, before: &NoteVoices) {
    for old in before.voices.iter().filter(|v| v.how.as_deref() == Some("john")) {
        let Some(name) = old.name.clone() else { continue };
        let best = (0..placed.voices.len())
            .filter(|v| placed.voices[*v].how.as_deref() != Some("john"))
            .max_by(|a, b| cosine(&placed.voices[*a].vector, &old.vector).total_cmp(&cosine(&placed.voices[*b].vector, &old.vector)));
        let Some(v) = best.filter(|v| cosine(&placed.voices[*v].vector, &old.vector) >= SAME_VOICE) else { continue };
        placed.voices[v].name = Some(name.clone());
        placed.voices[v].how = Some("john".into());
        for u in 0..placed.voices.len() {
            if u != v && placed.voices[u].name.as_deref().is_some_and(|n| same_person(n, &name)) && cosine(&placed.voices[u].vector, &placed.voices[v].vector) < SAME_VOICE * 0.8 {
                placed.voices[u].name = None;
                placed.voices[u].how = None;
            }
        }
    }
}

/// What renaming the speaker shown as `from` to `to` saves as the transcript. `raw` is the
/// transcript as saved and `shown` the same lines as shown (`name_others`, line for line). A line
/// shown as `from` is saved under `to`, except an Others line whose voice takes the name in
/// voices.json (`covered`): it stays "Others" on disk, so later voice passes still hear it and
/// the name stays with its voice. Every other line is saved as it was, never with the name it is
/// shown under. Returns the lines and how many were renamed.
pub fn renamed_lines(raw: &[TranscriptSegment], shown: &[TranscriptSegment], from: &str, to: &str, covered: impl Fn(f64, f64) -> bool) -> (Vec<TranscriptSegment>, usize) {
    let mut changed = 0;
    let out = raw
        .iter()
        .zip(shown)
        .map(|(r, s)| {
            let mut r = r.clone();
            if s.speaker == from {
                changed += 1;
                if !(r.speaker == super::OTHERS && covered(r.start, r.end)) {
                    r.speaker = to.to_string();
                }
            }
            r
        })
        .collect();
    (out, changed)
}

/// A name John gave a voice in a note, by what it was shown as: those voices take the name, as
/// if the window had named them, so `learn` keeps it. Returns how many voices took it.
pub fn rename(voices: &mut NoteVoices, shown: &str, name: &str) -> usize {
    let name = name.trim();
    let which = voices.shown_as(shown);
    for v in &which {
        voices.voices[*v].name = (!name.is_empty()).then(|| name.to_string());
        voices.voices[*v].how = voices.voices[*v].name.as_ref().map(|_| "window".to_string());
    }
    which.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(angle: f32) -> Vec<f32> {
        vec![angle.cos(), angle.sin(), 0.0]
    }
    fn line(start: f64, end: f64, angle: f32) -> Line {
        Line { start, end, vector: v(angle) }
    }
    fn tile(name: &str, unmuted: bool) -> Tile {
        Tile { name: name.into(), unmuted, area: 1.0 }
    }
    fn glance(t: f64, unmuted: &[&str]) -> Glance {
        let all = ["Pat Lee", "Sam Roe", "Ana Ruiz", "Jo Doe"];
        Glance { t, me: Some("Jo Doe".into()), tiles: all.iter().map(|n| tile(n, unmuted.contains(n))).collect() }
    }
    #[test]
    fn a_rename_keeps_voiced_lines_as_others_so_later_passes_still_hear_them() {
        let seg = |s: f64, who: &str| TranscriptSegment::new(s, s + 2.0, who, "words");
        let raw = vec![seg(0.0, "You"), seg(3.0, "Others"), seg(6.0, "Others"), seg(9.0, "Others"), seg(12.0, "Others")];
        // Shown: a voice named "Voice 1" at 3 and 9, the window naming 6, 12 unnamed.
        let shown = vec![seg(0.0, "You"), seg(3.0, "Voice 1"), seg(6.0, "Voice 1"), seg(9.0, "Voice 1"), seg(12.0, "Others")];
        let covered = |s: f64, _e: f64| s == 3.0 || s == 9.0;
        let (out, changed) = renamed_lines(&raw, &shown, "Voice 1", "Pat Lee", covered);
        assert_eq!(changed, 3);
        let who: Vec<&str> = out.iter().map(|s| s.speaker.as_str()).collect();
        assert_eq!(who, ["You", "Others", "Pat Lee", "Others", "Others"], "voiced lines stay Others, the window's line takes the name, nothing else is baked in");
        // Renaming John's own lines writes the name: there is no voice to carry it.
        let (out, _) = renamed_lines(&raw, &raw, "You", "John", |_, _| true);
        assert_eq!(out[0].speaker, "John");
    }

    #[test]
    fn a_name_john_gave_beats_the_window_on_the_next_pass() {
        let voice = |angle: f32, name: Option<&str>, how: Option<&str>| Voice { vector: v(angle), seconds: 30.0, name: name.map(String::from), how: how.map(String::from) };
        let before = NoteVoices { model: "m".into(), voices: vec![voice(0.0, Some("Ana Ruiz"), Some("john")), voice(1.5, Some("Sam Roe"), Some("window"))], lines: vec![], learned: false };
        // The new pass: the window wrongly calls the first voice Pat Lee, and a different-sounding
        // voice is called Ana Ruiz.
        let mut placed = NoteVoices { model: "m".into(), voices: vec![voice(0.05, Some("Pat Lee"), Some("window")), voice(1.5, Some("Ana Ruiz"), Some("voiceprint")), voice(3.0, None, None)], lines: vec![], learned: false };
        keep_johns(&mut placed, &before);
        assert_eq!((placed.voices[0].name.as_deref(), placed.voices[0].how.as_deref()), (Some("Ana Ruiz"), Some("john")));
        assert_eq!(placed.voices[1].name, None, "two different voices never share John's name");
        assert_eq!(placed.voices[2].name, None);
        // A voice that sounds like nobody John named keeps what it had.
        let mut other = NoteVoices { model: "m".into(), voices: vec![voice(3.0, Some("Pat Lee"), Some("window"))], lines: vec![], learned: false };
        keep_johns(&mut other, &before);
        assert_eq!(other.voices[0].name.as_deref(), Some("Pat Lee"));
    }

    fn people() -> Vec<String> {
        vec!["Pat Lee".into(), "Sam Roe".into(), "Ana Ruiz".into()]
    }

    #[test]
    fn lines_cluster_by_voice() {
        let lines = vec![line(0.0, 3.0, 0.0), line(5.0, 8.0, 0.05), line(10.0, 13.0, 1.5), line(15.0, 18.0, 1.45)];
        let g = cluster(&lines);
        assert_eq!(g[0], g[1]);
        assert_eq!(g[2], g[3]);
        assert_ne!(g[0], g[2]);
    }

    #[test]
    fn two_people_both_unmuted_are_told_apart_by_elimination() {
        // Pat's voice speaks while Pat and Sam are unmuted, so it fits both. Sam's voice speaks
        // once beside Ana and once beside Pat, so it fits only Sam; with Sam taken, Pat's voice
        // is left with Pat.
        let lines = vec![line(0.0, 4.0, 0.0), line(10.0, 14.0, 0.02), line(20.0, 24.0, 1.5), line(30.0, 34.0, 1.52)];
        let glances = vec![
            glance(1.0, &["Pat Lee", "Sam Roe"]),
            glance(11.0, &["Pat Lee", "Sam Roe"]),
            glance(21.0, &["Sam Roe", "Ana Ruiz"]),
            glance(31.0, &["Sam Roe", "Pat Lee"]),
        ];
        let out = place(&lines, &glances, &people(), &[], "m");
        let name = |t: f64| out.name_of(t, t + 4.0).map(str::to_string);
        assert_eq!(name(20.0).as_deref(), Some("Sam Roe"));
        assert_eq!(name(0.0).as_deref(), Some("Pat Lee"));
    }

    #[test]
    fn the_voice_with_the_most_talk_claims_the_name_first() {
        let lines = vec![line(0.0, 2.0, 1.5), line(10.0, 40.0, 0.0), line(50.0, 80.0, 0.02)];
        let glances = vec![glance(1.0, &["Pat Lee"]), glance(20.0, &["Pat Lee"]), glance(60.0, &["Pat Lee"])];
        let out = place(&lines, &glances, &people(), &[], "m");
        assert_eq!(out.name_of(10.0, 40.0), Some("Pat Lee"));
        assert_eq!(out.name_of(0.0, 2.0), None);
    }

    #[test]
    fn a_voice_that_fits_two_people_stays_unnamed() {
        let lines = vec![line(0.0, 4.0, 0.0), line(10.0, 14.0, 0.02)];
        let glances = vec![glance(1.0, &["Pat Lee", "Sam Roe"]), glance(11.0, &["Pat Lee", "Sam Roe"])];
        let out = place(&lines, &glances, &people(), &[], "m");
        assert_eq!(out.name_of(0.0, 4.0), None);
    }

    #[test]
    fn a_voiceprint_names_a_voice_the_window_cannot() {
        let lines = vec![line(0.0, 4.0, 0.0), line(10.0, 14.0, 0.02)];
        let glances = vec![glance(1.0, &["Pat Lee", "Sam Roe"]), glance(11.0, &["Pat Lee", "Sam Roe"])];
        let prints = vec![Print { name: "Sam Roe".into(), vector: v(0.01), seconds: 60.0, model: "m".into(), updated: "".into() }];
        let out = place(&lines, &glances, &people(), &prints, "m");
        assert_eq!(out.name_of(0.0, 4.0), Some("Sam Roe"));
        // A print from another model, or of someone not on the call, says nothing.
        let other = vec![Print { model: "x".into(), ..prints[0].clone() }];
        assert_eq!(place(&lines, &glances, &people(), &other, "m").name_of(0.0, 4.0), None);
        let absent = vec![Print { name: "Kim Park".into(), ..prints[0].clone() }];
        assert_eq!(place(&lines, &glances, &people(), &absent, "m").name_of(0.0, 4.0), None);
    }

    #[test]
    fn a_voiceprint_is_not_believed_for_someone_muted_while_the_voice_spoke() {
        let lines = vec![line(0.0, 4.0, 0.0)];
        let glances = vec![glance(1.0, &["Pat Lee"])];
        let prints = vec![Print { name: "Sam Roe".into(), vector: v(0.0), seconds: 60.0, model: "m".into(), updated: "".into() }];
        let out = place(&lines, &glances, &people(), &prints, "m");
        assert_eq!(out.name_of(0.0, 4.0), Some("Pat Lee"));
    }

    #[test]
    fn a_short_stray_voice_takes_the_name_of_the_voice_it_sounds_like() {
        let print = |name: &str, angle: f32| Print { name: name.into(), vector: v(angle), seconds: 60.0, model: "m".into(), updated: "".into() };
        let both = |t: f64| glance(t, &["Pat Lee", "Sam Roe"]);
        // Pat talks for 30 s; a 3 s line sounds roughly like Pat (0.45 alike), too rough to group.
        let lines = vec![line(0.0, 30.0, 0.0), line(40.0, 43.0, 1.1)];
        // Only Pat is unmuted, as in a one-on-one: the window has nobody else to offer.
        let glances = vec![glance(1.0, &["Pat Lee"]), glance(41.0, &["Pat Lee"])];
        let out = place(&lines, &glances, &people(), &[print("Pat Lee", 0.0)], "m");
        assert_eq!(out.voices.len(), 2, "still two voices");
        assert_eq!(out.name_of(40.0, 43.0), Some("Pat Lee"));
        assert_eq!(out.voices[out.voice_at(40.0, 43.0).unwrap()].how.as_deref(), Some("near"));
        assert_eq!(learn(&[], &out, "d").len(), 0, "a stray teaches the voiceprints nothing");
        // As near Sam as Pat: it could be either, so it stays unnamed.
        let three = vec![line(0.0, 30.0, 0.0), line(40.0, 43.0, 1.1), line(50.0, 80.0, 2.2)];
        let between3 = place(&three, &[both(1.0), both(41.0), both(51.0)], &people(), &[print("Pat Lee", 0.0), print("Sam Roe", 2.2)], "m");
        assert_eq!(between3.name_of(40.0, 43.0), None);
        // Pat was muted while it spoke: not Pat.
        let muted = place(&lines, &[both(1.0), glance(41.0, &["Sam Roe", "Ana Ruiz"])], &people(), &[print("Pat Lee", 0.0)], "m");
        assert_eq!(muted.name_of(40.0, 43.0), None);
        // A voice with enough talk to be someone is never folded in.
        let long = vec![line(0.0, 30.0, 0.0), line(40.0, 60.0, 1.1)];
        assert_eq!(place(&long, &glances, &people(), &[print("Pat Lee", 0.0)], "m").name_of(40.0, 60.0), None);
    }

    #[test]
    fn a_note_the_voiceprints_learned_from_says_so_and_old_files_still_load() {
        let old: NoteVoices = serde_json::from_str(r#"{"model":"m","voices":[],"lines":[]}"#).unwrap();
        assert!(!old.learned);
        assert!(!serde_json::to_string(&old).unwrap().contains("learned"));
        let after = NoteVoices { learned: true, ..old };
        assert!(serde_json::from_str::<NoteVoices>(&serde_json::to_string(&after).unwrap()).unwrap().learned);
    }

    #[test]
    fn two_different_voices_never_share_a_name() {
        // Both voices fit only Pat by the window; they sound nothing alike, so only the one with
        // more talk keeps the name.
        let lines = vec![line(0.0, 10.0, 0.0), line(20.0, 24.0, 1.5)];
        let glances = vec![glance(1.0, &["Pat Lee"]), glance(21.0, &["Pat Lee"])];
        let prints = vec![Print { name: "Pat Lee".into(), vector: v(1.5), seconds: 60.0, model: "m".into(), updated: "".into() }];
        let out = place(&lines, &glances, &people(), &prints, "m");
        let named: Vec<_> = out.voices.iter().filter(|v| v.name.as_deref() == Some("Pat Lee")).collect();
        assert_eq!(named.len(), 1);
    }

    #[test]
    fn learning_takes_only_window_names_with_enough_talk() {
        let voices = NoteVoices {
            model: "m".into(),
            voices: vec![
                Voice { vector: v(0.0), seconds: 30.0, name: Some("Pat Lee".into()), how: Some("window".into()) },
                Voice { vector: v(1.0), seconds: 30.0, name: Some("Sam Roe".into()), how: Some("voiceprint".into()) },
                Voice { vector: v(2.0), seconds: 5.0, name: Some("Ana Ruiz".into()), how: Some("window".into()) },
            ],
            lines: vec![],
            learned: false,
        };
        let lib = learn(&[], &voices, "2026-12-10");
        assert_eq!(lib.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Pat Lee"]);
        let again = learn(&lib, &voices, "2026-12-11");
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].seconds, 60.0);
    }

    #[test]
    fn unnamed_lines_fall_back_on_the_window_and_you_stays_you() {
        let segs = vec![TranscriptSegment::new(0.0, 4.0, "Others", "Hello."), TranscriptSegment::new(5.0, 6.0, "You", "Hi."), TranscriptSegment::new(10.0, 11.0, "Others", "Short.")];
        let voices = NoteVoices { model: "m".into(), voices: vec![Voice { vector: v(0.0), seconds: 4.0, name: Some("Pat Lee".into()), how: None }], lines: vec![(0.0, 4.0, 0)], learned: false };
        let glances = vec![glance(10.0, &["Sam Roe"])];
        let named: Vec<String> = name_others(&segs, Some(&voices), &glances).into_iter().map(|s| s.speaker).collect();
        assert_eq!(named, ["Pat Lee", "You", "Sam Roe"]);
    }

    #[test]
    fn unnamed_voices_with_enough_talk_are_numbered_and_can_be_renamed() {
        let mut nv = NoteVoices {
            model: "m".into(),
            voices: vec![
                Voice { vector: v(0.0), seconds: 30.0, name: None, how: None },
                Voice { vector: v(1.0), seconds: 5.0, name: None, how: None },
                Voice { vector: v(2.0), seconds: 20.0, name: None, how: None },
            ],
            lines: vec![(50.0, 80.0, 0), (10.0, 15.0, 1), (20.0, 40.0, 2)],
            learned: false,
        };
        assert_eq!(nv.label_of(20.0, 40.0).as_deref(), Some("Voice 1"));
        assert_eq!(nv.label_of(50.0, 80.0).as_deref(), Some("Voice 2"));
        assert_eq!(nv.label_of(10.0, 15.0), None);
        assert_eq!(rename(&mut nv, "Voice 2", "Pat Lee"), 1);
        assert_eq!(nv.label_of(50.0, 80.0).as_deref(), Some("Pat Lee"));
        assert_eq!(nv.label_of(20.0, 40.0).as_deref(), Some("Voice 1"));
        assert_eq!(learn(&[], &nv, "d")[0].name, "Pat Lee");
    }

    #[test]
    fn people_on_call_leaves_out_john_and_repeats() {
        let g = vec![glance(1.0, &[])];
        let p = people_on_call(&g, &["Pat".into(), "Kim Park".into()], Some("Jo Doe"));
        assert_eq!(p, ["Pat Lee", "Sam Roe", "Ana Ruiz", "Kim Park"]);
    }
}
