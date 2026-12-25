//! `src/common/asking-a-person.test.ts`, on the kernel's virtual time.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_rt::common::asking_a_person::{start_deadline, while_asking_a_person};
use sb_rt::{set_immediate, sleep, start, try_all};

/// `advanceTimersByTimeAsync`.
async fn advance(ms: f64) {
    sleep(ms).await;
    set_immediate().await;
}

fn counted() -> (Rc<Cell<u32>>, impl FnOnce() + 'static) {
    let count = Rc::new(Cell::new(0));
    let inner = count.clone();
    (count, move || inner.set(inner.get() + 1))
}

async fn question(ms: f64) -> Result<(), ()> {
    sleep(ms).await;
    Ok(())
}

#[test]
fn counts_only_the_time_nobody_was_being_asked_of_questions_that_overlap_too() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let (expired, expire) = counted();
        let deadline = start_deadline(100.0, expire);
        let work = deadline.run(|| {
            start(async {
                sleep(40.0).await;
                let asked =
                    [500.0, 900.0].map(|ms| start(while_asking_a_person(move || question(ms))));
                try_all(asked.to_vec()).await.unwrap();
                sleep(200.0).await;
            })
        });

        // 40 ran, then the questions end at 940: 60 are left.
        advance(999.0).await;
        assert_eq!(expired.get(), 0);
        advance(1.0).await;
        assert_eq!(expired.get(), 1);
        advance(200.0).await;
        work.await;
    })
    .unwrap();
}

#[test]
fn holds_every_deadline_around_the_question_and_a_cleared_one_stays_quiet() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let (outer, expire_outer) = counted();
        let (inner, expire_inner) = counted();
        let around = start_deadline(100.0, expire_outer);
        let work = around.run(|| {
            start(async move {
                let within = Rc::new(start_deadline(50.0, expire_inner));
                let cleared = within.clone();
                within
                    .run(|| {
                        start(while_asking_a_person(move || async move {
                            cleared.clear();
                            sleep(400.0).await;
                        }))
                    })
                    .await;
            })
        });

        advance(499.0).await;
        work.await;
        assert_eq!([outer.get(), inner.get()], [0, 0]);
        advance(1.0).await;
        assert_eq!(outer.get(), 1);
    })
    .unwrap();
}
