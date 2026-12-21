use desktop_pilot::{protocol::*, runner::*};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
struct Fake<'a> {
    cancel: &'a AtomicBool,
    observations: usize,
    clicks: &'a mut usize,
    stop: bool,
}
impl Backend for Fake<'_> {
    fn find(&mut self, _: &str) -> Result<Option<u64>> {
        self.observations += 1;
        Ok((self.observations > 1).then_some(8))
    }
    fn closed(&mut self, t: &Target) -> Result<bool> {
        assert_eq!(t.id, 8);
        Ok(true)
    }
    fn click(
        &mut self,
        t: &Target,
        _: i16,
        _: i16,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Option<u64>> {
        assert_eq!(t.id, 8);
        if self.stop {
            self.cancel.store(true, Ordering::Relaxed)
        }
        check()?;
        *self.clicks += 1;
        Ok(None)
    }
    fn wait(&mut self, d: Duration) -> Result<()> {
        assert!(d <= Duration::from_millis(10));
        Ok(())
    }
}
fn example() -> Request {
    serde_json::from_str(include_str!("../examples/demo.json")).unwrap()
}
#[test]
fn check_again_after_missing_event() {
    let c = AtomicBool::default();
    let mut clicks = 0;
    let r = run(example(), &c, || {
        Ok(Fake {
            cancel: &c,
            observations: 0,
            clicks: &mut clicks,
            stop: false,
        })
    });
    assert!(r.ok);
    assert_eq!((r.steps.len(), clicks), (3, 1));
}
#[test]
fn cancellation_before_dispatch_stops_remaining_actions() {
    let c = AtomicBool::default();
    let mut clicks = 0;
    let r = run(example(), &c, || {
        Ok(Fake {
            cancel: &c,
            observations: 0,
            clicks: &mut clicks,
            stop: true,
        })
    });
    assert_eq!(r.error, Some("cancelled"));
    assert_eq!(r.failed_index, Some(1));
    assert_eq!((r.steps.len(), clicks), (2, 0));
}
#[test]
fn invalid_tail_prevents_connection() {
    let mut req = example();
    req.actions.push(Action::Click {
        x: 1,
        y: 1,
        button: Button::Left,
    });
    let r = run::<Fake>(req, &AtomicBool::default(), || {
        panic!("unexpected connection")
    });
    assert_eq!(r.error, Some("no_target"));
    assert!(r.steps.is_empty())
}
#[test]
fn strict_parser() {
    let data = include_str!("../examples/demo.json");
    for s in [
        data.replace("left", "right"),
        data.replace("240", "32768"),
        data.replace("223", "223,\"z\":12"),
        data.replace("9000", "9000,\"extra\":true"),
    ] {
        assert!(serde_json::from_str::<Request>(&s).is_err())
    }
}
