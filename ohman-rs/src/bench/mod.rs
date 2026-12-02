// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs (item 8a): the benchmark engine. Split over several files because of the chunk size:
//   model.rs   FrameRow, PresentMonCsv, FrameStats (the numbers)                 DONE
//   store.rs   BenchSample, BenchRun, RunStore (the .run files, CSV export)      DONE
//   capture.rs PresentMon fetch/verify, Etw stop, kill-on-exit job, frame sources, SimSource      DONE
//   games.rs   deny list, game names, foreground window, monitor, Machine info, Cues             DONE
//   build.rs   what a run is made into: Build, Alternates, PerSample, Cap, Summarise              DONE
//   run.rs     the Bench state machine (Waiting/Warming/Countdown/Measuring/Finishing), BenchView DONE
//
// The UI half (BenchUi.cs) is ui.rs, item 8b.

pub mod build;
pub mod capture;
pub mod games;
pub mod model;
pub mod run;
pub mod store;

pub use capture::{FrameSource, PresentMon, PresentMonSource, SimSource, Sink};
pub use games::{Cues, Games, Machine, MachineInfo};
pub use model::{FrameRow, FrameStats, MODES, PresentMonCsv};
pub use run::{Bench, BenchPhase, BenchView, MEASURE_NAMES, MEASURE_SECS, WARM_NAMES};
pub use store::{BenchRun, BenchSample, RunStore};
