use std::collections::VecDeque;

/// Work submitted while an agent run is active or between two runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueuedTurn<T = String> {
    /// Highest-priority input that should steer the current conversation.
    Steering(T),
    /// Input that should run after the current turn ends.
    FollowUp(T),
}

impl<T> QueuedTurn<T> {
    #[must_use]
    pub fn into_input(self) -> T {
        match self {
            Self::Steering(input) | Self::FollowUp(input) => input,
        }
    }
}

/// String-input queue retained for existing Agent Loop callers.
pub type RunQueue = TurnQueue<String>;

/// Host-independent queue, optionally carrying host correlation metadata.
///
/// No scheduler thread is created: the host owns the active `RunContext` and
/// consumes one item at a turn boundary, or explicitly polls steering at a
/// Runtime iteration boundary. Steering is FIFO before follow-ups.
#[derive(Debug)]
pub struct TurnQueue<T> {
    steering: VecDeque<T>,
    follow_up: VecDeque<T>,
    interrupted: bool,
}

impl<T> Default for TurnQueue<T> {
    fn default() -> Self {
        Self {
            steering: VecDeque::new(),
            follow_up: VecDeque::new(),
            interrupted: false,
        }
    }
}

impl<T> TurnQueue<T> {
    pub fn enqueue_steering(&mut self, input: impl Into<T>) {
        self.steering.push_back(input.into());
    }
    pub fn enqueue_follow_up(&mut self, input: impl Into<T>) {
        self.follow_up.push_back(input.into());
    }
    pub fn interrupt(&mut self) {
        self.interrupted = true;
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.steering.len() + self.follow_up.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steering.is_empty() && self.follow_up.is_empty()
    }
    #[must_use]
    pub fn is_interrupted(&self) -> bool {
        self.interrupted
    }

    /// Discards pending work, returning its metadata so hosts can resolve all
    /// accepted requests. Does not reset the interrupt marker.
    pub fn discard_pending(&mut self) -> Vec<QueuedTurn<T>> {
        self.steering
            .drain(..)
            .map(QueuedTurn::Steering)
            .chain(self.follow_up.drain(..).map(QueuedTurn::FollowUp))
            .collect()
    }

    /// Takes one steering input without consuming follow-ups. An interrupted
    /// queue returns `None` without clearing work or resetting the marker, so
    /// hosts can still resolve every discarded request using its metadata.
    pub fn drain_steering(&mut self) -> Option<T> {
        if self.interrupted {
            return None;
        }
        self.steering.pop_front()
    }

    /// Takes one steering item before follow-ups. Interrupt clears pending work
    /// and is returned to the host as an empty drain result.
    pub fn drain_next(&mut self) -> Option<QueuedTurn<T>> {
        if self.interrupted {
            self.steering.clear();
            self.follow_up.clear();
            self.interrupted = false;
            return None;
        }
        self.steering
            .pop_front()
            .map(QueuedTurn::Steering)
            .or_else(|| self.follow_up.pop_front().map(QueuedTurn::FollowUp))
    }
}

#[cfg(test)]
mod tests {
    use super::{QueuedTurn, RunQueue, TurnQueue};

    #[test]
    fn steering_poll_never_consumes_follow_ups() {
        let mut queue = TurnQueue::<u32>::default();
        queue.enqueue_follow_up(10_u32);
        assert_eq!(queue.drain_steering(), None);
        queue.enqueue_steering(20_u32);
        queue.enqueue_steering(30_u32);
        assert_eq!(queue.drain_steering(), Some(20));
        assert_eq!(queue.drain_steering(), Some(30));
        assert_eq!(queue.drain_steering(), None);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.drain_next(), Some(QueuedTurn::FollowUp(10)));
    }

    #[test]
    fn interrupted_steering_poll_keeps_marker_and_request_metadata() {
        let mut queue = TurnQueue::<u32>::default();
        queue.enqueue_follow_up(10_u32);
        queue.enqueue_steering(20_u32);
        queue.interrupt();
        assert_eq!(queue.drain_steering(), None);
        assert!(queue.is_interrupted());
        assert_eq!(queue.len(), 2);
        assert_eq!(
            queue.discard_pending(),
            [QueuedTurn::Steering(20), QueuedTurn::FollowUp(10)]
        );
        assert!(queue.is_interrupted());
    }

    #[test]
    fn steering_precedes_follow_up() {
        let mut queue = RunQueue::default();
        queue.enqueue_follow_up("later");
        queue.enqueue_steering("now");
        queue.enqueue_steering("next");
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.drain_next(), Some(QueuedTurn::Steering("now".into())));
        assert_eq!(
            queue.drain_next(),
            Some(QueuedTurn::Steering("next".into()))
        );
        assert_eq!(
            queue.drain_next(),
            Some(QueuedTurn::FollowUp("later".into()))
        );
    }

    #[test]
    fn interrupt_discards_pending_work() {
        let mut queue = RunQueue::default();
        queue.enqueue_follow_up("later");
        queue.interrupt();
        assert_eq!(queue.drain_next(), None);
        assert!(queue.is_empty());
        assert!(!queue.is_interrupted());
    }

    #[test]
    fn typed_queue_can_resolve_discarded_requests_without_default_payload() {
        #[derive(Debug, PartialEq, Eq)]
        struct Request(u32);
        let mut queue = TurnQueue::<Request>::default();
        queue.enqueue_follow_up(Request(1));
        queue.enqueue_steering(Request(2));
        queue.interrupt();
        assert_eq!(
            queue.discard_pending(),
            [
                QueuedTurn::Steering(Request(2)),
                QueuedTurn::FollowUp(Request(1))
            ]
        );
        assert!(queue.is_interrupted());
        assert_eq!(queue.drain_next(), None);
        queue.enqueue_follow_up(Request(3));
        assert_eq!(
            queue.drain_next().expect("new work").into_input(),
            Request(3)
        );
    }
}
