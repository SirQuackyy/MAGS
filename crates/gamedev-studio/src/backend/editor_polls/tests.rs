// These futures are polled like GPUI's quit observer, outside a Tokio runtime.
use super::*;
use std::{
    future::{pending, ready},
    pin::Pin,
    task::{Context, Poll, Waker},
};
use tokio::sync::oneshot;

fn poll<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn no_heartbeat_poll_is_started_after_quit_even_if_constructed_beforehand() {
    let polls = EditorPolls::default();
    let mut late = Box::pin(polls.monitor(async {
        panic!("a retired connection must not dispatch");
        #[allow(unreachable_code)]
        Ok::<_, ()>(())
    }));
    let mut closing = Box::pin(polls.retire().observe(pending()));
    assert!(matches!(poll(late.as_mut()), Poll::Ready(None)));
    let Poll::Ready(state) = poll(closing.as_mut()) else {
        panic!("idle quit waited")
    };
    assert_eq!((state.pending, state.failed), (0, 0));
}

#[test]
fn waits_for_each_original_caller_without_taking_any_reply() {
    let polls = EditorPolls::default();
    let other_connection = polls.clone();
    let (a, ra) = oneshot::channel();
    let (b, rb) = oneshot::channel();
    let mut first = Box::pin(polls.monitor(ra));
    let mut second = Box::pin(other_connection.monitor(rb));
    assert!(poll(first.as_mut()).is_pending());
    assert!(poll(second.as_mut()).is_pending());
    let mut closing = Box::pin(polls.retire().observe(pending()));
    assert!(poll(closing.as_mut()).is_pending());
    b.send("second").unwrap();
    assert!(matches!(
        poll(second.as_mut()),
        Poll::Ready(Some(Ok("second")))
    ));
    assert!(poll(closing.as_mut()).is_pending());
    a.send("first").unwrap();
    assert!(matches!(
        poll(first.as_mut()),
        Poll::Ready(Some(Ok("first")))
    ));
    let Poll::Ready(state) = poll(closing.as_mut()) else {
        panic!("worker completion lost")
    };
    assert_eq!((state.pending, state.failed), (0, 0));
}

#[test]
fn quit_deadline_never_restarts_or_cancels_the_original_future() {
    let polls = EditorPolls::default();
    let (tx, rx) = oneshot::channel();
    let mut read = Box::pin(polls.monitor(rx));
    assert!(poll(read.as_mut()).is_pending());
    let mut first = Box::pin(polls.retire().observe(ready(())));
    let Poll::Ready(timed_out) = poll(first.as_mut()) else {
        panic!()
    };
    assert_eq!(timed_out.pending, 1);
    assert_eq!(timed_out.failed, 0);
    let fallback = polls.retire();
    assert_eq!(fallback.0.borrow().deadline, timed_out.deadline);
    assert!(fallback.remaining() <= BUDGET);
    let mut denied = Box::pin(polls.monitor(ready(Ok::<_, ()>("new"))));
    assert!(matches!(poll(denied.as_mut()), Poll::Ready(None)));
    tx.send("late").unwrap();
    assert!(matches!(poll(read.as_mut()), Poll::Ready(Some(Ok("late")))));
    let mut second = Box::pin(fallback.observe(pending()));
    let Poll::Ready(done) = poll(second.as_mut()) else {
        panic!()
    };
    assert_eq!((done.pending, done.failed), (0, 0));
}

#[test]
fn pending_errors_and_cancelled_tasks_are_not_clean_exits() {
    let polls = EditorPolls::default();
    let (tx, rx) = oneshot::channel::<Result<(), &str>>();
    let mut errored = Box::pin(polls.monitor(async { rx.await.unwrap() }));
    let mut dropped = Box::pin(polls.monitor(pending::<Result<(), ()>>()));
    assert!(poll(errored.as_mut()).is_pending());
    assert!(poll(dropped.as_mut()).is_pending());
    let mut closing = Box::pin(polls.retire().observe(pending()));
    assert!(poll(closing.as_mut()).is_pending());
    drop(dropped);
    assert!(poll(closing.as_mut()).is_pending());
    tx.send(Err("mismatched Editor response")).unwrap();
    assert!(matches!(
        poll(errored.as_mut()),
        Poll::Ready(Some(Err("mismatched Editor response")))
    ));
    let Poll::Ready(done) = poll(closing.as_mut()) else {
        panic!()
    };
    assert_eq!((done.pending, done.failed), (0, 2));
}

#[test]
fn expired_deadline_is_immediate_while_a_worker_is_still_owned() {
    let polls = EditorPolls::default();
    let mut read = Box::pin(polls.monitor(pending::<Result<(), ()>>()));
    assert!(poll(read.as_mut()).is_pending());
    polls.0.send_modify(|s| s.deadline = Some(Instant::now()));
    let mut closing = Box::pin(polls.retire().observe(pending()));
    let Poll::Ready(done) = poll(closing.as_mut()) else {
        panic!()
    };
    assert_eq!(done.pending, 1);
    drop(read);
    assert_eq!(polls.0.borrow().failed, 1);
}
