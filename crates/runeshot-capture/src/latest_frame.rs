use std::collections::VecDeque;
use std::fmt::{self, Debug, Formatter};
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A point-in-time view of the bounded channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChannelStats {
    pub capacity: usize,
    pub queued: usize,
    pub high_watermark: usize,
    pub sent: u64,
    pub received: u64,
    /// Frames discarded by overflow, newest-frame coalescing, or cancellation.
    pub dropped: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SendOutcome {
    /// The number of stale frames evicted to accept this frame.
    pub dropped_stale: usize,
}

#[derive(Debug)]
pub enum SendError<T> {
    Cancelled(T),
    Disconnected(T),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiveError {
    Empty,
    Cancelled,
    Disconnected,
}

struct State<T> {
    queue: VecDeque<T>,
    capacity: usize,
    high_watermark: usize,
    sent: u64,
    received: u64,
    dropped: u64,
    cancelled: bool,
    sender_count: usize,
    receiver_alive: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

/// Non-blocking producer for a bounded, stale-frame-dropping channel.
pub struct LatestFrameSender<T> {
    shared: Arc<Shared<T>>,
}

/// Single consumer that always coalesces queued work to the newest frame.
pub struct LatestFrameReceiver<T> {
    shared: Arc<Shared<T>>,
}

/// Creates a channel whose memory use is bounded by `capacity` frames.
pub fn latest_frame_channel<T>(
    capacity: NonZeroUsize,
) -> (LatestFrameSender<T>, LatestFrameReceiver<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: VecDeque::with_capacity(capacity.get()),
            capacity: capacity.get(),
            high_watermark: 0,
            sent: 0,
            received: 0,
            dropped: 0,
            cancelled: false,
            sender_count: 1,
            receiver_alive: true,
        }),
        changed: Condvar::new(),
    });

    (
        LatestFrameSender {
            shared: Arc::clone(&shared),
        },
        LatestFrameReceiver { shared },
    )
}

impl<T> LatestFrameSender<T> {
    pub fn send_latest(&self, frame: T) -> Result<SendOutcome, SendError<T>> {
        let mut state = lock(&self.shared.state);
        if state.cancelled {
            return Err(SendError::Cancelled(frame));
        }
        if !state.receiver_alive {
            return Err(SendError::Disconnected(frame));
        }

        let dropped_stale = usize::from(state.queue.len() == state.capacity);
        if dropped_stale != 0 {
            let _ = state.queue.pop_front();
            state.dropped = state.dropped.saturating_add(1);
        }
        state.queue.push_back(frame);
        state.sent = state.sent.saturating_add(1);
        state.high_watermark = state.high_watermark.max(state.queue.len());
        drop(state);
        self.shared.changed.notify_one();

        Ok(SendOutcome { dropped_stale })
    }

    /// Cancels the channel, promptly releasing queued frame payloads and
    /// waking a blocked receiver.
    pub fn cancel(&self) {
        cancel(&self.shared);
    }

    pub fn stats(&self) -> ChannelStats {
        stats(&self.shared)
    }
}

impl<T> Clone for LatestFrameSender<T> {
    fn clone(&self) -> Self {
        let mut state = lock(&self.shared.state);
        state.sender_count = state.sender_count.saturating_add(1);
        drop(state);
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Drop for LatestFrameSender<T> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        state.sender_count = state.sender_count.saturating_sub(1);
        let disconnected = state.sender_count == 0;
        drop(state);
        if disconnected {
            self.shared.changed.notify_all();
        }
    }
}

impl<T> LatestFrameReceiver<T> {
    /// Waits until a frame arrives, then returns only the newest queued frame.
    pub fn recv_latest(&self) -> Result<T, ReceiveError> {
        let mut state = lock(&self.shared.state);
        loop {
            if state.cancelled {
                return Err(ReceiveError::Cancelled);
            }
            if !state.queue.is_empty() {
                return Ok(take_latest(&mut state));
            }
            if state.sender_count == 0 {
                return Err(ReceiveError::Disconnected);
            }
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    pub fn try_recv_latest(&self) -> Result<T, ReceiveError> {
        let mut state = lock(&self.shared.state);
        if state.cancelled {
            return Err(ReceiveError::Cancelled);
        }
        if !state.queue.is_empty() {
            return Ok(take_latest(&mut state));
        }
        if state.sender_count == 0 {
            Err(ReceiveError::Disconnected)
        } else {
            Err(ReceiveError::Empty)
        }
    }

    pub fn cancel(&self) {
        cancel(&self.shared);
    }

    pub fn stats(&self) -> ChannelStats {
        stats(&self.shared)
    }
}

impl<T> Drop for LatestFrameReceiver<T> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        state.receiver_alive = false;
        state.dropped = state.dropped.saturating_add(state.queue.len() as u64);
        state.queue.clear();
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl<T> Debug for LatestFrameSender<T> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LatestFrameSender")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl<T> Debug for LatestFrameReceiver<T> {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LatestFrameReceiver")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn cancel<T>(shared: &Shared<T>) {
    let mut state = lock(&shared.state);
    if !state.cancelled {
        state.cancelled = true;
        state.dropped = state.dropped.saturating_add(state.queue.len() as u64);
        state.queue.clear();
    }
    drop(state);
    shared.changed.notify_all();
}

fn stats<T>(shared: &Shared<T>) -> ChannelStats {
    let state = lock(&shared.state);
    ChannelStats {
        capacity: state.capacity,
        queued: state.queue.len(),
        high_watermark: state.high_watermark,
        sent: state.sent,
        received: state.received,
        dropped: state.dropped,
    }
}

fn take_latest<T>(state: &mut State<T>) -> T {
    let coalesced_count = state.queue.len().saturating_sub(1);
    let latest = state
        .queue
        .pop_back()
        .expect("a non-empty queue always has a newest frame");
    state.queue.clear();
    state.received = state.received.saturating_add(1);
    state.dropped = state.dropped.saturating_add(coalesced_count as u64);
    latest
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::thread;

    use super::{ReceiveError, latest_frame_channel};

    #[test]
    fn drops_stale_frames_and_returns_the_newest() {
        let (sender, receiver) = latest_frame_channel(NonZeroUsize::new(2).unwrap());

        assert_eq!(sender.send_latest(1).unwrap().dropped_stale, 0);
        assert_eq!(sender.send_latest(2).unwrap().dropped_stale, 0);
        assert_eq!(sender.send_latest(3).unwrap().dropped_stale, 1);
        assert_eq!(receiver.recv_latest(), Ok(3));

        let stats = receiver.stats();
        assert_eq!(stats.sent, 3);
        assert_eq!(stats.received, 1);
        assert_eq!(stats.dropped, 2);
        assert_eq!(stats.queued, 0);
    }

    #[test]
    fn cancellation_wakes_a_blocked_receiver() {
        let (sender, receiver) = latest_frame_channel::<u8>(NonZeroUsize::new(1).unwrap());
        let waiter = thread::spawn(move || receiver.recv_latest());

        sender.cancel();

        assert_eq!(waiter.join().unwrap(), Err(ReceiveError::Cancelled));
    }

    #[test]
    fn queue_never_grows_past_its_capacity() {
        let (sender, receiver) = latest_frame_channel(NonZeroUsize::new(3).unwrap());

        for frame in 0..10_000 {
            sender.send_latest(frame).unwrap();
            assert!(sender.stats().queued <= 3);
        }

        assert_eq!(receiver.recv_latest(), Ok(9_999));
        let stats = receiver.stats();
        assert_eq!(stats.capacity, 3);
        assert_eq!(stats.high_watermark, 3);
        assert_eq!(stats.queued, 0);
        assert_eq!(stats.sent, 10_000);
        assert_eq!(stats.dropped, 9_999);
    }

    #[test]
    fn disconnect_is_reported_after_the_last_sender_drops() {
        let (sender, receiver) = latest_frame_channel::<u8>(NonZeroUsize::new(1).unwrap());
        drop(sender);
        assert_eq!(receiver.recv_latest(), Err(ReceiveError::Disconnected));
    }
}
