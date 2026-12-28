/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Time (Hikari.Foundation.Instant, Date, Time and Duration). Included by
 * hkrt.h.
 *
 * Four plain structs (no strings or objects: copy them freely, nothing to
 * release). Nothing here knows a time zone; local time belongs to a library
 * with the tz database. The calendar is the proleptic Gregorian calendar of
 * ISO 8601, an instant is POSIX time (no leap seconds).
 *
 * These are the members of the structs; the same operations are on each
 * struct's factory interface (IInstantStatics, ...), for languages that only
 * know metadata.
 *
 * The structs are opaque to projections but not to C, so every function
 * validates the structs it receives and returns `HK_INVALID_DATA` for one
 * that is forged: a duration or instant with a billion nanoseconds or more,
 * an instant outside the range of dates, a time of a day or more, or a null
 * pointer. Every date is valid. Results are written through the last
 * parameter, and only when the call succeeds. Failing to fit returns
 * `HK_TIME_OUT_OF_RANGE`, the one error of TimeErrors (through the
 * factories it carries a Hikari.Foundation.OutOfRangeError).
 */
#ifndef HKRT_TIME_H
#define HKRT_TIME_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * A signed span of time.
 *
 * It is normalised: 0 <= nanos < 1e9, so a negative span counts up from the
 * whole seconds below it (-1ns is secs = -1, nanos = 999999999). The
 * all-zero value is the empty span.
 */
typedef struct hk_duration {
    int64_t secs;
    uint32_t nanos;
} hk_duration;

/**
 * A point in UTC: seconds and nanoseconds (0 <= nanos < 1e9) since
 * 1970-01-01T00:00:00Z.
 *
 * It is valid only within the range of dates: `HK_INSTANT_MIN_SECS` to
 * `HK_INSTANT_MAX_SECS`. The all-zero value is the epoch.
 */
typedef struct hk_instant {
    int64_t secs;
    uint32_t nanos;
} hk_instant;

/** The earliest instant's seconds: the start of the first date. */
#define HK_INSTANT_MIN_SECS (INT64_C(-2147483648) * 86400)
/** The latest instant's seconds: the last second of the last date. */
#define HK_INSTANT_MAX_SECS (INT64_C(2147483648) * 86400 - 1)

/**
 * A calendar date: days since 1970-01-01.
 *
 * Every value is a date. The all-zero value is 1970-01-01.
 */
typedef struct hk_date {
    int32_t epoch_days;
} hk_date;

/**
 * A time of day: nanoseconds since midnight, below 86400e9 (there is no
 * 23:59:60).
 *
 * The all-zero value is midnight.
 */
typedef struct hk_time {
    uint64_t day_nanos;
} hk_time;

/* Days of the week, numbered as ISO 8601 does. */
#define HK_MONDAY    1
#define HK_TUESDAY   2
#define HK_WEDNESDAY 3
#define HK_THURSDAY  4
#define HK_FRIDAY    5
#define HK_SATURDAY  6
#define HK_SUNDAY    7

/**
 * The one error of TimeErrors: a value that isn't one, or a result that
 * doesn't fit.
 */
#define HK_TIME_OUT_OF_RANGE 1

/* --- Duration ------------------------------------------------------------ */

/** A span of `seconds` seconds. */
hk_status hk_duration_from_seconds(int64_t seconds, hk_duration* out);
/** A span of `milliseconds` milliseconds. */
hk_status hk_duration_from_milliseconds(int64_t milliseconds,
                                        hk_duration* out);
/** A span of `microseconds` microseconds. */
hk_status hk_duration_from_microseconds(int64_t microseconds,
                                        hk_duration* out);
/** A span of `nanoseconds` nanoseconds. */
hk_status hk_duration_from_nanoseconds(int64_t nanoseconds,
                                       hk_duration* out);

/** The whole seconds, rounded toward negative infinity. */
hk_status hk_duration_seconds(const hk_duration* self, int64_t* out);
/**
 * What `hk_duration_seconds` leaves, in nanoseconds: below a billion, also
 * for a negative span.
 */
hk_status hk_duration_subsec_nanoseconds(const hk_duration* self,
                                         uint32_t* out);
/**
 * The span in nanoseconds.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if it doesn't fit 64 bits (about 292 years
 *         either way).
 */
hk_status hk_duration_total_nanoseconds(const hk_duration* self,
                                        int64_t* out);
/**
 * The sum of two spans.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if it doesn't fit.
 */
hk_status hk_duration_checked_add(const hk_duration* self,
                                  const hk_duration* other, hk_duration* out);
/**
 * The difference of two spans, `self - other`.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if it doesn't fit.
 */
hk_status hk_duration_checked_sub(const hk_duration* self,
                                  const hk_duration* other, hk_duration* out);
/**
 * The span with its sign flipped.
 *
 * @return `HK_TIME_OUT_OF_RANGE` only for the most negative span.
 */
hk_status hk_duration_negate(const hk_duration* self, hk_duration* out);
/**
 * The span without its sign.
 *
 * @return `HK_TIME_OUT_OF_RANGE` only for the most negative span.
 */
hk_status hk_duration_abs(const hk_duration* self, hk_duration* out);
/** Whether the span is negative. */
hk_status hk_duration_is_negative(const hk_duration* self, bool* out);

/* --- Instant ------------------------------------------------------------- */

/** The current time, from the system clock. */
hk_status hk_instant_now(hk_instant* out);
/**
 * The instant `seconds` and `nanoseconds` after the epoch.
 *
 * @param seconds     May be negative.
 * @param nanoseconds Always counts forward.
 * @return `HK_TIME_OUT_OF_RANGE` if `nanoseconds` is a billion or more, or
 *         the instant is outside the range of dates.
 */
hk_status hk_instant_from_unix(int64_t seconds, uint32_t nanoseconds,
                               hk_instant* out);
/** Whole seconds since the epoch, rounded toward negative infinity. */
hk_status hk_instant_unix_seconds(const hk_instant* self, int64_t* out);
/** What `hk_instant_unix_seconds` leaves, in nanoseconds. */
hk_status hk_instant_subsec_nanoseconds(const hk_instant* self,
                                        uint32_t* out);
/**
 * The instant plus a span.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if the result is outside the range of
 *         dates.
 */
hk_status hk_instant_checked_add(const hk_instant* self,
                                 const hk_duration* duration,
                                 hk_instant* out);
/**
 * The instant minus a span.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if the result is outside the range of
 *         dates.
 */
hk_status hk_instant_checked_sub(const hk_instant* self,
                                 const hk_duration* duration,
                                 hk_instant* out);
/**
 * How much later `self` is than `earlier`: `self - earlier`.
 *
 * The result is negative if `self` is the earlier one.
 */
hk_status hk_instant_duration_since(const hk_instant* self,
                                    const hk_instant* earlier,
                                    hk_duration* out);
/** The instant's date, at UTC. */
hk_status hk_instant_utc_date(const hk_instant* self, hk_date* out);
/** The instant's time of day, at UTC. */
hk_status hk_instant_utc_time(const hk_instant* self, hk_time* out);

/* --- Date ---------------------------------------------------------------- */

/**
 * The date of `year`, `month` and `day`.
 *
 * @param year  0 is 1 BC.
 * @param month 1 to 12.
 * @param day   1 to the month's length.
 * @return `HK_TIME_OUT_OF_RANGE` for anything that isn't a date.
 */
hk_status hk_date_from_ymd(int32_t year, uint8_t month, uint8_t day,
                           hk_date* out);
/** The date `days` after 1970-01-01. */
hk_status hk_date_from_days(int32_t days, hk_date* out);
/** The days since 1970-01-01. */
hk_status hk_date_days(const hk_date* self, int32_t* out);
/** The year (0 is 1 BC). */
hk_status hk_date_year(const hk_date* self, int32_t* out);
/** The month, 1 to 12. */
hk_status hk_date_month(const hk_date* self, uint8_t* out);
/** The day of the month, 1 to 31. */
hk_status hk_date_day(const hk_date* self, uint8_t* out);
/** The day of the week, `HK_MONDAY` (1) to `HK_SUNDAY` (7). */
hk_status hk_date_day_of_week(const hk_date* self, uint8_t* out);
/** The day of the year, 1 to 366. */
hk_status hk_date_ordinal(const hk_date* self, uint16_t* out);
/**
 * The date `days` later (earlier, if negative).
 *
 * @return `HK_TIME_OUT_OF_RANGE` if the result is outside the range of
 *         dates.
 */
hk_status hk_date_add_days(const hk_date* self, int64_t days, hk_date* out);
/**
 * The date `months` later.
 *
 * It keeps the day of the month, or takes the last day of the month if the
 * month has no such day: 31 January plus one month is 28 (or 29) February.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if the result is outside the range.
 */
hk_status hk_date_add_months(const hk_date* self, int32_t months,
                             hk_date* out);
/**
 * The date `years` later, treating the day of the month as
 * `hk_date_add_months` does.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if the result is outside the range.
 */
hk_status hk_date_add_years(const hk_date* self, int32_t years, hk_date* out);
/**
 * The days from `self` until `later`: `later - self`, positive if `later` is
 * later.
 */
hk_status hk_date_days_until(const hk_date* self, const hk_date* later,
                             int64_t* out);
/** The instant at `time` on the date, in UTC. */
hk_status hk_date_at_utc(const hk_date* self, const hk_time* time,
                         hk_instant* out);
/** The instant the date begins, in UTC. */
hk_status hk_date_start_of_day_utc(const hk_date* self, hk_instant* out);

/* --- Time ---------------------------------------------------------------- */

/**
 * The time of day at `hour`, `minute` and `second`.
 *
 * @return `HK_TIME_OUT_OF_RANGE` unless hour < 24, minute < 60 and
 *         second < 60.
 */
hk_status hk_time_from_hms(uint8_t hour, uint8_t minute, uint8_t second,
                           hk_time* out);
/**
 * The time of day at `hour`, `minute`, `second` and `nanosecond`.
 *
 * @return `HK_TIME_OUT_OF_RANGE` unless hour < 24, minute < 60,
 *         second < 60 and nanosecond < 1e9.
 */
hk_status hk_time_from_hms_nano(uint8_t hour, uint8_t minute, uint8_t second,
                                uint32_t nanosecond, hk_time* out);
/**
 * The time of day `nanoseconds` after midnight.
 *
 * @return `HK_TIME_OUT_OF_RANGE` if `nanoseconds` is a day or more.
 */
hk_status hk_time_from_nanoseconds_since_midnight(uint64_t nanoseconds,
                                                  hk_time* out);
/** The hour, 0 to 23. */
hk_status hk_time_hour(const hk_time* self, uint8_t* out);
/** The minute within the hour, 0 to 59. */
hk_status hk_time_minute(const hk_time* self, uint8_t* out);
/** The second within the minute, 0 to 59. */
hk_status hk_time_second(const hk_time* self, uint8_t* out);
/** The nanosecond within the second, below a billion. */
hk_status hk_time_nanosecond(const hk_time* self, uint32_t* out);
/** The nanoseconds since midnight. */
hk_status hk_time_nanoseconds_since_midnight(const hk_time* self,
                                             uint64_t* out);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_TIME_H */
