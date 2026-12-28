// SPDX-License-Identifier: MPL-2.0

//! `Hikari.Foundation.Instant`, `Date`, `Time` and `Duration`: the
//! `hk_instant_*`, `hk_date_*`, `hk_time_*` and `hk_duration_*` functions.
//!
//! These are the functions themselves. Languages that only work from
//! metadata reach them through the `I<Name>Statics` factories, which belong
//! to the `Hikari.Foundation` library and aren't here.
//!
//! All four types are plain structs. They hold no strings or objects, so
//! there is nothing to release, and copying one is copying its bytes.
//! Language projections treat them as opaque, but C code can see their
//! fields and put anything there. So every function validates the structs
//! it receives and fails with `HK_INVALID_DATA` for a bad one: a `Duration`
//! or `Instant` whose nanoseconds are a billion or more, an `Instant`
//! outside the range of dates, or a `Time` of a day or more. Every `Date`
//! is valid. A null pointer counts as invalid data too. Results are written
//! through the last out-parameter, and a failed call leaves it alone.
//!
//! Nothing here knows about time zones. The calendar is the proleptic
//! Gregorian calendar of ISO 8601, and an `Instant` is POSIX time, which
//! has no leap seconds. An `Instant` is limited to the range a `Date` can
//! hold (`i32` days either side of 1970-01-01), so converting one to its
//! UTC date can't fail. Operations whose result would leave that range fail
//! with `HK_TIME_OUT_OF_RANGE`.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::abi::{Status, status};

/// The status for `TimeErrors::OutOfRangeError`. The value is the error's
/// position in the set, counting from 1.
pub const HK_TIME_OUT_OF_RANGE: Status = 1;
const OUT_OF_RANGE: Status = HK_TIME_OUT_OF_RANGE;

const NANOS: u32 = 1_000_000_000;
const NANOS_WIDE: i128 = NANOS as i128;
const DAY_SECS: i64 = 86_400;
const DAY_NANOS: u64 = DAY_SECS as u64 * NANOS as u64;
/// The earliest instant: the start of the earliest date.
pub(crate) const MIN_SECS: i64 = i32::MIN as i64 * DAY_SECS;
/// The latest instant: the last second of the latest date.
pub(crate) const MAX_SECS: i64 = (i32::MAX as i64 + 1) * DAY_SECS - 1;

/// A span of time (`hk_duration`). It is kept normalised, with `nanos`
/// below a billion. The layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkDuration {
    pub secs: i64,
    pub nanos: u32,
}

/// A point in time, in UTC (`hk_instant`). The layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkInstant {
    pub secs: i64,
    pub nanos: u32,
}

/// A calendar date (`hk_date`), stored as days since 1970-01-01. The
/// layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkDate {
    pub epoch_days: i32,
}

/// A time of day (`hk_time`), stored as nanoseconds since midnight. The
/// layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkTime {
    pub day_nanos: u64,
}

/// The validity check for a struct. Every struct a function receives has
/// to pass it.
trait Valid: Copy {
    fn valid(&self) -> bool;
}

impl Valid for HkDuration {
    fn valid(&self) -> bool {
        self.nanos < NANOS
    }
}

impl Valid for HkInstant {
    fn valid(&self) -> bool {
        self.nanos < NANOS && (MIN_SECS..=MAX_SECS).contains(&self.secs)
    }
}

impl Valid for HkDate {
    fn valid(&self) -> bool {
        true
    }
}

impl Valid for HkTime {
    fn valid(&self) -> bool {
        self.day_nanos < DAY_NANOS
    }
}

/// The struct `p` points to, if there is one and it is valid.
///
/// # Safety
///
/// `p` must be null or point to a readable `T`.
unsafe fn get<T: Valid>(p: *const T) -> Result<T, Status> {
    if p.is_null() {
        return Err(status::INVALID_DATA);
    }
    // SAFETY: readable, by the caller's contract; plain data.
    let value = unsafe { *p };
    if value.valid() {
        Ok(value)
    } else {
        Err(status::INVALID_DATA)
    }
}

impl HkDuration {
    fn total(self) -> i128 {
        i128::from(self.secs) * NANOS_WIDE + i128::from(self.nanos)
    }

    fn from_total(nanoseconds: i128) -> Option<HkDuration> {
        Some(HkDuration {
            secs: i64::try_from(nanoseconds.div_euclid(NANOS_WIDE)).ok()?,
            nanos: nanoseconds.rem_euclid(NANOS_WIDE) as u32,
        })
    }
}

impl HkInstant {
    fn total(self) -> i128 {
        i128::from(self.secs) * NANOS_WIDE + i128::from(self.nanos)
    }

    fn from_total(nanoseconds: i128) -> Option<HkInstant> {
        let secs = i64::try_from(nanoseconds.div_euclid(NANOS_WIDE)).ok()?;
        let instant = HkInstant {
            secs,
            nanos: nanoseconds.rem_euclid(NANOS_WIDE) as u32,
        };
        instant.valid().then_some(instant)
    }
}

// --- The calendar --------------------------------------------------------------------

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a valid year, month and day (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * month_from_march + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The year, month and day of `days` since 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(days: i32) -> (i32, u8, u8) {
    let z = i64::from(days) + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u8;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u8;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year as i32, month, day)
}

/// The date `days` after 1970-01-01, or `OUT_OF_RANGE` if that is more days
/// than a date can hold.
fn date_of(days: i64) -> Result<HkDate, Status> {
    i32::try_from(days)
        .map(|epoch_days| HkDate { epoch_days })
        .map_err(|_| OUT_OF_RANGE)
}

/// `date` plus `months`, clamping the day to the new month's length.
fn add_months(date: HkDate, months: i64) -> Result<HkDate, Status> {
    let (year, month, day) = civil_from_days(date.epoch_days);
    let index = i64::from(year) * 12 + i64::from(month - 1);
    let index = index.checked_add(months).ok_or(OUT_OF_RANGE)?;
    let year = index.div_euclid(12);
    let month = index.rem_euclid(12) as u8 + 1;
    let day = day.min(days_in_month(year, month));
    date_of(days_from_civil(year, month, day))
}

/// The time of day from its parts, or `OUT_OF_RANGE` if any part is too
/// large.
fn time_of(hour: u8, minute: u8, second: u8, nanosecond: u32) -> Result<HkTime, Status> {
    if hour >= 24 || minute >= 60 || second >= 60 || nanosecond >= NANOS {
        return Err(OUT_OF_RANGE);
    }
    let seconds = u64::from(hour) * 3600 + u64::from(minute) * 60 + u64::from(second);
    Ok(HkTime {
        day_nanos: seconds * u64::from(NANOS) + u64::from(nanosecond),
    })
}

// --- The C functions -----------------------------------------------------------------

/// Defines an exported C function.
///
/// The C function takes the listed arguments followed by `out`, an
/// out-parameter that is written on success. The body returns the result,
/// or the status to fail with. Inside it, `get(p)?` reads and validates a
/// struct argument.
macro_rules! c_fn {
    (
        $(#[$doc:meta])*
        fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $out:ty $body:block
    ) => {
        $(#[$doc])*
        ///
        /// # Safety
        ///
        /// Struct arguments must be null or point to readable structs, and
        /// `out` must be valid for writes.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name($($arg: $ty,)* out: *mut $out) -> Status {
            if out.is_null() {
                std::process::abort();
            }
            #[allow(unused_unsafe)]
            fn body($($arg: $ty),*) -> Result<$out, Status> {
                // SAFETY: the arguments are the caller's (the contract above).
                unsafe { $body }
            }
            match body($($arg),*) {
                Ok(value) => {
                    // SAFETY: out is valid for writes.
                    unsafe { out.write(value) };
                    status::OK
                }
                Err(status) => status,
            }
        }
    };
}

// Duration.

c_fn! {
    /// A span of `seconds`.
    fn hk_duration_from_seconds(seconds: i64) -> HkDuration {
        Ok(HkDuration { secs: seconds, nanos: 0 })
    }
}

c_fn! {
    /// A span of `milliseconds`.
    fn hk_duration_from_milliseconds(milliseconds: i64) -> HkDuration {
        Ok(HkDuration {
            secs: milliseconds.div_euclid(1000),
            nanos: milliseconds.rem_euclid(1000) as u32 * 1_000_000,
        })
    }
}

c_fn! {
    /// A span of `microseconds`.
    fn hk_duration_from_microseconds(microseconds: i64) -> HkDuration {
        Ok(HkDuration {
            secs: microseconds.div_euclid(1_000_000),
            nanos: microseconds.rem_euclid(1_000_000) as u32 * 1000,
        })
    }
}

c_fn! {
    /// A span of `nanoseconds`.
    fn hk_duration_from_nanoseconds(nanoseconds: i64) -> HkDuration {
        Ok(HkDuration {
            secs: nanoseconds.div_euclid(i64::from(NANOS)),
            nanos: nanoseconds.rem_euclid(i64::from(NANOS)) as u32,
        })
    }
}

c_fn! {
    /// The whole seconds of a span, rounded toward negative infinity.
    fn hk_duration_seconds(this: *const HkDuration) -> i64 {
        Ok(get(this)?.secs)
    }
}

c_fn! {
    /// What `hk_duration_seconds` leaves, in nanoseconds (below a billion).
    fn hk_duration_subsec_nanoseconds(this: *const HkDuration) -> u32 {
        Ok(get(this)?.nanos)
    }
}

c_fn! {
    /// The span in nanoseconds. Fails with `HK_TIME_OUT_OF_RANGE` if it
    /// doesn't fit in 64 bits.
    fn hk_duration_total_nanoseconds(this: *const HkDuration) -> i64 {
        i64::try_from(get(this)?.total()).map_err(|_| OUT_OF_RANGE)
    }
}

c_fn! {
    /// The sum. Fails with `HK_TIME_OUT_OF_RANGE` if it doesn't fit.
    fn hk_duration_checked_add(this: *const HkDuration, other: *const HkDuration) -> HkDuration {
        HkDuration::from_total(get(this)?.total() + get(other)?.total()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// The difference. Fails with `HK_TIME_OUT_OF_RANGE` if it doesn't fit.
    fn hk_duration_checked_sub(this: *const HkDuration, other: *const HkDuration) -> HkDuration {
        HkDuration::from_total(get(this)?.total() - get(other)?.total()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// The span with its sign flipped. Fails with `HK_TIME_OUT_OF_RANGE`
    /// for the most negative span.
    fn hk_duration_negate(this: *const HkDuration) -> HkDuration {
        HkDuration::from_total(-get(this)?.total()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// The span without its sign. Fails with `HK_TIME_OUT_OF_RANGE` for
    /// the most negative span.
    fn hk_duration_abs(this: *const HkDuration) -> HkDuration {
        HkDuration::from_total(get(this)?.total().abs()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// Whether the span is below zero.
    fn hk_duration_is_negative(this: *const HkDuration) -> bool {
        Ok(get(this)?.secs < 0)
    }
}

// Instant.

c_fn! {
    /// The current time, from the system clock.
    fn hk_instant_now() -> HkInstant {
        let total = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        };
        // A clock outside the range of dates, which is millions of years
        // away, is clamped to it.
        Ok(HkInstant::from_total(total).unwrap_or(HkInstant {
            secs: if total < 0 { MIN_SECS } else { MAX_SECS },
            nanos: 0,
        }))
    }
}

c_fn! {
    /// The instant `seconds` and `nanoseconds` after the epoch. Fails with
    /// `HK_TIME_OUT_OF_RANGE` if `nanoseconds` is a billion or more, or if
    /// the instant is out of range.
    fn hk_instant_from_unix(seconds: i64, nanoseconds: u32) -> HkInstant {
        let instant = HkInstant { secs: seconds, nanos: nanoseconds };
        if instant.valid() { Ok(instant) } else { Err(OUT_OF_RANGE) }
    }
}

c_fn! {
    /// Whole seconds since the epoch, rounded toward negative infinity.
    fn hk_instant_unix_seconds(this: *const HkInstant) -> i64 {
        Ok(get(this)?.secs)
    }
}

c_fn! {
    /// What `hk_instant_unix_seconds` leaves, in nanoseconds (below a billion).
    fn hk_instant_subsec_nanoseconds(this: *const HkInstant) -> u32 {
        Ok(get(this)?.nanos)
    }
}

c_fn! {
    /// The instant plus a span. Fails with `HK_TIME_OUT_OF_RANGE` if the
    /// result leaves the range.
    fn hk_instant_checked_add(this: *const HkInstant, duration: *const HkDuration) -> HkInstant {
        HkInstant::from_total(get(this)?.total() + get(duration)?.total()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// The instant minus a span. Fails with `HK_TIME_OUT_OF_RANGE` if the
    /// result leaves the range.
    fn hk_instant_checked_sub(this: *const HkInstant, duration: *const HkDuration) -> HkInstant {
        HkInstant::from_total(get(this)?.total() - get(duration)?.total()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// How much later the instant is than `earlier`, that is
    /// `self - earlier`. The result is negative if the instant comes first.
    fn hk_instant_duration_since(this: *const HkInstant, earlier: *const HkInstant) -> HkDuration {
        // Two valid instants are less than 2^49 seconds apart, so this
        // always fits.
        HkDuration::from_total(get(this)?.total() - get(earlier)?.total()).ok_or(OUT_OF_RANGE)
    }
}

c_fn! {
    /// The date of the instant at UTC.
    fn hk_instant_utc_date(this: *const HkInstant) -> HkDate {
        // A valid instant is within the range of dates, so this fits.
        date_of(get(this)?.secs.div_euclid(DAY_SECS))
    }
}

c_fn! {
    /// The time of day of the instant at UTC.
    fn hk_instant_utc_time(this: *const HkInstant) -> HkTime {
        let instant = get(this)?;
        Ok(HkTime {
            day_nanos: instant.secs.rem_euclid(DAY_SECS) as u64 * u64::from(NANOS)
                + u64::from(instant.nanos),
        })
    }
}

// Date.

c_fn! {
    /// The date of `year`, `month` (1 to 12) and `day` (1 to the month's
    /// length). Fails with `HK_TIME_OUT_OF_RANGE` for anything that isn't a
    /// date.
    fn hk_date_from_ymd(year: i32, month: u8, day: u8) -> HkDate {
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(i64::from(year), month) {
            return Err(OUT_OF_RANGE);
        }
        date_of(days_from_civil(i64::from(year), month, day))
    }
}

c_fn! {
    /// The date `days` after 1970-01-01.
    fn hk_date_from_days(days: i32) -> HkDate {
        Ok(HkDate { epoch_days: days })
    }
}

c_fn! {
    /// Days since 1970-01-01.
    fn hk_date_days(this: *const HkDate) -> i32 {
        Ok(get(this)?.epoch_days)
    }
}

c_fn! {
    /// The year (year 0 is 1 BC).
    fn hk_date_year(this: *const HkDate) -> i32 {
        Ok(civil_from_days(get(this)?.epoch_days).0)
    }
}

c_fn! {
    /// The month, 1 to 12.
    fn hk_date_month(this: *const HkDate) -> u8 {
        Ok(civil_from_days(get(this)?.epoch_days).1)
    }
}

c_fn! {
    /// The day of the month, 1 to 31.
    fn hk_date_day(this: *const HkDate) -> u8 {
        Ok(civil_from_days(get(this)?.epoch_days).2)
    }
}

c_fn! {
    /// The day of the week as `DayOfWeek` numbers it: ISO 8601, Monday is 1.
    fn hk_date_day_of_week(this: *const HkDate) -> u8 {
        // 1970-01-01 was a Thursday (4).
        Ok((i64::from(get(this)?.epoch_days) + 3).rem_euclid(7) as u8 + 1)
    }
}

c_fn! {
    /// The day of the year, 1 to 366.
    fn hk_date_ordinal(this: *const HkDate) -> u16 {
        let date = get(this)?;
        let year = i64::from(civil_from_days(date.epoch_days).0);
        Ok((i64::from(date.epoch_days) - days_from_civil(year, 1, 1) + 1) as u16)
    }
}

c_fn! {
    /// The date `days` later. Fails with `HK_TIME_OUT_OF_RANGE` if the
    /// result leaves the range.
    fn hk_date_add_days(this: *const HkDate, days: i64) -> HkDate {
        date_of(i64::from(get(this)?.epoch_days).checked_add(days).ok_or(OUT_OF_RANGE)?)
    }
}

c_fn! {
    /// The date `months` later. If the new month is shorter, the day is
    /// clamped to its last day. Fails with `HK_TIME_OUT_OF_RANGE` if the
    /// result leaves the range.
    fn hk_date_add_months(this: *const HkDate, months: i32) -> HkDate {
        add_months(get(this)?, i64::from(months))
    }
}

c_fn! {
    /// The date `years` later, with the day clamped the way
    /// `hk_date_add_months` clamps it. Fails with `HK_TIME_OUT_OF_RANGE` if
    /// the result leaves the range.
    fn hk_date_add_years(this: *const HkDate, years: i32) -> HkDate {
        add_months(get(this)?, i64::from(years) * 12)
    }
}

c_fn! {
    /// The number of days from the date until `later`, that is
    /// `later - self`. The result is positive if `later` comes after it.
    fn hk_date_days_until(this: *const HkDate, later: *const HkDate) -> i64 {
        Ok(i64::from(get(later)?.epoch_days) - i64::from(get(this)?.epoch_days))
    }
}

c_fn! {
    /// The instant at `time` on the date, in UTC.
    fn hk_date_at_utc(this: *const HkDate, time: *const HkTime) -> HkInstant {
        let (date, time) = (get(this)?, get(time)?);
        Ok(HkInstant {
            secs: i64::from(date.epoch_days) * DAY_SECS
                + (time.day_nanos / u64::from(NANOS)) as i64,
            nanos: (time.day_nanos % u64::from(NANOS)) as u32,
        })
    }
}

c_fn! {
    /// The instant the date begins, in UTC.
    fn hk_date_start_of_day_utc(this: *const HkDate) -> HkInstant {
        Ok(HkInstant { secs: i64::from(get(this)?.epoch_days) * DAY_SECS, nanos: 0 })
    }
}

// Time.

c_fn! {
    /// The time `hour` (0 to 23), `minute` and `second` (0 to 59). Fails
    /// with `HK_TIME_OUT_OF_RANGE` for anything outside those.
    fn hk_time_from_hms(hour: u8, minute: u8, second: u8) -> HkTime {
        time_of(hour, minute, second, 0)
    }
}

c_fn! {
    /// Like `hk_time_from_hms`, with a `nanosecond` as well, which must be
    /// below a billion.
    fn hk_time_from_hms_nano(hour: u8, minute: u8, second: u8, nanosecond: u32) -> HkTime {
        time_of(hour, minute, second, nanosecond)
    }
}

c_fn! {
    /// The time `nanoseconds` after midnight. Fails with
    /// `HK_TIME_OUT_OF_RANGE` if that is a day or more.
    fn hk_time_from_nanoseconds_since_midnight(nanoseconds: u64) -> HkTime {
        let time = HkTime { day_nanos: nanoseconds };
        if time.valid() { Ok(time) } else { Err(OUT_OF_RANGE) }
    }
}

c_fn! {
    /// The hour, 0 to 23.
    fn hk_time_hour(this: *const HkTime) -> u8 {
        Ok((get(this)?.day_nanos / (3600 * u64::from(NANOS))) as u8)
    }
}

c_fn! {
    /// The minute, 0 to 59.
    fn hk_time_minute(this: *const HkTime) -> u8 {
        Ok((get(this)?.day_nanos / (60 * u64::from(NANOS)) % 60) as u8)
    }
}

c_fn! {
    /// The second, 0 to 59.
    fn hk_time_second(this: *const HkTime) -> u8 {
        Ok((get(this)?.day_nanos / u64::from(NANOS) % 60) as u8)
    }
}

c_fn! {
    /// The nanosecond within the second, below a billion.
    fn hk_time_nanosecond(this: *const HkTime) -> u32 {
        Ok((get(this)?.day_nanos % u64::from(NANOS)) as u32)
    }
}

c_fn! {
    /// Nanoseconds since midnight.
    fn hk_time_nanoseconds_since_midnight(this: *const HkTime) -> u64 {
        Ok(get(this)?.day_nanos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip() {
        for days in [
            i32::MIN,
            -1_000_000,
            -719_528,
            -1,
            0,
            1,
            11_016,
            19_000,
            i32::MAX,
        ] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(i64::from(y), m, d), i64::from(days));
            assert!((1..=12).contains(&m) && d >= 1 && d <= days_in_month(i64::from(y), m));
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-719_528), (0, 1, 1));
    }
}
