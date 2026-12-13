use super::ResultsArea;

#[test]
fn one_area_is_as_before() {
    let mut a = ResultsArea::new(1000, false);
    assert_eq!(a.start(), 0);
    assert!(a.fits(0, 1000) && !a.fits(1, 1000));
    assert_eq!(a.took(400), 0);
    assert!(!a.low());
    assert_eq!(a.took(501), 0);
    // More than half taken: the flights land first.
    assert!(a.low());
    a.done(0, false);
    assert_eq!(a.start(), 501);
    a.done(0, false);
    assert_eq!(a.start(), 0);
}

#[test]
fn two_halves_are_taken_in_turn_without_a_wait() {
    let mut a = ResultsArea::new(1000, true);
    assert!(a.fits(0, 500) && !a.fits(0, 501));
    assert_eq!(a.took(260), 0);
    // Over half of the half, plans still out: the other half, at once.
    assert!(!a.low());
    assert_eq!(a.start(), 500);
    assert!(a.fits(500, 500) && !a.fits(600, 401));
    assert_eq!(a.took(800), 1);
    // The first half's plan lands: it starts again.
    a.done(0, false);
    assert_eq!(a.taken, [0, 300]);
    // Back to the first half, its plans all done.
    assert!(!a.low());
    assert_eq!(a.start(), 0);
    assert_eq!(a.took(10), 0);
    // Over half again, and the other half's plan is still out: wait.
    assert_eq!(a.took(300), 0);
    assert!(a.low());
    a.done(1, false);
    assert!(!a.low());
    assert_eq!(a.start(), 500);
}

#[test]
fn without_the_relay_a_half_starts_again_at_once() {
    let mut a = ResultsArea::new(1000, true);
    a.took(100);
    a.took(200);
    a.done(0, true);
    assert_eq!((a.taken, a.out), ([0, 0], [1, 0]));
}
