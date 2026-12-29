//! Rewrites a GGUF with each layer's tensors together, as a payload on the console
//! (`build.sh magnitude-ps5-ggufpack`, `send.sh`; its arguments, `<input> <output>`, from
//! [`ARGUMENTS`], as elfldr gives a payload none).
//!
//! `/data` reads far apart slowly: reads of 832 KiB at places spread over 11 GB came at 137 to
//! 186 MB/s, within 2 GiB at 440 MB/s, within 256 MiB at about 2 GB/s (2026-12-13). Qwen4's GGUF
//! keeps each layer's gate and up experts together and every layer's down experts some 9.4 GB
//! further on, so every expert the engine streams is two reads that far apart. Here the tensors of
//! each layer follow each other (in their order in the file), and the tensors of no layer come
//! after the last layer's: a layer's experts lie within its 364 MiB.
//!
//! The header is copied byte for byte but for the tensors' offsets, and each tensor's bytes (with
//! the padding that followed them) are copied whole, so the model is the same model: the output is
//! read back and each tensor's bytes compared with the input's. The input is only read.

use ps5_std_rt as _;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::time::Instant;

const ARGUMENTS: &str = "/data/ggufpack.args";
const PIECE: usize = 16 << 20;

/// A tensor's name, its data's offset (from the data section's start), the bytes to its successor
/// (or the file's end), and where its offset is written in the header.
struct Tensor {
    name: String,
    offset: u64,
    bytes: u64,
    field: usize,
    /// Its outermost dimension (the last GGUF lists).
    outer: u64,
}

struct Header<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Header<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], String> {
        let end = self.at.checked_add(count).filter(|&end| end <= self.bytes.len()).ok_or("the header runs past what was read")?;
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn string(&mut self) -> Result<String, String> {
        let length = self.u64()? as usize;
        Ok(String::from_utf8_lossy(self.take(length)?).into_owned())
    }

    /// A metadata value of `kind`, skipped; a `u32`'s value returned.
    fn value(&mut self, kind: u32) -> Result<Option<u64>, String> {
        let fixed = match kind {
            0 | 1 | 7 => 1,
            2 | 3 => 2,
            4 | 5 | 6 => 4,
            10 | 11 | 12 => 8,
            8 => {
                self.string()?;
                return Ok(None);
            }
            9 => {
                let element = self.u32()?;
                let count = self.u64()?;
                for _ in 0..count {
                    self.value(element)?;
                }
                return Ok(None);
            }
            other => return Err(format!("metadata of an unknown kind {other}")),
        };
        let taken = self.take(fixed)?;
        Ok((kind == 4).then(|| u32::from_le_bytes(taken.try_into().unwrap()) as u64))
    }
}

/// The tensors of the GGUF whose first bytes are `bytes`, by offset, the data section's start,
/// and the alignment its tensors keep.
fn parse(bytes: &[u8], file_length: u64) -> Result<(Vec<Tensor>, u64, u64), String> {
    let mut header = Header { bytes, at: 0 };
    if header.take(4)? != b"GGUF" {
        return Err("no GGUF magic".into());
    }
    let version = header.u32()?;
    if version < 2 {
        return Err(format!("GGUF version {version}"));
    }
    let (tensors, entries) = (header.u64()?, header.u64()?);
    let mut alignment = 32u64;
    for _ in 0..entries {
        let key = header.string()?;
        let kind = header.u32()?;
        let value = header.value(kind)?;
        if key == "general.alignment" {
            alignment = value.ok_or("general.alignment is no u32")?;
        }
    }
    let mut list = Vec::new();
    for _ in 0..tensors {
        let name = header.string()?;
        let dimensions = header.u32()?;
        let mut outer = 1;
        for _ in 0..dimensions {
            outer = header.u64()?;
        }
        header.u32()?;
        let field = header.at;
        let offset = header.u64()?;
        list.push(Tensor { name, offset, bytes: 0, field, outer });
    }
    let data = (header.at as u64).next_multiple_of(alignment);
    list.sort_by_key(|tensor| tensor.offset);
    for index in 0..list.len() {
        let end = list.get(index + 1).map(|next| next.offset).unwrap_or(file_length - data);
        list[index].bytes = end - list[index].offset;
    }
    Ok((list, data, alignment))
}

/// The layer a tensor's name gives (`blk.<n>.`), the tensors of none after every layer's.
fn layer(name: &str) -> u64 {
    name.strip_prefix("blk.").and_then(|rest| rest.split('.').next()).and_then(|number| number.parse().ok()).unwrap_or(u64::MAX)
}

/// The tensors of a layer whose outermost dimension is its experts: its router's rows and its
/// experts' gate, up and down stacks. Moving each one's slices by the same permutation leaves the
/// layer's output the same.
const EXPERT_TENSORS: [&str; 4] = ["ffn_gate_inp.weight", "ffn_gate_exps.weight", "ffn_up_exps.weight", "ffn_down_exps.weight"];

/// The permutation a file of lines `<layer> <e0> <e1> ...` gives each layer: its expert `i` in the
/// output is its expert `e_i` in the input.
fn permutations(path: &str) -> Result<std::collections::HashMap<u64, Vec<u64>>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    let mut layers = std::collections::HashMap::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let numbers = line.split_whitespace().map(|word| word.parse::<u64>().map_err(|error| format!("{path}: {error}"))).collect::<Result<Vec<_>, _>>()?;
        let (&layer, order) = numbers.split_first().ok_or("an empty permutation line")?;
        let mut seen = vec![false; order.len()];
        for &expert in order {
            match seen.get_mut(expert as usize) {
                Some(slot) if !*slot => *slot = true,
                _ => return Err(format!("layer {layer}'s order is no permutation of 0..{}", order.len())),
            }
        }
        layers.insert(layer, order.to_vec());
    }
    Ok(layers)
}

/// The permutation of `name`'s layer when `name` is one of its expert tensors.
fn permuted<'a>(name: &str, layers: &'a std::collections::HashMap<u64, Vec<u64>>) -> Option<&'a [u64]> {
    let rest = name.strip_prefix("blk.")?;
    let (layer, tensor) = rest.split_once('.')?;
    EXPERT_TENSORS.contains(&tensor).then_some(())?;
    layers.get(&layer.parse().ok()?).map(Vec::as_slice)
}

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3))
}

fn run(input: &str, output: &str, expert_order: Option<&str>) -> Result<(), String> {
    let layers = match expert_order {
        Some(path) => permutations(path)?,
        None => Default::default(),
    };
    let began = Instant::now();
    let source = File::open(input).map_err(|error| format!("{input}: {error}"))?;
    let length = source.metadata().map_err(|error| error.to_string())?.len();
    let mut head = vec![0u8; (64 << 20).min(length as usize)];
    (&source).read_exact(&mut head).map_err(|error| format!("reading the header: {error}"))?;
    let (mut tensors, data, alignment) = parse(&head, length)?;
    println!("ggufpack: {input}: {} tensors, data from {data}, aligned to {alignment}, {} MiB", tensors.len(), length >> 20);

    // The new order and offsets.
    let mut order = (0..tensors.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| (layer(&tensors[index].name), tensors[index].offset));
    let mut placed = vec![0u64; tensors.len()];
    let mut at = 0u64;
    for &index in &order {
        at = at.next_multiple_of(alignment);
        placed[index] = at;
        at += tensors[index].bytes;
    }
    let total = data + at;

    // The header with the new offsets.
    let mut header = head[..data as usize].to_vec();
    for (index, tensor) in tensors.iter().enumerate() {
        header[tensor.field..tensor.field + 8].copy_from_slice(&placed[index].to_le_bytes());
    }
    if let Some(parent) = std::path::Path::new(output).parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    let target = OpenOptions::new().write(true).read(true).create_new(true).open(output).map_err(|error| format!("{output}: {error}"))?;
    target.set_len(total).map_err(|error| format!("sizing {output}: {error}"))?;
    target.write_all_at(&header, 0).map_err(|error| format!("writing the header: {error}"))?;

    // Each tensor, in its new place; its bytes' hash as read.
    let mut buffer = vec![0u8; PIECE];
    let mut hashes = vec![0u64; tensors.len()];
    let mut moved = 0;
    for (done, &index) in order.iter().enumerate() {
        let tensor = &tensors[index];
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut copied = 0u64;
        if let Some(permutation) = permuted(&tensor.name, &layers) {
            // Its experts' slices in the permutation's order, then the padding after them.
            let experts = permutation.len() as u64;
            let padding = tensor.bytes % experts;
            if tensor.outer != experts || padding >= alignment {
                return Err(format!("{} ({} experts outermost, {} bytes) does not split into {experts} slices", tensor.name, tensor.outer, tensor.bytes));
            }
            let slice = (tensor.bytes - padding) / experts;
            let mut piece = vec![0u8; slice as usize];
            for (slot, &expert) in permutation.iter().enumerate() {
                source.read_exact_at(&mut piece, data + tensor.offset + expert * slice).map_err(|error| format!("reading {}: {error}", tensor.name))?;
                target.write_all_at(&piece, data + placed[index] + slot as u64 * slice).map_err(|error| format!("writing {}: {error}", tensor.name))?;
                hash = fnv(hash, &piece);
            }
            copied = tensor.bytes - padding;
            moved += 1;
        }
        while copied < tensor.bytes {
            let count = (tensor.bytes - copied).min(PIECE as u64) as usize;
            source.read_exact_at(&mut buffer[..count], data + tensor.offset + copied).map_err(|error| format!("reading {}: {error}", tensor.name))?;
            target.write_all_at(&buffer[..count], data + placed[index] + copied).map_err(|error| format!("writing {}: {error}", tensor.name))?;
            hash = fnv(hash, &buffer[..count]);
            copied += count as u64;
        }
        hashes[index] = hash;
        if done % 100 == 99 {
            println!("ggufpack: {} of {} tensors copied, {:.0} s", done + 1, tensors.len(), began.elapsed().as_secs_f64());
        }
    }
    if !layers.is_empty() {
        println!("ggufpack: {moved} tensors' experts reordered over {} layers", layers.len());
    }
    target.sync_all().map_err(|error| format!("syncing {output}: {error}"))?;
    let copied_in = began.elapsed().as_secs_f64();

    // Read back: the header but its offsets, and each tensor.
    let mut written = vec![0u8; data as usize];
    target.read_exact_at(&mut written, 0).map_err(|error| format!("reading back the header: {error}"))?;
    if written != header {
        return Err("the header read back differs".into());
    }
    let mut mismatched = Vec::new();
    for (index, tensor) in tensors.iter_mut().enumerate() {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut read = 0u64;
        while read < tensor.bytes {
            let count = (tensor.bytes - read).min(PIECE as u64) as usize;
            target.read_exact_at(&mut buffer[..count], data + placed[index] + read).map_err(|error| format!("reading back {}: {error}", tensor.name))?;
            hash = fnv(hash, &buffer[..count]);
            read += count as u64;
        }
        if hash != hashes[index] {
            mismatched.push(tensor.name.clone());
        }
    }
    if !mismatched.is_empty() {
        return Err(format!("{} tensors read back differ: {}", mismatched.len(), mismatched.join(", ")));
    }
    let span = |name: &str| tensors.iter().position(|tensor| tensor.name == name).map(|index| placed[index]);
    if let (Some(gate), Some(down)) = (span("blk.0.ffn_gate_exps.weight"), span("blk.0.ffn_down_exps.weight")) {
        println!("ggufpack: layer 0's gate and down experts now {} MiB apart", down.abs_diff(gate) >> 20);
    }
    println!(
        "ggufpack: {output}: {} MiB, every tensor read back the same; copied in {copied_in:.0} s, checked in {:.0} s",
        total >> 20,
        began.elapsed().as_secs_f64() - copied_in
    );
    Ok(())
}

fn main() {
    let mut arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments.is_empty() {
        if let Ok(text) = std::fs::read_to_string(ARGUMENTS) {
            arguments = text.split_whitespace().map(str::to_owned).collect();
        }
    }
    let (input, output, order) = match arguments.as_slice() {
        [input, output] => (input, output, None),
        [input, output, order] => (input, output, Some(order.as_str())),
        _ => return println!("ggufpack: <input> <output> [expert order] (or in {ARGUMENTS})"),
    };
    match run(input, output, order) {
        Ok(()) => println!("ggufpack: done"),
        Err(error) => println!("ggufpack: failed: {error}"),
    }
}
