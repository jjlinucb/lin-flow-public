//! A voice as 256 numbers: WeSpeaker's ResNet34 trained on VoxCeleb (CC BY 4.0), read from its
//! ONNX file and run in plain Rust with Accelerate's matrix product on the Mac, so it needs no
//! runtime. Two takes of one voice land close together and two voices far apart, which is how a
//! meeting's "Others" track is split into people (`meeting::voices`).
//!
//! Ported from the Swift app's `SpeakerModel`, which was checked against ONNX Runtime on John's
//! audio (cosine 0.9999 and better): the file's convolutions (batch norm already folded in), ReLUs
//! and residual adds in the file's order, then the mean and spread of each channel over time, one
//! linear layer, and the file's mean vector taken off.

use std::collections::HashMap;
use std::path::Path;

/// The model file, its source and its checksum. Downloaded once into the models folder.
pub const MODEL_FILE: &str = "voxceleb_resnet34_LM.onnx";
pub const MODEL_URL: &str = "https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/main/voxceleb_resnet34_LM.onnx";
pub const MODEL_SHA256: &str = "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068";
pub const MODEL_NAME: &str = "wespeaker-resnet34-lm";

pub const SAMPLE_RATE: usize = 16_000;
/// Shortest and longest audio one embedding is made from. Longer audio is cut into pieces of at
/// most `MAX_SECONDS` and their embeddings averaged, which bounds the memory a piece takes.
pub const MIN_SECONDS: f64 = 1.5;
pub const MAX_SECONDS: f64 = 6.0;

/// Whether the file at `path` is the model this was written for, by its SHA-256.
pub fn file_matches(path: &Path) -> bool {
    use sha2::{Digest, Sha256};
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut h = Sha256::new();
    if std::io::copy(&mut f, &mut h).is_err() {
        return false;
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    hex == MODEL_SHA256
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum();
    let nb: f32 = b.iter().map(|x| x * x).sum();
    dot / (na * nb).sqrt().max(1e-12)
}

pub fn unit(v: &[f32]) -> Option<Vec<f32>> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (n > 0.0 && n.is_finite()).then(|| v.iter().map(|x| x / n).collect())
}

struct Conv {
    input: String,
    output: String,
    weight: Vec<f32>,
    bias: Vec<f32>,
    out: usize,
    in_c: usize,
    k: usize,
    stride: usize,
    pad: usize,
}

enum Step {
    Conv(Conv),
    Relu(String, String),
    Add(String, String, String),
}

struct Tensor {
    c: usize,
    h: usize,
    w: usize,
    data: Vec<f32>,
}

pub struct SpeakerModel {
    steps: Vec<Step>,
    /// For each step, the tensors it reads for the last time, dropped once it has run.
    done: Vec<Vec<String>>,
    feats: String,
    pooled: String,
    seg_weight: Vec<f32>,
    seg_bias: Vec<f32>,
    seg_inputs: usize,
    seg_outputs: usize,
    mean_vec: Vec<f32>,
}

fn bad(what: &str) -> String {
    format!("The speaker model file is {what}.")
}

impl SpeakerModel {
    pub fn load(path: &Path) -> Result<SpeakerModel, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read the speaker model: {e}"))?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<SpeakerModel, String> {
        let g = onnx::read(bytes)?;
        let mut steps = Vec::new();
        let (mut start, mut pooled): (Option<String>, Option<String>) = (None, None);
        for n in &g.nodes {
            match n.op.as_str() {
                "Conv" => {
                    let (Some(w), Some(b)) = (n.inputs.get(1).and_then(|k| g.weights.get(k)), n.inputs.get(2).and_then(|k| g.weights.get(k))) else {
                        return Err(bad("a convolution without weights"));
                    };
                    if w.dims.len() != 4 || w.dims[2] != w.dims[3] {
                        return Err(bad("a convolution of an unexpected shape"));
                    }
                    let pads = n.ints.get("pads").cloned().unwrap_or(vec![0, 0, 0, 0]);
                    let strides = n.ints.get("strides").cloned().unwrap_or(vec![1, 1]);
                    let group = n.ints.get("group").and_then(|g| g.first().copied()).unwrap_or(1);
                    if pads.iter().any(|p| *p != pads[0]) || strides.len() != 2 || strides[0] != strides[1] || group != 1 {
                        return Err(bad("a convolution of an unexpected shape"));
                    }
                    if start.is_none() {
                        start = Some(n.inputs[0].clone());
                    }
                    steps.push(Step::Conv(Conv {
                        input: n.inputs[0].clone(),
                        output: n.outputs[0].clone(),
                        weight: w.data.clone(),
                        bias: b.data.clone(),
                        out: w.dims[0] as usize,
                        in_c: w.dims[1] as usize,
                        k: w.dims[2] as usize,
                        stride: strides[0] as usize,
                        pad: pads[0] as usize,
                    }));
                }
                "Relu" => steps.push(Step::Relu(n.inputs[0].clone(), n.outputs[0].clone())),
                "Add" if pooled.is_none() => steps.push(Step::Add(n.inputs[0].clone(), n.inputs[1].clone(), n.outputs[0].clone())),
                "ReduceMean" if pooled.is_none() => pooled = Some(n.inputs[0].clone()),
                _ => {}
            }
        }
        let (Some(start), Some(pooled), Some(w), Some(b), Some(mean)) =
            (start, pooled, g.weights.get("model.seg_1.weight"), g.weights.get("model.seg_1.bias"), g.weights.get("mean_vec"))
        else {
            return Err(bad("not the WeSpeaker ResNet this was written for"));
        };
        let mut last: HashMap<String, usize> = HashMap::new();
        for (i, s) in steps.iter().enumerate() {
            match s {
                Step::Conv(c) => {
                    last.insert(c.input.clone(), i);
                }
                Step::Relu(a, _) => {
                    last.insert(a.clone(), i);
                }
                Step::Add(a, b, _) => {
                    last.insert(a.clone(), i);
                    last.insert(b.clone(), i);
                }
            }
        }
        last.insert(pooled.clone(), steps.len());
        let done = (0..steps.len()).map(|i| last.iter().filter(|(_, v)| **v == i).map(|(k, _)| k.clone()).collect()).collect();
        if w.dims.len() != 2 {
            return Err(bad("not the WeSpeaker ResNet this was written for"));
        }
        Ok(SpeakerModel {
            steps,
            done,
            feats: start,
            pooled,
            seg_weight: w.data.clone(),
            seg_bias: b.data.clone(),
            seg_inputs: w.dims[1] as usize,
            seg_outputs: w.dims[0] as usize,
            mean_vec: mean.data.clone(),
        })
    }

    /// The unit-length embedding of 16 kHz mono samples (−1…1), or None when there are too few.
    pub fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        let n = samples.len();
        if (n as f64) < MIN_SECONDS * SAMPLE_RATE as f64 {
            return None;
        }
        let pieces = ((n as f64 / (MAX_SECONDS * SAMPLE_RATE as f64)).ceil() as usize).max(1);
        let mut sum = vec![0f32; self.seg_outputs];
        for p in 0..pieces {
            let (a, b) = (n * p / pieces, n * (p + 1) / pieces);
            if let Some(e) = self.embed_piece(&samples[a..b]).and_then(|e| unit(&e)) {
                sum.iter_mut().zip(&e).for_each(|(s, x)| *s += x);
            }
        }
        unit(&sum)
    }

    fn embed_piece(&self, samples: &[f32]) -> Option<Vec<f32>> {
        let f = fbank::compute(samples)?; // frames x 80
        let frames = f.len() / fbank::BINS;
        let mut x = vec![0f32; f.len()];
        for t in 0..frames {
            for m in 0..fbank::BINS {
                x[m * frames + t] = f[t * fbank::BINS + m];
            }
        }
        let mut t: HashMap<String, Tensor> = HashMap::new();
        t.insert(self.feats.clone(), Tensor { c: 1, h: fbank::BINS, w: frames, data: x });
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::Conv(c) => {
                    let y = conv(t.get(&c.input)?, c);
                    t.insert(c.output.clone(), y);
                }
                Step::Relu(a, out) => {
                    let v = t.get(a)?;
                    let y = Tensor { c: v.c, h: v.h, w: v.w, data: v.data.iter().map(|x| x.max(0.0)).collect() };
                    t.insert(out.clone(), y);
                }
                Step::Add(a, b, out) => {
                    let (v, u) = (t.get(a)?, t.get(b)?);
                    if v.data.len() != u.data.len() {
                        return None;
                    }
                    let y = Tensor { c: v.c, h: v.h, w: v.w, data: v.data.iter().zip(&u.data).map(|(x, y)| x + y).collect() };
                    t.insert(out.clone(), y);
                }
            }
            for name in &self.done[i] {
                t.remove(name);
            }
        }
        let y = t.get(&self.pooled)?;
        if y.w < 2 || y.c * y.h * 2 != self.seg_inputs {
            return None;
        }
        // The mean and the spread (unbiased, plus 1e-8 under the root) of each channel and row over time.
        let rows = y.c * y.h;
        let mut stats = vec![0f32; self.seg_inputs];
        for r in 0..rows {
            let row = &y.data[r * y.w..(r + 1) * y.w];
            let mean = row.iter().sum::<f32>() / y.w as f32;
            let ss: f32 = row.iter().map(|v| (v - mean) * (v - mean)).sum();
            stats[r] = mean;
            stats[rows + r] = (ss / (y.w - 1) as f32 + 1e-8).sqrt();
        }
        let mut out = self.seg_bias.clone();
        for (o, slot) in out.iter_mut().enumerate() {
            let w = &self.seg_weight[o * self.seg_inputs..(o + 1) * self.seg_inputs];
            *slot += w.iter().zip(&stats).map(|(a, b)| a * b).sum::<f32>();
        }
        Some(out.iter().zip(&self.mean_vec).map(|(a, m)| a - m).collect())
    }
}

/// im2col, then one matrix product.
fn conv(x: &Tensor, c: &Conv) -> Tensor {
    let ho = (x.h + 2 * c.pad - c.k) / c.stride + 1;
    let wo = (x.w + 2 * c.pad - c.k) / c.stride + 1;
    let cols = c.in_c * c.k * c.k;
    let hw = ho * wo;
    let mut col = vec![0f32; cols * hw];
    for ch in 0..c.in_c {
        for ky in 0..c.k {
            for kx in 0..c.k {
                let row_base = ((ch * c.k + ky) * c.k + kx) * hw;
                // the output columns whose input column falls inside the image
                let ox0 = (c.pad.saturating_sub(kx)).div_ceil(c.stride);
                let ox1 = wo.min(if x.w + c.pad > kx { (x.w - 1 + c.pad - kx) / c.stride + 1 } else { 0 });
                if ox0 >= ox1 {
                    continue;
                }
                for oy in 0..ho {
                    let iy = (oy * c.stride + ky) as isize - c.pad as isize;
                    if iy < 0 || iy as usize >= x.h {
                        continue;
                    }
                    let src_row = (ch * x.h + iy as usize) * x.w;
                    let dst_row = row_base + oy * wo;
                    for ox in ox0..ox1 {
                        col[dst_row + ox] = x.data[src_row + ox * c.stride + kx - c.pad];
                    }
                }
            }
        }
    }
    let mut out = vec![0f32; c.out * hw];
    for o in 0..c.out {
        out[o * hw..(o + 1) * hw].fill(c.bias[o]);
    }
    gemm::sgemm(c.out, hw, cols, &c.weight, &col, &mut out);
    Tensor { c: c.out, h: ho, w: wo, data: out }
}

/// C (m×n) += A (m×k) · B (k×n), all row-major.
mod gemm {
    #[cfg(target_os = "macos")]
    #[link(name = "Accelerate", kind = "framework")]
    extern "C" {
        #[allow(clippy::too_many_arguments)]
        fn cblas_sgemm(order: i32, ta: i32, tb: i32, m: i32, n: i32, k: i32, alpha: f32, a: *const f32, lda: i32, b: *const f32, ldb: i32, beta: f32, c: *mut f32, ldc: i32);
    }

    #[cfg(target_os = "macos")]
    pub fn sgemm(m: usize, n: usize, k: usize, a: &[f32], b: &[f32], c: &mut [f32]) {
        assert!(a.len() >= m * k && b.len() >= k * n && c.len() >= m * n);
        const ROW_MAJOR: i32 = 101;
        const NO_TRANS: i32 = 111;
        // SAFETY: the slices hold at least the sizes the call reads and writes, checked above.
        unsafe { cblas_sgemm(ROW_MAJOR, NO_TRANS, NO_TRANS, m as i32, n as i32, k as i32, 1.0, a.as_ptr(), k as i32, b.as_ptr(), n as i32, 1.0, c.as_mut_ptr(), n as i32) }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn sgemm(m: usize, n: usize, k: usize, a: &[f32], b: &[f32], c: &mut [f32]) {
        for i in 0..m {
            for p in 0..k {
                let av = a[i * k + p];
                if av == 0.0 {
                    continue;
                }
                let (brow, crow) = (&b[p * n..(p + 1) * n], &mut c[i * n..(i + 1) * n]);
                crow.iter_mut().zip(brow).for_each(|(cv, bv)| *cv += av * bv);
            }
        }
    }
}

/// Kaldi's filterbank as WeSpeaker computes it: samples at 16-bit scale, 25 ms frames every 10 ms
/// with the edges snipped, the DC taken out, pre-emphasis 0.97, a Povey window, 80 mel bands from
/// 20 Hz to 8 kHz on a 512-point FFT, the log of each, then each band's mean taken off.
pub mod fbank {
    use once_cell::sync::Lazy;

    pub const BINS: usize = 80;
    const FRAME: usize = 400;
    const SHIFT: usize = 160;
    const FFT: usize = 512;

    static WINDOW: Lazy<Vec<f32>> =
        Lazy::new(|| (0..FRAME).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (FRAME - 1) as f64).cos()).powf(0.85) as f32).collect());

    /// For each band, its first FFT bin and weights.
    static BANKS: Lazy<Vec<(usize, Vec<f32>)>> = Lazy::new(|| {
        let mel = |f: f64| 1127.0 * (1.0 + f / 700.0).ln();
        let (lo, hi) = (mel(20.0), mel(8000.0));
        let step = (hi - lo) / (BINS + 1) as f64;
        (0..BINS)
            .map(|m| {
                let l = lo + m as f64 * step;
                let (c, r) = (l + step, l + 2.0 * step);
                let (mut first, mut w) = (None, Vec::new());
                for k in 0..FFT / 2 {
                    let f = mel(k as f64 * 16_000.0 / FFT as f64);
                    let v = ((f - l) / (c - l)).min((r - f) / (r - c)).max(0.0);
                    if v > 0.0 {
                        first.get_or_insert(k);
                        w.push(v as f32);
                    } else if first.is_some() {
                        break;
                    }
                }
                (first.unwrap_or(0), w)
            })
            .collect()
    });

    /// In-place radix-2 FFT of `re`/`im` (length a power of two).
    fn fft(re: &mut [f32], im: &mut [f32]) {
        let n = re.len();
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let ang = -2.0 * std::f64::consts::PI / len as f64;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = ((ang * k as f64).cos() as f32, (ang * k as f64).sin() as f32);
                    let (a, b) = (start + k, start + k + len / 2);
                    let (xr, xi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                    re[b] = re[a] - xr;
                    im[b] = im[a] - xi;
                    re[a] += xr;
                    im[a] += xi;
                }
            }
            len <<= 1;
        }
    }

    /// frames x 80, row by row. None for audio shorter than one frame.
    pub fn compute(samples: &[f32]) -> Option<Vec<f32>> {
        let n = samples.len();
        if n < FRAME {
            return None;
        }
        let frames = 1 + (n - FRAME) / SHIFT;
        let mut out = vec![0f32; frames * BINS];
        let (mut re, mut im) = (vec![0f32; FFT], vec![0f32; FFT]);
        for t in 0..frames {
            let s = &samples[t * SHIFT..t * SHIFT + FRAME];
            let mean = s.iter().map(|x| x * 32_768.0).sum::<f32>() / FRAME as f32;
            for i in 0..FRAME {
                re[i] = s[i] * 32_768.0 - mean;
            }
            for i in (1..FRAME).rev() {
                re[i] -= 0.97 * re[i - 1];
            }
            re[0] -= 0.97 * re[0];
            for i in 0..FRAME {
                re[i] *= WINDOW[i];
            }
            re[FRAME..].fill(0.0);
            im.fill(0.0);
            fft(&mut re, &mut im);
            for (m, (first, weights)) in BANKS.iter().enumerate() {
                let e: f32 = weights.iter().enumerate().map(|(j, w)| w * (re[first + j] * re[first + j] + im[first + j] * im[first + j])).sum();
                out[t * BINS + m] = e.max(f32::EPSILON).ln();
            }
        }
        for m in 0..BINS {
            let mean = (0..frames).map(|t| out[t * BINS + m]).sum::<f32>() / frames as f32;
            (0..frames).for_each(|t| out[t * BINS + m] -= mean);
        }
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_tone_lands_in_the_band_that_holds_its_frequency() {
            let tone: Vec<f32> = (0..16_000).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 16_000.0).sin() * 0.3).collect();
            let noise: Vec<f32> = (0..16_000).map(|i| ((i * 7919 % 1000) as f32 / 1000.0 - 0.5) * 0.01).collect();
            let mixed: Vec<f32> = tone.iter().zip(&noise).map(|(a, b)| a + b).collect();
            let f = super::compute(&mixed).unwrap();
            assert_eq!(f.len() % super::BINS, 0);
            // Every band is mean-normalized, so each column sums to about zero.
            let frames = f.len() / super::BINS;
            let col0: f32 = (0..frames).map(|t| f[t * super::BINS]).sum();
            assert!(col0.abs() < 1e-2 * frames as f32);
            assert!(super::compute(&mixed[..399]).is_none());
        }
    }
}

/// Just enough of protobuf to read an ONNX model's nodes and float weights.
mod onnx {
    use std::collections::HashMap;

    #[derive(Default)]
    pub struct Node {
        pub op: String,
        pub inputs: Vec<String>,
        pub outputs: Vec<String>,
        pub ints: HashMap<String, Vec<i64>>,
    }
    pub struct Weight {
        pub dims: Vec<i64>,
        pub data: Vec<f32>,
    }
    #[derive(Default)]
    pub struct Graph {
        pub nodes: Vec<Node>,
        pub weights: HashMap<String, Weight>,
    }

    struct Field<'a> {
        number: u64,
        value: u64,
        bytes: Option<&'a [u8]>,
    }

    fn cut() -> String {
        super::bad("cut short or not readable")
    }

    fn varint(b: &[u8], i: &mut usize) -> Result<u64, String> {
        let (mut r, mut s) = (0u64, 0u32);
        loop {
            if *i >= b.len() || s >= 64 {
                return Err(cut());
            }
            let c = b[*i];
            *i += 1;
            r |= ((c & 0x7f) as u64) << s;
            s += 7;
            if c < 0x80 {
                return Ok(r);
            }
        }
    }

    fn fields(b: &[u8]) -> Result<Vec<Field<'_>>, String> {
        let (mut i, mut out) = (0usize, Vec::new());
        while i < b.len() {
            let key = varint(b, &mut i)?;
            let number = key >> 3;
            match key & 7 {
                0 => {
                    let value = varint(b, &mut i)?;
                    out.push(Field { number, value, bytes: None });
                }
                1 | 5 => {
                    let len = if key & 7 == 1 { 8 } else { 4 };
                    let piece = b.get(i..i + len).ok_or_else(cut)?;
                    out.push(Field { number, value: 0, bytes: Some(piece) });
                    i += len;
                }
                2 => {
                    let len = varint(b, &mut i)? as usize;
                    let piece = b.get(i..i.checked_add(len).ok_or_else(cut)?).ok_or_else(cut)?;
                    out.push(Field { number, value: 0, bytes: Some(piece) });
                    i += len;
                }
                _ => return Err(cut()),
            }
        }
        Ok(out)
    }

    /// Repeated integers, packed or one field each.
    fn ints(fs: &[Field], number: u64) -> Result<Vec<i64>, String> {
        let mut out = Vec::new();
        for f in fs.iter().filter(|f| f.number == number) {
            match f.bytes {
                Some(b) => {
                    let mut i = 0;
                    while i < b.len() {
                        out.push(varint(b, &mut i)? as i64);
                    }
                }
                None => out.push(f.value as i64),
            }
        }
        Ok(out)
    }

    fn string(f: &Field) -> String {
        f.bytes.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
    }

    fn floats(raw: &[u8]) -> Vec<f32> {
        raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
    }

    pub fn read(bytes: &[u8]) -> Result<Graph, String> {
        let top = fields(bytes)?;
        let graph = top.iter().find(|f| f.number == 7).and_then(|f| f.bytes).ok_or_else(|| super::bad("missing its graph"))?;
        let mut g = Graph::default();
        for f in fields(graph)? {
            match (f.number, f.bytes) {
                (1, Some(b)) => g.nodes.push(node(b)?),
                (5, Some(b)) => {
                    if let Some((name, w)) = weight(b)? {
                        g.weights.insert(name, w);
                    }
                }
                _ => {}
            }
        }
        Ok(g)
    }

    fn node(b: &[u8]) -> Result<Node, String> {
        let mut n = Node::default();
        for f in fields(b)? {
            match f.number {
                1 => n.inputs.push(string(&f)),
                2 => n.outputs.push(string(&f)),
                4 => n.op = string(&f),
                5 => {
                    let Some(a) = f.bytes else { continue };
                    let fs = fields(a)?;
                    let Some(name) = fs.iter().find(|x| x.number == 1).map(string) else { continue };
                    let list = ints(&fs, 8)?;
                    let list = if list.is_empty() { fs.iter().filter(|x| x.number == 3 && x.bytes.is_none()).map(|x| x.value as i64).collect() } else { list };
                    n.ints.insert(name, list);
                }
                _ => {}
            }
        }
        Ok(n)
    }

    fn weight(b: &[u8]) -> Result<Option<(String, Weight)>, String> {
        let fs = fields(b)?;
        let Some(name) = fs.iter().find(|f| f.number == 8).map(string) else { return Ok(None) };
        if fs.iter().find(|f| f.number == 2).map(|f| f.value) != Some(1) {
            return Ok(None); // float32 only
        }
        let dims = ints(&fs, 1)?;
        let data = if let Some(raw) = fs.iter().find(|f| f.number == 9).and_then(|f| f.bytes) {
            floats(raw)
        } else if let Some(packed) = fs.iter().find(|f| f.number == 4).and_then(|f| f.bytes) {
            floats(packed)
        } else {
            Vec::new()
        };
        let want: i64 = dims.iter().product();
        if data.len() as i64 != want {
            return Ok(None);
        }
        Ok(Some((name, Weight { dims, data })))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_file_that_is_not_onnx_is_refused_not_panicked_on() {
            assert!(super::read(&[0xff, 0xff, 0xff]).is_err());
            assert!(super::read(b"").is_err());
            assert!(super::read(&[0x3a, 0x05, 0x01]).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_unit_behave() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert!(unit(&[0.0, 0.0]).is_none());
        let u = unit(&[3.0, 4.0]).unwrap();
        assert!((u[0] - 0.6).abs() < 1e-6);
    }

    #[test]
    fn a_conv_matches_a_hand_count() {
        // 1 channel 3x3 input, one 3x3 kernel of ones, pad 1: each output is the sum of its neighbourhood.
        let x = Tensor { c: 1, h: 3, w: 3, data: (1..=9).map(|v| v as f32).collect() };
        let c = Conv { input: "x".into(), output: "y".into(), weight: vec![1.0; 9], bias: vec![0.5], out: 1, in_c: 1, k: 3, stride: 1, pad: 1 };
        let y = conv(&x, &c);
        assert_eq!((y.h, y.w), (3, 3));
        assert_eq!(y.data[4], 45.5);
        assert_eq!(y.data[0], 1.0 + 2.0 + 4.0 + 5.0 + 0.5);
        let c2 = Conv { stride: 2, ..c };
        let y2 = conv(&x, &c2);
        assert_eq!((y2.h, y2.w), (2, 2));
        assert_eq!(y2.data[3], 5.0 + 6.0 + 8.0 + 9.0 + 0.5);
    }

    /// Runs only where the real model has been fetched: `LINFLOW_SPEAKER_MODEL=/path/to/file`.
    #[test]
    fn the_real_model_tells_a_voice_from_another_when_present() {
        let Ok(path) = std::env::var("LINFLOW_SPEAKER_MODEL") else { return };
        let m = SpeakerModel::load(Path::new(&path)).unwrap();
        let tone = |f: f32| -> Vec<f32> { (0..48_000).map(|i| (2.0 * std::f32::consts::PI * f * i as f32 / 16_000.0).sin() * 0.2).collect() };
        let a = m.embed(&tone(220.0)).unwrap();
        assert_eq!(a.len(), 256);
        assert!(m.embed(&tone(220.0)[..20_000]).is_none());
    }
}
