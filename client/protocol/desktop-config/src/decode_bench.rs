//! One local run. Only allowlisted fields reach the clipboard, never driver errors.
use nightjar_policy::decode_bench::{ResultStats, Settings, Verdict, recommend};
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum Failure {
    Hdr,
    Invalid,
    Memory,
    Generation,
    Decoder,
    Stall,
}
#[derive(Debug, Clone, Serialize)]
pub struct ResultRow {
    pub codec: &'static str,
    pub decoder: Option<String>,
    pub hardware: Option<bool>,
    pub actual_kbps: Option<u32>,
    pub generator_version: Option<u32>,
    pub verdict: Verdict,
    pub stats: Option<ResultStats>,
    pub failure: Option<Failure>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Generate,
    Settle,
    Paced,
    Maximum,
    Stopping,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub settings: Option<Settings>,
    pub results: Vec<ResultRow>,
    pub recommended: Option<&'static str>,
    #[serde(skip)]
    pub progress: Option<(&'static str, Stage, u32)>,
    pub complete: bool,
}
impl Report {
    pub fn finish(&mut self) {
        self.complete = true;
        self.progress = None;
        if let Some(settings) = self.settings {
            let stats = self
                .results
                .iter()
                .map(|r| r.stats.zip(r.actual_kbps))
                .collect::<Vec<_>>();
            self.recommended = recommend(settings, &stats).map(|i| self.results[i].codec);
        }
    }
    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("finite benchmark results")
    }
}
