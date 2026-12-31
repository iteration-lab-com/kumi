use laravel::schedule::{self, Schedule};

use crate::sweep::sweep;

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    schedule.call(sweep).every_five_seconds();
}
