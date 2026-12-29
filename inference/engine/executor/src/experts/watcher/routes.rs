//! The key records' one reader: of every decode-form step, each streamed
//! layer's rows' selection key of every expert, as its route wrote its key
//! records (streaming_words.seismic's keys), which placement ranks every
//! expert by (`reuse::StepKeys`); and, where a load records its routes
//! (`ExpertBankPlan::recording`), a trace of them with each layer's choices
//! and every front row's verdict.

use super::core::{Layer, RoutingRecord};
use super::steps::{DecodeLaunch, Step, Steps};
use crate::experts::Words;
use crate::experts::interest::Judged;
use crate::experts::reuse::StepKeys;
use crate::planning::RegionWords;
use magnitude_kernels::constants::VERIFY_ROWS;
use std::sync::Mutex;

/// One decode-form step's routes (a decode step's, or a prompt chunk's of
/// at most `VERIFY_ROWS` rows).
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedStep {
    /// The step's sequence, which a front row's verdict names
    /// ([`RecordedRoutes::stood`]).
    pub sequence: u64,
    /// Each row's request and position, rows in order.
    pub rows: Vec<(u64, u64)>,
    /// Its rows' front bits (STEP_FRONT's: bit `r` where row `r` only runs
    /// ahead).
    pub front: u32,
    /// Per streamed layer, each row's `K` choices, rows in order.
    pub choices: Vec<Vec<u32>>,
    /// Per streamed layer, each row's selection key of every expert, `[rows,
    /// E]` row-major: the value its route ranked (a fused route's
    /// probability, a general route's score plus its bias), so a row's top
    /// `K` is its choices, ties to the higher expert.
    pub keys: Vec<Vec<f32>>,
}

/// What a recording load recorded since it was last taken
/// (`ExecutorDomain::take_routes`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecordedRoutes {
    /// `K`: a row's choices.
    pub selected: usize,
    /// Each decode-form step's routes, in completion order.
    pub steps: Vec<RoutedStep>,
    /// Each judged front row's verdict: the step that ran it, its batch row,
    /// and whether its guess stood.
    pub stood: Vec<(u64, usize, bool)>,
}

/// Every streamed layer's key records: the one reader of them.
pub(super) struct KeyRecords {
    /// Each streamed layer's key records and its experts.
    layers: Vec<(Words, usize)>,
    /// Each streamed layer's expert stack and whether a draft model's, for [`usage`].
    stacks: Vec<(usize, bool)>,
    words: RegionWords,
    selected: usize,
}

impl KeyRecords {
    /// The key records of `layers`, of records shaped by `words`, `selected`
    /// choices a row.
    pub(super) fn of(layers: &[Layer], words: RegionWords, selected: usize) -> Self {
        Self {
            layers: layers.iter().map(|layer| (layer.keys.clone(), layer.experts)).collect(),
            stacks: layers.iter().map(|layer| (layer.stack, layer.draft)).collect(),
            words,
            selected,
        }
    }

    /// Decode-form step `sequence`'s keys, of `launch`, which completes and
    /// so holds its records until it ends: each row's depth, the tokens it
    /// routes past its request's exact row (an exact row's 0, a front or
    /// verify row's its position past it; a row the step reads for of a
    /// prompt chunk, 0), whether its guessed rows are verify rows, each
    /// request's first exact row's position, and each layer's rows' keys,
    /// copied while it holds them.
    pub(super) fn read(&self, steps: &Steps, sequence: Step, launch: DecodeLaunch) -> StepKeys {
        let rows = launch.rows;
        let slot = (sequence % self.words.flight) as usize * VERIFY_ROWS as usize;
        let layers = steps
            .while_owned(sequence, |_| {
                std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
                self.layers
                    .iter()
                    .map(|(keys, experts)| {
                        let base = slot * experts;
                        keys.in_place()[base..base + rows * experts]
                            .iter()
                            .map(|word| f32::from_bits(word.load(std::sync::atomic::Ordering::Relaxed)))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            })
            .expect("a completing step owns its key records");
        let placed = launch.placed();
        let guessed = launch.guessed.mask();
        usage::observe(&self.stacks, &self.layers, &layers, rows, guessed, self.selected);
        let exact = |request| {
            placed
                .iter()
                .enumerate()
                .filter(move |&(row, &(of, _))| of == request && guessed >> row & 1 == 0)
                .map(|(_, &(_, position))| position)
        };
        let depths = placed
            .iter()
            .enumerate()
            .map(|(row, &(request, position))| match guessed >> row & 1 {
                0 => 0,
                _ => {
                    let exact = exact(request).max().unwrap_or_else(|| panic!("step {sequence}'s guessed row {row} runs beside no exact row of its request"));
                    position
                        .checked_sub(exact)
                        .and_then(|depth| u8::try_from(depth).ok())
                        .filter(|&depth| depth > 0)
                        .unwrap_or_else(|| panic!("step {sequence}'s guessed row {row} at {position} is not past its exact row at {exact}"))
                }
            })
            .collect();
        let mut positions = Vec::<(u64, u64)>::new();
        for &(request, _) in placed {
            if !positions.iter().any(|&(of, _)| of == request.0) {
                positions.push((request.0, exact(request).min().unwrap_or_else(|| panic!("step {sequence}'s request {request:?} runs no exact row"))));
            }
        }
        StepKeys {
            choices: self.selected,
            depths,
            verifies: launch.verifies(),
            positions: positions.into(),
            layers,
            layer_owned: None,
        }
    }
}

/// The trace of a load recording its routes.
pub(super) struct RouteRecorder {
    /// Each streamed layer's routing records.
    routing: Vec<Words>,
    /// Whether each streamed layer belongs to a separate draft model.
    draft: Vec<bool>,
    words: RegionWords,
    recorded: Mutex<RecordedRoutes>,
}

impl RouteRecorder {
    /// The recorder of `layers`, of records shaped by `words` and `selected`
    /// choices a row.
    pub(super) fn of(layers: &[Layer], words: RegionWords, selected: usize) -> Self {
        Self {
            routing: layers.iter().map(|layer| layer.routing.clone()).collect(),
            draft: layers.iter().map(|layer| layer.draft).collect(),
            words,
            recorded: Mutex::new(RecordedRoutes { selected, ..RecordedRoutes::default() }),
        }
    }

    /// Record decode-form step `sequence` of `launch`, its keys `keys`
    /// ([`KeyRecords::read`]), which completes and so holds its records
    /// until it ends: each target layer's routing record, copied while it holds
    /// them (a whole layer's route writes its routing record too, as every
    /// route writes its keys).
    pub(super) fn record(&self, steps: &Steps, sequence: Step, launch: DecodeLaunch, keys: &StepKeys) {
        let rows = launch.rows;
        let copied = steps
            .while_owned(sequence, |owned| {
                self.routing
                    .iter()
                    .enumerate()
                    .map(|(layer, routing)| (!self.draft[layer]).then(|| RoutingRecord::copy(owned, routing, self.words)))
                    .collect::<Vec<_>>()
            })
            .expect("a completing step owns its routing records");
        let mut recorded = self.recorded.lock().expect("the recorded routes");
        let selected = recorded.selected;
        let choices = copied
            .into_iter()
            .enumerate()
            .map(|(layer, record)| {
                let Some(record) = record else {
                    return Vec::new();
                };
                let record = RoutingRecord::read(record, self.words, layer);
                assert!(record.count() >= rows * selected, "step {sequence}'s routing record at layer {layer} holds {} of its {rows} rows' choices", record.count());
                record
                    .choices()
                    .take(rows * selected)
                    .map(|(expert, _)| u32::try_from(expert).unwrap_or_else(|_| panic!("step {sequence} chose expert {expert} at layer {layer}")))
                    .collect()
            })
            .collect();
        let rows = launch.placed().iter().map(|&(request, position)| (request.0, position)).collect();
        recorded.steps.push(RoutedStep { sequence, rows, front: launch.front(), choices, keys: keys.layers.clone() });
    }

    /// The verdicts of judged front rows.
    pub(super) fn judged(&self, judged: &[Judged]) {
        let mut recorded = self.recorded.lock().expect("the recorded routes");
        recorded.stood.extend(judged.iter().filter_map(|judged| judged.stood.map(|stood| (judged.step, judged.row, stood))));
    }

    /// What was recorded since it was last taken.
    pub(super) fn take(&self) -> RecordedRoutes {
        let mut recorded = self.recorded.lock().expect("the recorded routes");
        let selected = recorded.selected;
        std::mem::replace(&mut *recorded, RecordedRoutes { selected, ..RecordedRoutes::default() })
    }
}

/// How each streamed layer's experts are used, a diagnostic: over every exact row of every
/// decode-form step, how often each expert is among a row's choices and how often each two are
/// together, written whole to the file `MAGNITUDE_ROUTE_STATS` names every [`usage::EVERY`] steps
/// (to a sibling first, then renamed), when it names one. Laying a model's experts out by their
/// use takes it (`inference/ps5/ggufpack`'s permutation). The file, little-endian: `RSTA`, its
/// version (1), the layers, a row's choices, the steps and the rows counted; then each layer's
/// expert stack, whether a draft model's (0 or 1) and experts `E`, its `E` counts and its
/// `E * E` pair counts (row-major, symmetric), each a `u32`.
mod usage {
    use crate::experts::Words;
    use std::sync::{Mutex, OnceLock};

    /// The steps between writes of the file.
    pub(super) const EVERY: u64 = 256;

    struct Layer {
        stack: usize,
        draft: bool,
        experts: usize,
        chosen: Vec<u32>,
        pairs: Vec<u32>,
    }

    struct Usage {
        path: String,
        selected: usize,
        steps: u64,
        rows: u64,
        layers: Vec<Layer>,
    }

    fn path() -> Option<&'static str> {
        static PATH: OnceLock<Option<String>> = OnceLock::new();
        PATH.get_or_init(|| std::env::var("MAGNITUDE_ROUTE_STATS").ok().filter(|path| !path.is_empty())).as_deref()
    }

    /// A step's `keys` (each streamed layer's `[rows, E]` selection keys), its exact rows those
    /// `guessed` has no bit of.
    pub(super) fn observe(stacks: &[(usize, bool)], layers: &[(Words, usize)], keys: &[Vec<f32>], rows: usize, guessed: u32, selected: usize) {
        let Some(path) = path() else {
            return;
        };
        let mut guard = USAGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let usage = guard.get_or_insert_with(|| Usage {
            path: path.to_owned(),
            selected,
            steps: 0,
            rows: 0,
            layers: stacks
                .iter()
                .zip(layers)
                .map(|(&(stack, draft), &(_, experts))| Layer { stack, draft, experts, chosen: vec![0; experts], pairs: vec![0; experts * experts] })
                .collect(),
        });
        let exact = (0..rows).filter(|row| guessed >> row & 1 == 0).collect::<Vec<_>>();
        for (layer, keys) in usage.layers.iter_mut().zip(keys) {
            let experts = layer.experts;
            for &row in &exact {
                let Some(row_keys) = keys.get(row * experts..(row + 1) * experts) else {
                    continue;
                };
                // A row's choices: its `selected` largest keys, ties to the higher expert.
                let mut order = (0..experts).collect::<Vec<_>>();
                order.sort_unstable_by(|&a, &b| row_keys[b].total_cmp(&row_keys[a]).then(b.cmp(&a)));
                let chosen = &order[..selected.min(experts)];
                for (index, &expert) in chosen.iter().enumerate() {
                    layer.chosen[expert] += 1;
                    for &other in &chosen[index + 1..] {
                        layer.pairs[expert * experts + other] += 1;
                        layer.pairs[other * experts + expert] += 1;
                    }
                }
            }
        }
        usage.steps += 1;
        usage.rows += exact.len() as u64;
        if usage.steps % EVERY == 0 {
            usage.write();
        }
    }

    static USAGE: Mutex<Option<Usage>> = Mutex::new(None);

    impl Usage {
        /// The record, streamed to a sibling through a small buffer and renamed over the file:
        /// it is some megabytes, more than a title can always find in one piece.
        fn write(&self) {
            use std::io::Write;
            let partial = format!("{}.partial", self.path);
            let streamed = |file: std::fs::File| -> std::io::Result<()> {
                let mut out = std::io::BufWriter::with_capacity(64 << 10, file);
                out.write_all(b"RSTA")?;
                for value in [1u32, self.layers.len() as u32, self.selected as u32] {
                    out.write_all(&value.to_le_bytes())?;
                }
                out.write_all(&self.steps.to_le_bytes())?;
                out.write_all(&self.rows.to_le_bytes())?;
                for layer in &self.layers {
                    for value in [layer.stack as u32, u32::from(layer.draft), layer.experts as u32] {
                        out.write_all(&value.to_le_bytes())?;
                    }
                    for &count in layer.chosen.iter().chain(&layer.pairs) {
                        out.write_all(&count.to_le_bytes())?;
                    }
                }
                out.flush()
            };
            let written = std::fs::File::create(&partial).and_then(streamed).and_then(|()| std::fs::rename(&partial, &self.path));
            if let Err(error) = written {
                tracing::warn!(path = %self.path, %error, "expert usage could not be written");
            }
        }
    }
}
