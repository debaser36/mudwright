//! The application-state transition request queue (ENG-CORE, Transition requests).

use std::collections::VecDeque;

/// Collects transition requests and hands them to the facade in request order. It has no
/// fixed capacity and doesn't merge duplicates. What a request holds is up to the main loop
/// spec, so the queue is generic over it. Requests are made on the main thread only; the
/// queue takes `&mut self` to record one, so whoever owns it decides who may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionQueue<R> {
    pending: VecDeque<R>,
}

impl<R> TransitionQueue<R> {
    /// An empty queue.
    pub fn new() -> Self {
        Self {
            pending: VecDeque::new(),
        }
    }

    /// Records a request after every pending one.
    pub fn request(&mut self, request: R) {
        self.pending.push_back(request);
    }

    /// Removes and returns every pending request, oldest first.
    pub fn drain(&mut self) -> impl Iterator<Item = R> + '_ {
        self.pending.drain(..)
    }

    /// The pending requests, oldest first.
    pub fn pending(&self) -> impl Iterator<Item = &R> {
        self.pending.iter()
    }

    /// The number of pending requests.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// Whether no request is pending.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

impl<R> Default for TransitionQueue<R> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // req: ENG-CORE-031
    #[test]
    fn drains_three_requests_in_submission_order() {
        let mut queue = TransitionQueue::new();
        queue.request("load slot 2");
        queue.request("main menu");
        queue.request("exit");
        let drained: Vec<_> = queue.drain().collect();
        assert_eq!(drained, ["load slot 2", "main menu", "exit"]);
        assert!(queue.is_empty());
    }

    #[test]
    fn keeps_duplicates() {
        let mut queue = TransitionQueue::new();
        queue.request(1);
        queue.request(1);
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.pending().copied().collect::<Vec<_>>(), [1, 1]);
    }
}
