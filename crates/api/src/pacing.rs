//! The total rate for remote streams (`playback.remote_total_bitrate_mbps`): the meters the
//! video sent to remote playbacks passes on its way out.
//!
//! A body is sent in pieces of at most [`PIECE`]. Each piece first passes the meter of its own
//! playback ([`Own`]), then the one every remote playback shares ([`Total`]). A meter is a clock,
//! not a queue: a piece moves the time at which the next one may go forward by what it takes at
//! the meter's rate, and sleeps until its own turn. Nothing is held while it sleeps, neither a
//! lock nor a permit, so a slow or a vanished client holds up nobody. Streams that always have
//! something to send take turns piece by piece, which gives each the same share.
//!
//! The rates are read for every piece: a saved setting applies to bodies already being sent.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::response::Response;
use http_body::{Frame, SizeHint};
use tokio::time::{Instant, Sleep};

/// The bits per second one more remote stream must find under the total rate to be let in: 480p
/// plays at this, so nobody is let in to a picture that only buffers.
pub const PLACE_BITRATE: u64 = 2_500_000;

/// How many times its own bitrate a playback is sent at most. Above one, or a player could never
/// fill its buffer; twice is enough for that and leaves the rest of the total to the others.
const OWN_FACTOR: u64 = 2;

/// The least a playback's own meter runs at, in bits per second: a low bitrate is an average, and
/// twice as little wouldn't carry its busy scenes.
const OWN_LEAST: u64 = 4_000_000;

/// How much a playback's own meter saves up, as time at its rate: what a player fetches at a
/// start or after a seek goes out without a wait.
const OWN_AT_ONCE: Duration = Duration::from_secs(10);

/// The most bytes sent in one turn. Small enough that the turns of many streams come round
/// quickly, and what a file is read in anyway.
const PIECE: usize = 64 * 1024;

/// When the next piece may go. The lock is held for the arithmetic only.
#[derive(Debug, Default)]
struct Clock(Mutex<Option<Instant>>);

impl Clock {
    /// Takes the next turn, for `bytes` at `rate` bits per second, and answers when it comes:
    /// `None` for right away. Time that passed unused counts for up to `saved`.
    fn turn(&self, bytes: usize, rate: u64, saved: Duration) -> Option<Instant> {
        let taken = Duration::from_nanos(bytes as u64 * 8 * 1_000_000_000 / rate);
        let mut next = self.0.lock().expect("pacing clock lock");
        let now = Instant::now();
        let turn = next.map_or(now, |next| next.max(now));
        *next = Some(turn + taken);
        let wait = turn.duration_since(now).saturating_sub(saved);
        (!wait.is_zero()).then(|| now + wait)
    }
}

/// The meter all remote playbacks share. It saves nothing up: a line that was idle carries no
/// more than its rate afterwards.
#[derive(Debug, Default)]
pub struct Total {
    /// `playback.remote_total_bitrate_mbps`; 0: no limit.
    mbps: AtomicU32,
    clock: Clock,
}

impl Total {
    /// Puts a saved setting into effect, for the bodies being sent too.
    pub fn set(&self, mbps: u32) {
        self.mbps.store(mbps, Ordering::Relaxed);
    }

    pub fn mbps(&self) -> u32 {
        self.mbps.load(Ordering::Relaxed)
    }

    /// In bits per second; `None` for no limit.
    pub fn rate(&self) -> Option<u64> {
        Some(u64::from(self.mbps()) * 1_000_000).filter(|rate| *rate > 0)
    }

    /// How many remote playbacks the total carries at once, one per [`PLACE_BITRATE`] and at
    /// least one; `None` for no limit.
    pub fn places(&self) -> Option<usize> {
        let places = self.rate()? / PLACE_BITRATE;
        Some(usize::try_from(places).unwrap_or(usize::MAX).max(1))
    }
}

/// One playback's own meter, which all its requests share: [`OWN_FACTOR`] times its bitrate, with
/// [`OWN_AT_ONCE`] saved up. One client can't take the whole total by fetching a file as fast as
/// its line allows.
#[derive(Debug, Default)]
pub struct Own {
    /// Bits per second the playback is sent; 0: not known, and nothing is held here.
    bitrate: AtomicU64,
    clock: Clock,
}

impl Own {
    /// The meter of a playback that is sent `bitrate` bits per second, when that is known.
    pub fn new(bitrate: Option<u64>) -> Self {
        let own = Self::default();
        own.set(bitrate);
        own
    }

    /// The playback's stream was replaced by one of `bitrate`.
    pub fn set(&self, bitrate: Option<u64>) {
        self.bitrate.store(bitrate.unwrap_or(0), Ordering::Relaxed);
    }

    /// In bits per second; `None` when the playback's bitrate isn't known.
    fn rate(&self) -> Option<u64> {
        let bitrate = self.bitrate.load(Ordering::Relaxed);
        (bitrate > 0).then(|| bitrate.saturating_mul(OWN_FACTOR).max(OWN_LEAST))
    }
}

/// The meters the video of one playback passes: its own, then the total.
#[derive(Debug, Clone)]
pub struct Pace {
    own: Arc<Own>,
    total: Arc<Total>,
}

impl Pace {
    pub fn new(own: Arc<Own>, total: Arc<Total>) -> Self {
        Self { own, total }
    }

    /// `body`, sent at this pace. The bytes and what is known of their number stay the same.
    pub fn body(self, body: Body) -> Body {
        Body::new(Paced {
            inner: body,
            pace: self,
            frame: Bytes::new(),
            step: Step::Take,
            sleep: Box::pin(tokio::time::sleep(Duration::ZERO)),
        })
    }
}

/// `response` with its body sent at `pace`; without one, the response as it is.
pub fn paced(response: Response, pace: Option<Pace>) -> Response {
    match pace {
        Some(pace) => response.map(|body| pace.body(body)),
        None => response,
    }
}

/// A body sent piece by piece, each in its turn.
struct Paced {
    inner: Body,
    pace: Pace,
    /// What is left to send of the frame in hand.
    frame: Bytes,
    step: Step,
    /// The wait of [`Step::Own`] or [`Step::Total`].
    sleep: Pin<Box<Sleep>>,
}

/// Where the piece at the front of [`Paced::frame`] is.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// It hasn't taken a turn yet, or there is none.
    Take,
    /// It waits for its turn at the playback's own meter.
    Own,
    /// It waits for its turn at the total.
    Total,
}

impl Paced {
    fn piece(&self) -> usize {
        self.frame.len().min(PIECE)
    }

    /// Waits at `step` until `turn`; `false` when it has come already.
    fn wait(&mut self, step: Step, turn: Option<Instant>) -> bool {
        if let Some(turn) = turn {
            self.sleep.as_mut().reset(turn);
            self.step = step;
        }
        turn.is_some()
    }

    /// Takes the piece's turn at the playback's own meter; `false` when it needn't wait for it.
    /// Without a total nothing is held here either.
    fn wait_for_own(&mut self) -> bool {
        let rate = self.pace.total.rate().and_then(|_| self.pace.own.rate());
        let clock = &self.pace.own.clock;
        let turn = rate.and_then(|rate| clock.turn(self.piece(), rate, OWN_AT_ONCE));
        self.wait(Step::Own, turn)
    }

    /// Takes the piece's turn at the total; `false` when it needn't wait for it.
    fn wait_for_total(&mut self) -> bool {
        let rate = self.pace.total.rate();
        let clock = &self.pace.total.clock;
        let turn = rate.and_then(|rate| clock.turn(self.piece(), rate, Duration::ZERO));
        self.wait(Step::Total, turn)
    }
}

impl http_body::Body for Paced {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        loop {
            // The total's turn is taken only once the wait at the playback's own meter is over.
            let waits = match this.step {
                Step::Take if this.frame.is_empty() => {
                    match ready!(Pin::new(&mut this.inner).poll_frame(cx)) {
                        Some(Ok(frame)) => match frame.into_data() {
                            Ok(data) => this.frame = data,
                            Err(other) => return Poll::Ready(Some(Ok(other))),
                        },
                        end => return Poll::Ready(end),
                    }
                    continue;
                }
                Step::Take => this.wait_for_own() || this.wait_for_total(),
                Step::Own => {
                    ready!(this.sleep.as_mut().poll(cx));
                    this.wait_for_total()
                }
                Step::Total => {
                    ready!(this.sleep.as_mut().poll(cx));
                    false
                }
            };
            if !waits {
                this.step = Step::Take;
                let piece = this.piece();
                return Poll::Ready(Some(Ok(Frame::data(this.frame.split_to(piece)))));
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.frame.is_empty() && self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let held = self.frame.len() as u64;
        let inner = self.inner.size_hint();
        let mut hint = SizeHint::new();
        hint.set_lower(inner.lower() + held);
        if let Some(upper) = inner.upper() {
            hint.set_upper(upper + held);
        }
        hint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::future::{join, join_all};
    use futures::{FutureExt, stream};
    use http_body::Body as _;
    use http_body_util::BodyExt;

    /// A total so high that a piece takes no time at it: only the playback's own meter holds.
    const UNHELD: u32 = u32::MAX;

    fn total(mbps: u32) -> Arc<Total> {
        let total = Total::default();
        total.set(mbps);
        Arc::new(total)
    }

    /// The meters of a playback that is sent `bitrate`.
    fn meters(total: &Arc<Total>, bitrate: Option<u64>) -> Pace {
        Pace::new(Arc::new(Own::new(bitrate)), total.clone())
    }

    /// A body of `pieces` full pieces, one a frame, as a file is read.
    fn film(pieces: usize) -> Body {
        let piece = Bytes::from(vec![7u8; PIECE]);
        let frames = std::iter::repeat_n(piece, pieces).map(Ok::<_, std::io::Error>);
        Body::from_stream(stream::iter(frames))
    }

    /// Reads `body` to its end: how many bytes came, and how long after the call.
    async fn read(body: Body) -> (usize, Duration) {
        let start = Instant::now();
        let bytes = body.collect().await.unwrap().to_bytes();
        (bytes.len(), start.elapsed())
    }

    /// Reads `pieces` pieces of `body`, and says how long they took.
    async fn read_pieces(body: &mut Body, pieces: usize) -> Duration {
        let start = Instant::now();
        for _ in 0..pieces {
            let frame = body.frame().await.expect("the body goes on").unwrap();
            assert_eq!(frame.data_ref().map(Bytes::len), Some(PIECE));
        }
        start.elapsed()
    }

    /// How many pieces of `body` come without any time passing.
    async fn at_once(body: &mut Body) -> usize {
        let start = Instant::now();
        let mut pieces = 0;
        while body.frame().await.is_some() && start.elapsed().is_zero() {
            pieces += 1;
        }
        pieces
    }

    /// What `pieces` pieces take at `rate` bits per second.
    fn takes(pieces: usize, rate: u64) -> Duration {
        Duration::from_secs_f64((pieces * PIECE * 8) as f64 / rate as f64)
    }

    /// `took` is `expected` to within `pieces` pieces at `rate`, and the timer's millisecond.
    #[track_caller]
    fn within(took: Duration, expected: Duration, pieces: usize, rate: u64) {
        let off = took.abs_diff(expected);
        let allowed = takes(pieces, rate) + Duration::from_millis(1);
        assert!(off <= allowed, "took {took:?}, not {expected:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_takes_its_size_over_the_rate() {
        let total = total(8);
        let (bytes, took) = read(meters(&total, None).body(film(100))).await;
        assert_eq!(bytes, 100 * PIECE);
        within(took, takes(100, 8_000_000), 1, 8_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn two_bodies_share_the_rate() {
        let total = total(8);
        let one = read(meters(&total, None).body(film(100)));
        let two = read(meters(&total, None).body(film(100)));
        let ((_, one), (_, two)) = join(one, two).await;
        // Neither is done while the other has film left to send: the first to come is a piece
        // ahead, and a piece goes out when its turn begins.
        within(one, takes(200, 8_000_000), 3, 8_000_000);
        within(two, takes(200, 8_000_000), 1, 8_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn bodies_that_never_run_dry_get_the_same_share() {
        let minute = Duration::from_secs(60);
        for (mbps, streams) in [(5, 2), (100, 3), (100, 40), (250, 100)] {
            let total = total(mbps);
            let rate = u64::from(mbps) * 1_000_000;
            let end = Instant::now() + minute;
            // More than the total sends in that time: a body that ends wasn't held.
            let plenty = (rate * 61 / 8) as usize / PIECE;
            let sent = join_all((0..streams).map(|_| {
                let mut body = meters(&total, None).body(film(plenty));
                async move {
                    let mut pieces = 0;
                    while let Ok(frame) = tokio::time::timeout_at(end, body.frame()).await {
                        frame.expect("the body goes on").unwrap();
                        pieces += 1;
                    }
                    pieces
                }
            }))
            .await;
            let (least, most) = (sent.iter().min().unwrap(), sent.iter().max().unwrap());
            let all: usize = sent.iter().sum();
            // The first to come is a piece ahead, and the end may cut a round of turns short.
            assert!(most - least <= 2, "{mbps} Mbit/s, {streams}: {sent:?}");
            within(takes(all, rate), minute, 1, rate);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_total_saves_nothing_up() {
        let total = total(8);
        let mut body = meters(&total, None).body(film(200));
        read_pieces(&mut body, 100).await;
        tokio::time::advance(Duration::from_secs(60)).await;
        let took = read_pieces(&mut body, 100).await;
        within(took, takes(100, 8_000_000), 1, 8_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_playback_gets_ten_seconds_at_once_then_twice_its_bitrate() {
        let total = total(UNHELD);
        // The second is under the least a meter runs at.
        for (bitrate, rate) in [(5_000_000, 10_000_000), (1_000_000, 4_000_000)] {
            let mut body = meters(&total, Some(bitrate)).body(film(2_000));
            let ten_seconds = rate as usize * 10 / 8 / PIECE;
            let pieces = at_once(&mut body).await;
            assert!(
                pieces.abs_diff(ten_seconds) <= 1,
                "{bitrate}: {pieces}, not {ten_seconds}"
            );
            let took = read_pieces(&mut body, 300).await;
            within(took, takes(300, rate), 1, rate);

            // Time without a request counts again, up to those ten seconds.
            for (idle, saved) in [(5, ten_seconds / 2), (600, ten_seconds)] {
                tokio::time::advance(Duration::from_secs(idle)).await;
                let pieces = at_once(&mut body).await;
                assert!(
                    pieces.abs_diff(saved) <= 1,
                    "{bitrate} after {idle} s: {pieces}, not {saved}"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_requests_of_a_playback_share_its_meter() {
        let own = Arc::new(Own::new(Some(5_000_000)));
        let pace = Pace::new(own, total(UNHELD));
        // Ten seconds' worth each: what is saved up is there once, whoever takes it.
        let ten_seconds = 10_000_000 * 10 / 8 / PIECE;
        let requests = (0..2).map(|_| read(pace.clone().body(film(ten_seconds))));
        let took = join_all(requests).await.into_iter().map(|(_, took)| took);
        let last = took.max().unwrap();
        within(last, takes(ten_seconds, 10_000_000), 2, 10_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unknown_bitrate_is_held_by_the_total_alone() {
        let mut body = meters(&total(UNHELD), None).body(film(10_000));
        assert_eq!(at_once(&mut body).await, 10_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_on_its_own_meter_takes_no_turn_at_the_total() {
        let total = total(UNHELD);
        let mut spent = meters(&total, Some(5_000_000)).body(film(1_000));
        at_once(&mut spent).await;
        total.set(8);
        assert!(spent.frame().now_or_never().is_none(), "it waits");
        let mut other = meters(&total, None).body(film(1));
        assert_eq!(read_pieces(&mut other, 1).await, Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_frame_goes_out_in_pieces_and_in_order() {
        let sent: Vec<u8> = (0..PIECE * 3 + 100).map(|n| (n % 251) as u8).collect();
        let mut body = meters(&total(8), None).body(Body::from(sent.clone()));
        let start = Instant::now();
        let mut got = Vec::new();
        let mut sizes = Vec::new();
        assert_eq!(body.size_hint().exact(), Some(sent.len() as u64));
        while let Some(frame) = body.frame().await {
            let data = frame.unwrap().into_data().unwrap();
            sizes.push(data.len());
            got.extend_from_slice(&data);
            // What is still to come is known all along, also of the frame in hand.
            let left = (sent.len() - got.len()) as u64;
            assert_eq!(body.size_hint().exact(), Some(left));
            assert_eq!(body.is_end_stream(), left == 0);
        }
        assert_eq!(sizes, [PIECE, PIECE, PIECE, 100]);
        assert_eq!(got, sent);
        within(start.elapsed(), takes(3, 8_000_000), 0, 8_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_dropped_while_it_waits_costs_the_next_one_a_piece() {
        let rate = 1_000_000;
        let total = total(1);
        let start = Instant::now();
        let mut gone = meters(&total, None).body(film(10));
        assert_eq!(read_pieces(&mut gone, 1).await, Duration::ZERO);
        assert!(gone.frame().now_or_never().is_none(), "it waits");
        drop(gone);

        // Its second piece had the turn after the first; the next body's comes after that.
        let mut next = meters(&total, None).body(film(20));
        read_pieces(&mut next, 1).await;
        within(start.elapsed(), takes(2, rate), 0, rate);
        let took = read_pieces(&mut next, 9).await;
        within(took, takes(9, rate), 0, rate);
        // And nothing of it stays once the line has been idle.
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(read_pieces(&mut next, 1).await, Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_changed_rate_applies_from_the_next_piece() {
        let total = total(1);
        // With a meter of its own, which would hold most of the film once there is no total.
        let own = Arc::new(Own::new(Some(2_000_000)));
        let mut body = Pace::new(own, total.clone()).body(film(1_000));
        let took = read_pieces(&mut body, 11).await;
        within(took, takes(10, 1_000_000), 0, 1_000_000);

        total.set(2);
        // The first of these comes after a piece sent at the old rate.
        read_pieces(&mut body, 1).await;
        let took = read_pieces(&mut body, 10).await;
        within(took, takes(10, 2_000_000), 0, 2_000_000);

        // Without a total nothing waits, not at the playback's own meter either.
        total.set(0);
        read_pieces(&mut body, 1).await;
        assert_eq!(at_once(&mut body).await, 1_000 - 23);
    }

    #[test]
    fn a_total_has_a_place_per_watchable_stream_and_at_least_one() {
        let places = |mbps| total(mbps).places();
        assert_eq!(places(0), None, "no limit");
        assert_eq!([1, 2, 3, 4].map(places), [Some(1); 4]);
        assert_eq!([5, 7, 8, 100].map(places), [2, 2, 3, 40].map(Some));
        assert_eq!(places(u32::MAX), Some(u32::MAX as usize / 5 * 2));
    }
}
