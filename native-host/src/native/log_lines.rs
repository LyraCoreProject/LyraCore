//! The log for a thread that must not wait for it, because a log that nobody reads blocks for ever.

use std::cell::Cell;
use std::io::{Result, Write};
use std::sync::Arc;
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};
use tracing_subscriber::fmt::{MakeWriter, writer::EitherWriter};

const LINES: usize = 1_024;

/// The lines in all queues that are not in the log yet.
static WAITING: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static QUEUED: Cell<bool> = const { Cell::new(false) };
}

/// Do the next lines of this thread go through the queue? The others go straight to the log.
pub fn queue(queued: bool) {
    QUEUED.set(queued);
}

/// Gives the queued lines a moment to reach the log, because the process ends now.
pub fn finish() {
    let end = Instant::now() + Duration::from_millis(200);
    while WAITING.load(Acquire) > 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub struct Queued<W> {
    log: Arc<W>,
    queue: Queue,
}

pub struct Queue {
    lines: SyncSender<Vec<u8>>,
    lost: Arc<AtomicU64>,
}

impl<W: for<'a> MakeWriter<'a> + Send + Sync + 'static> Queued<W> {
    pub fn new(log: W) -> Self {
        let log = Arc::new(log);
        let lost = Arc::new(AtomicU64::new(0));
        let (lines, queued) = sync_channel::<Vec<u8>>(LINES);
        let (writes, counted) = (log.clone(), lost.clone());
        std::thread::Builder::new()
            .name("log-queue".into())
            .spawn(move || {
                for mut line in queued {
                    let lost = counted.swap(0, Relaxed);
                    if lost > 0 {
                        let note =
                            format!("{lost} log lines are lost: nobody read the log in time\n");
                        line.extend(note.bytes());
                    }
                    let _ = W::make_writer(&writes).write_all(&line);
                    WAITING.fetch_sub(1, Release);
                }
            })
            .expect("cannot start the thread of the log queue");
        Self {
            log,
            queue: Queue { lines, lost },
        }
    }
}

impl<'a, W: MakeWriter<'a>> MakeWriter<'a> for Queued<W> {
    type Writer = EitherWriter<&'a Queue, W::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        if QUEUED.get() {
            EitherWriter::A(&self.queue)
        } else {
            EitherWriter::B(W::make_writer(&self.log))
        }
    }
}

impl Write for &Queue {
    /// Takes the whole line or loses it, and never waits.
    fn write(&mut self, line: &[u8]) -> Result<usize> {
        WAITING.fetch_add(1, Relaxed);
        if self.lines.try_send(line.to_vec()).is_err() {
            WAITING.fetch_sub(1, Relaxed);
            self.lost.fetch_add(1, Relaxed);
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like a full pipe: a write lasts until somebody reads it.
    struct Pipe(SyncSender<String>);

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            self.0
                .send(String::from_utf8(bytes.to_vec()).unwrap())
                .unwrap();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_log_that_nobody_reads_costs_lines_but_no_time() {
        let (pipe, reader) = sync_channel(0);
        let log = Queued::new(move || Pipe(pipe.clone()));
        queue(true);
        for line in 0..LINES * 2 {
            let line = format!("{line}\n");
            log.make_writer().write_all(line.as_bytes()).unwrap();
        }
        queue(false);
        let mut read = Vec::new();
        let mut lost = 0;
        while read.len() + lost < LINES * 2 {
            for line in reader.recv().unwrap().lines() {
                match line.split_once(' ') {
                    Some((count, _)) => lost += count.parse::<usize>().unwrap(),
                    None => read.push(line.parse::<usize>().unwrap()),
                }
            }
        }
        // The thread of the queue can hold one more line.
        assert!((LINES..=LINES + 1).contains(&read.len()), "{}", read.len());
        assert!(read.is_sorted());
    }
}
