use std::collections::VecDeque;
use std::time::Instant;

#[cfg(not(windows))]
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

const HEAD_CAP: usize = 64 * 1024;
const TAIL_CAP: usize = 64 * 1024;

pub(crate) type OutputSender = mpsc::UnboundedSender<(String, String)>;

#[derive(Default)]
pub(crate) struct DualRingOutput {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total_bytes: usize,
}

impl DualRingOutput {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        if self.head.len() < HEAD_CAP {
            let take = (HEAD_CAP - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            for &b in &chunk[take..] {
                if self.tail.len() == TAIL_CAP {
                    self.tail.pop_front();
                }
                self.tail.push_back(b);
            }
        } else {
            for &b in chunk {
                if self.tail.len() == TAIL_CAP {
                    self.tail.pop_front();
                }
                self.tail.push_back(b);
            }
        }
    }

    fn render_stripped(&self) -> String {
        let mut combined = Vec::with_capacity(self.head.len() + self.tail.len() + 64);
        combined.extend_from_slice(&self.head);
        if self.total_bytes > HEAD_CAP + TAIL_CAP {
            let omitted = self.total_bytes - (HEAD_CAP + TAIL_CAP);
            let marker = format!("\n... [truncated {omitted} bytes] ...\n");
            combined.extend_from_slice(marker.as_bytes());
        }
        let (t1, t2) = self.tail.as_slices();
        combined.extend_from_slice(t1);
        combined.extend_from_slice(t2);
        let clean = strip_ansi_escapes::strip(&combined);
        String::from_utf8_lossy(&clean).to_string()
    }
}

/// Shared output limits and renderer batching for both sandbox backends.
pub(crate) struct OutputCapture {
    stream: &'static str,
    sender: Option<OutputSender>,
    ring: DualRingOutput,
    pending_ui: String,
    last_flush: Instant,
}

impl OutputCapture {
    pub(crate) fn new(stream: &'static str, sender: Option<OutputSender>) -> Self {
        Self {
            stream,
            sender,
            ring: DualRingOutput::default(),
            pending_ui: String::new(),
            last_flush: Instant::now(),
        }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.ring.push(bytes);
        if self.sender.is_some() {
            self.pending_ui.push_str(&String::from_utf8_lossy(bytes));
            if self.pending_ui.len() >= 1024 || self.last_flush.elapsed().as_millis() >= 50 {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        if let Some(sender) = &self.sender
            && !self.pending_ui.is_empty()
        {
            let _ = sender.send((self.stream.to_owned(), std::mem::take(&mut self.pending_ui)));
            self.last_flush = Instant::now();
        }
    }

    pub(crate) fn finish(mut self) -> DualRingOutput {
        self.flush();
        self.ring
    }
}

#[cfg(not(windows))]
pub(crate) async fn read_stream_bounded<R: AsyncRead + Unpin>(
    reader: Option<R>,
    stream: &'static str,
    sender: Option<OutputSender>,
) -> DualRingOutput {
    let mut capture = OutputCapture::new(stream, sender);
    if let Some(mut reader) = reader {
        let mut buffer = [0; 4096];
        while let Ok(count) = reader.read(&mut buffer).await {
            if count == 0 {
                break;
            }
            capture.push(&buffer[..count]);
        }
    }
    capture.finish()
}

pub(crate) fn format_dual_output(
    exit_code: i32,
    timed_out: bool,
    cancelled: bool,
    stdout: &DualRingOutput,
    stderr: &DualRingOutput,
) -> String {
    let mut out = format!("exit_code={exit_code}");
    if timed_out {
        out.push_str(" (TIMED OUT)");
    }
    if cancelled {
        out.push_str(" (CANCELLED)");
    }
    let s_out = stdout.render_stripped();
    let s_err = stderr.render_stripped();
    if !s_out.trim().is_empty() {
        out.push_str("\n--- stdout ---\n");
        out.push_str(s_out.trim_end());
    }
    if !s_err.trim().is_empty() {
        out.push_str("\n--- stderr ---\n");
        out.push_str(s_err.trim_end());
    }
    out
}
