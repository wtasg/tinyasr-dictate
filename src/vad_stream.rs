use std::collections::{BTreeMap, VecDeque};

/// Splits continuous 16 kHz mono audio into speech utterances using VAD flags,
/// keeping a configurable pre-roll buffer so initial consonants aren't clipped.
pub struct UtteranceChunker {
    preroll_max: usize,
    silence_limit: usize,
    max_utterance: usize,
    preroll: VecDeque<f32>,
    current: Vec<f32>,
    in_speech: bool,
    silence_samples: usize,
    next_seq: u64,
}

impl UtteranceChunker {
    pub fn new(sample_rate: u32, preroll_ms: u32, silence_ms: u32, max_utterance_secs: u32) -> Self {
        let sr = sample_rate as usize;
        Self {
            preroll_max: (sr * preroll_ms as usize) / 1000,
            silence_limit: (sr * silence_ms as usize) / 1000,
            max_utterance: sr * max_utterance_secs.max(1) as usize,
            preroll: VecDeque::new(),
            current: Vec::new(),
            in_speech: false,
            silence_samples: 0,
            next_seq: 0,
        }
    }

    /// Feed a frame of audio samples and its VAD speech flag.
    /// Returns `Some((seq, utterance_pcm))` when a pause or max-length cap closes an utterance.
    pub fn push(&mut self, samples: &[f32], is_speech: bool) -> Option<(u64, Vec<f32>)> {
        if samples.is_empty() {
            return None;
        }
        if !self.in_speech {
            if is_speech {
                self.in_speech = true;
                self.silence_samples = 0;
                self.current.extend(self.preroll.drain(..));
                self.current.extend_from_slice(samples);
            } else if self.preroll_max > 0 {
                self.preroll.extend(samples.iter().copied());
                let overflow = self.preroll.len().saturating_sub(self.preroll_max);
                if overflow > 0 {
                    self.preroll.drain(..overflow);
                }
            }
            return None;
        }

        self.current.extend_from_slice(samples);
        if is_speech {
            self.silence_samples = 0;
        } else {
            self.silence_samples += samples.len();
        }

        if self.silence_samples >= self.silence_limit || self.current.len() >= self.max_utterance {
            return self.take_current();
        }
        None
    }

    /// Flush any in-progress speech utterance (e.g. when recording stops).
    pub fn flush(&mut self) -> Option<(u64, Vec<f32>)> {
        if self.in_speech && !self.current.is_empty() {
            self.take_current()
        } else {
            None
        }
    }

    fn take_current(&mut self) -> Option<(u64, Vec<f32>)> {
        self.in_speech = false;
        self.silence_samples = 0;
        self.preroll.clear();
        if self.current.is_empty() {
            return None;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        Some((seq, std::mem::take(&mut self.current)))
    }
}

/// Re-orders asynchronous upload results so utterances are injected strictly in sequence order.
pub struct OrderedResults<T> {
    next_expected: u64,
    pending: BTreeMap<u64, T>,
}

impl<T> OrderedResults<T> {
    pub fn new() -> Self {
        Self {
            next_expected: 0,
            pending: BTreeMap::new(),
        }
    }

    /// Insert a completed result and drain all contiguous ready items starting at `next_expected`.
    pub fn insert(&mut self, seq: u64, item: T) -> Vec<T> {
        if seq < self.next_expected {
            return Vec::new();
        }
        self.pending.insert(seq, item);
        let mut ready = Vec::new();
        while let Some(next) = self.pending.remove(&self.next_expected) {
            ready.push(next);
            self.next_expected += 1;
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunker_preserves_preroll_flushes_on_silence_and_respects_max() {
        // 16 kHz: preroll=100ms (1600), silence=200ms (3200), max=1s (16000)
        let mut chunker = UtteranceChunker::new(16_000, 100, 200, 1);

        // Pre-speech silence (buffered in preroll)
        assert!(chunker.push(&vec![0.1; 1000], false).is_none());
        assert!(chunker.push(&vec![0.2; 1000], false).is_none());

        // Speech starts -> preroll (last 1600 samples) + speech
        assert!(chunker.push(&vec![0.5; 2000], true).is_none());

        // Trailing silence hits 3200 -> closes utterance 0
        let (seq, pcm) = chunker.push(&vec![0.0; 3200], false).expect("utterance 0");
        assert_eq!(seq, 0);
        assert_eq!(pcm.len(), 1600 + 2000 + 3200);

        // Max utterance cap forces split
        assert!(chunker.push(&vec![0.4; 8000], true).is_none());
        let (seq1, pcm1) = chunker.push(&vec![0.4; 8000], true).expect("utterance 1");
        assert_eq!(seq1, 1);
        assert_eq!(pcm1.len(), 16_000);

        // Flush partial utterance at stop
        assert!(chunker.push(&vec![0.3; 1000], true).is_none());
        let (seq2, pcm2) = chunker.flush().expect("utterance 2");
        assert_eq!(seq2, 2);
        assert_eq!(pcm2.len(), 1000);
        assert!(chunker.flush().is_none());
    }

    #[test]
    fn ordered_results_resequences_out_of_order_uploads() {
        let mut ordered = OrderedResults::new();
        assert!(ordered.insert(2, "third").is_empty());
        assert!(ordered.insert(1, "second").is_empty());
        assert_eq!(ordered.insert(0, "first"), vec!["first", "second", "third"]);
        assert_eq!(ordered.insert(3, "fourth"), vec!["fourth"]);
    }

    #[test]
    fn ordered_results_advances_past_failed_slot() {
        let mut ordered = OrderedResults::new();
        assert!(ordered.insert(1, "second").is_empty());
        // Slot 0 failed; inserting empty string unblocks slot 1.
        assert_eq!(ordered.insert(0, ""), vec!["", "second"]);
    }
}
