//! Lossless, in-memory snapshots of large inactive conversations.
use super::ChatLine;
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use std::sync::{atomic::{AtomicUsize, Ordering}, mpsc, Arc};

enum Snapshot {
    Packed { bytes: Vec<u8>, images: Vec<(usize, Vec<Arc<gpui::Image>>)> },
    Original(Vec<ChatLine>),
}

pub(crate) struct HistorySnapshot {
    payload: mpsc::Receiver<Snapshot>,
    #[allow(dead_code)]
    retained_bytes: Arc<AtomicUsize>,
}

impl HistorySnapshot {
    pub fn pack(mut lines: Vec<ChatLine>, original_bytes: usize) -> Self {
        let (tx, payload) = mpsc::sync_channel(1);
        let retained_bytes = Arc::new(AtomicUsize::new(0));
        let occupied = retained_bytes.clone();
        std::thread::spawn(move || {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
            let encoded = serde_json::to_writer(&mut encoder, &lines).ok().and_then(|_| encoder.finish().ok());
            let snapshot = if let Some(mut bytes) = encoded.filter(|bytes| bytes.len() < original_bytes) {
                bytes.shrink_to_fit();
                let images: Vec<_> = lines.iter_mut().enumerate().filter(|(_, line)| !line.inline_images.is_empty())
                    .map(|(index, line)| (index, std::mem::take(&mut line.inline_images))).collect();
                let image_bytes = images.iter().flat_map(|(_, images)| images).map(|image| image.bytes.capacity()).sum::<usize>();
                drop(lines);
                occupied.store(bytes.capacity() + image_bytes, Ordering::Release);
                Snapshot::Packed { bytes, images }
            } else {
                occupied.store(original_bytes, Ordering::Release);
                Snapshot::Original(lines)
            };
            let _ = tx.send(snapshot);
        });
        Self { payload, retained_bytes }
    }

    pub fn unpack(self) -> Option<Vec<ChatLine>> {
        match self.payload.recv().ok()? {
            Snapshot::Original(lines) => Some(lines),
            Snapshot::Packed { bytes, images } => {
                let mut lines: Vec<ChatLine> = serde_json::from_reader(DeflateDecoder::new(bytes.as_slice())).ok()?;
                for (index, images) in images { lines.get_mut(index)?.inline_images = images; }
                Some(lines)
            }
        }
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> usize { self.retained_bytes.load(Ordering::Acquire) }
}
