use std::mem;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::{Args, Eval};
use crate::input::{Context, Message, Options};
use crate::jsimpl::{self, JsStr, JsString};

const DAY: f64 = 86_400_000.0;
const MAX_TIME: f64 = 8.64e15;
const CYCLE: f64 = 146_097.0 * DAY; // 400 years
const MONTHS: [&str; 12] = [
	"January",
	"February",
	"March",
	"April",
	"May",
	"June",
	"July",
	"August",
	"September",
	"October",
	"November",
	"December",
];
const WEEKDAYS: [&str; 7] =
	["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const OLD_MSG: &str = "[Cannot get time, message was sent in older version]";
const OLD_PREV_MSG: &str =
	"[Cannot get time, previous message was sent in older version]";

pub(super) fn unixtime(ctx: &Context, out: &mut JsString) -> Option<Eval<'static>> {
	jsimpl::push_fixed(out, time_clip(ctx.now_msec) / 1000.0, 0.0)?;
	Some(Eval::Scratch)
}

pub(super) fn time(
	opt: &Options,
	ctx: &Context,
	args: Args,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	if args.clone().next().is_some() {
		return format(opt, ctx, args, out);
	}
	Clock::new(ctx.now_msec, &zone(ctx)).push_time(out);
	Some(Eval::Scratch)
}

pub(super) fn date(
	opt: &Options,
	ctx: &Context,
	args: Args,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	if args.clone().next().is_some() {
		return format(opt, ctx, args, out);
	}
	Clock::new(ctx.now_msec, &zone(ctx)).push_date(out);
	Some(Eval::Scratch)
}

pub(super) fn isotime(ctx: &Context, out: &mut JsString) -> Option<Eval<'static>> {
	Clock::new(ctx.now_msec, &TimeZone::UTC).push_time(out);
	Some(Eval::Scratch)
}

pub(super) fn isodate(ctx: &Context, out: &mut JsString) -> Option<Eval<'static>> {
	Clock::new(ctx.now_msec, &TimeZone::UTC).push_date(out);
	Some(Eval::Scratch)
}

pub(super) fn idleduration(ctx: &Context, out: &mut JsString) -> Option<Eval<'static>> {
	let Some(last) = ctx.chat.msgs.last() else {
		return Some(Eval::borrowed(JsStr::from_str("00:00:00")));
	};
	let Some(time) = sent_at(last) else {
		return Some(Eval::borrowed(JsStr::from_str(OLD_MSG)));
	};
	push_duration(out, time_clip(ctx.now_msec) - time);
	Some(Eval::Scratch)
}

pub(super) fn messagetime(ctx: &Context) -> Option<Eval<'_>> {
	sent_text(ctx, &ctx.time_fmt)
}

pub(super) fn messagedate(ctx: &Context) -> Option<Eval<'_>> {
	sent_text(ctx, &ctx.date_fmt)
}

// `text`: host-made locale string of this message
fn sent_text<'a>(ctx: &'a Context, text: &'a JsStr) -> Option<Eval<'a>> {
	let Some(at) = ctx.chat.current_index else {
		return Some(Eval::borrowed(JsStr::from_str("[Cannot get time]")));
	};
	// bad index: Risu throws
	let msg = ctx.chat.msgs.get(at as usize)?;
	Some(Eval::borrowed(if sent_at(msg).is_some() {
		text
	} else {
		JsStr::from_str(OLD_MSG)
	}))
}

pub(super) fn messageidleduration(
	ctx: &Context,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	let text = |s: &'static str| Some(Eval::borrowed(JsStr::from_str(s)));
	let Some(at) = ctx.chat.current_index else {
		return text("[Cannot get time]");
	};
	// bad index: Risu throws
	let msgs = ctx.chat.msgs.get(..=at as usize)?;
	let mut users = msgs.iter().rev().filter(|msg| *msg.role == *"user");
	let Some(msg) = users.next() else {
		return text("[No user message found]");
	};
	let Some(prev) = users.next() else {
		return text("[No previous user message found]");
	};
	let Some(time) = sent_at(msg) else {
		return text(OLD_MSG);
	};
	let Some(prev_time) = sent_at(prev) else {
		return text(OLD_PREV_MSG);
	};
	push_duration(out, time - prev_time);
	Some(Eval::Scratch)
}

fn format(
	opt: &Options,
	ctx: &Context,
	mut args: Args,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	let main = args.next()?;
	// Risu bug: timestamp is divided by 1000
	let unit = if opt.compat.div_timestamp { 1000.0 } else { 1.0 };
	let time = match args.next() {
		Some(arg) if !arg.is_empty() => jsimpl::to_number(arg) / unit,
		_ => 0.0,
	};
	let time = if time == 0.0 || time.is_nan() { ctx.now_msec } else { time };
	let main = main.strip_prefix(":").unwrap_or(main);
	if main.is_empty() || main.len_code_units() > 300 {
		return Some(Eval::borrowed(JsStr::from_str("")));
	}
	let zone = zone(ctx);
	let clock = Clock::new(time, &zone);
	// invalid date: `Intl` format throws
	if clock.time.is_nan() {
		return None;
	}
	let month = MONTHS[clock.month as usize - 1];
	let weekday = WEEKDAYS[clock.weekday as usize];
	let half = jsimpl::math_rem(clock.hours, 12.0);
	let (mut text, mut next, mut to) =
		(main.to_owned(), JsString::new(), JsString::new());
	let mut pass = |from: &str, fill: &dyn Fn(&mut JsString)| {
		if !text.contains(from) {
			return;
		}
		to.clear();
		fill(&mut to);
		next.clear();
		text.push_replace_all(&mut next, from, &to);
		mem::swap(&mut text, &mut next);
	};
	pass("YYYY", &|to| jsimpl::push_number(to, clock.year));
	pass("YY", &|to| {
		let mut year = JsString::new();
		jsimpl::push_number(&mut year, clock.year);
		to.push_str(year.get(2..year.len()).unwrap_or(JsStr::from_str("")));
	});
	pass("MMMM", &|to| to.push_str(month));
	pass("MMM", &|to| to.push_str(&month[..3]));
	pass("MM", &|to| push_pad2(to, clock.month));
	pass("DDDD", &|to| jsimpl::push_number(to, clock.day_of_year(&zone)));
	pass("DD", &|to| push_pad2(to, clock.day));
	pass("dddd", &|to| to.push_str(weekday));
	pass("ddd", &|to| to.push_str(&weekday[..3]));
	pass("HH", &|to| push_pad2(to, clock.hours));
	pass("hh", &|to| push_pad2(to, if half == 0.0 { 12.0 } else { half }));
	pass("mm", &|to| push_pad2(to, clock.minutes));
	pass("ss", &|to| push_pad2(to, clock.seconds));
	pass("X", &|to| jsimpl::push_number(to, (clock.time / 1000.0).floor()));
	pass("x", &|to| jsimpl::push_number(to, clock.time));
	pass("A", &|to| to.push_str(if clock.hours >= 12.0 { "PM" } else { "AM" }));
	out.push_str(&text);
	Some(Eval::Scratch)
}

struct Clock {
	time: f64,
	year: f64,
	month: f64, // 1..=12
	day: f64,
	hours: f64,
	minutes: f64,
	seconds: f64,
	weekday: f64, // 0 = Sunday
}

impl Clock {
	fn new(time: f64, zone: &TimeZone) -> Self {
		let time = time_clip(time);
		if time.is_nan() {
			let nan = f64::NAN;
			return Self {
				time,
				year: nan,
				month: nan,
				day: nan,
				hours: nan,
				minutes: nan,
				seconds: nan,
				weekday: nan,
			};
		}
		let local = time + offset(zone, time);
		let days = (local / DAY).floor();
		let ms = local - days * DAY;
		let (year, month, day) = civil_from_days(days as i64);
		Self {
			time,
			year: year as f64,
			month: month as f64,
			day: day as f64,
			hours: (ms / 3_600_000.0).floor(),
			minutes: (ms / 60_000.0).floor() % 60.0,
			seconds: (ms / 1000.0).floor() % 60.0,
			weekday: (days as i64 + 4).rem_euclid(7) as f64,
		}
	}

	fn day_of_year(&self, zone: &TimeZone) -> f64 {
		let year = self.year as i64;
		// JS: years 0..=99 mean 1900 + year
		let year = if (0..=99).contains(&year) { 1900 + year } else { year };
		let base = time_clip(year_eve(zone, year));
		((self.time - base) / DAY).floor()
	}

	fn push_time(&self, out: &mut JsString) {
		jsimpl::push_number(out, self.hours);
		out.push_str(":");
		jsimpl::push_number(out, self.minutes);
		out.push_str(":");
		jsimpl::push_number(out, self.seconds);
	}

	fn push_date(&self, out: &mut JsString) {
		jsimpl::push_number(out, self.year);
		out.push_str("-");
		jsimpl::push_number(out, self.month);
		out.push_str("-");
		jsimpl::push_number(out, self.day);
	}
}

// unknown name: UTC
fn zone(ctx: &Context) -> TimeZone {
	let name = ctx.timezone.as_str().unwrap_or("");
	TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

// local - UTC in ms, at UTC `time`
fn offset(zone: &TimeZone, time: f64) -> f64 {
	let min = Timestamp::MIN.as_millisecond() as f64;
	let max = Timestamp::MAX.as_millisecond() as f64;
	// far future: rules repeat every 400 years
	let time = match time > max {
		true => time - ((time - max) / CYCLE).ceil() * CYCLE,
		false => time.max(min),
	};
	let at = Timestamp::from_millisecond(time as i64).expect("in range");
	f64::from(zone.to_offset(at).seconds()) * 1000.0
}

// UTC ms of `new Date(year, 0, 0)`
fn year_eve(zone: &TimeZone, year: i64) -> f64 {
	let year = year - 1;
	// far future: same fold as `offset`
	let cycles = if year > 9000 { (year - 8601) / 400 } else { 0 };
	let date =
		i16::try_from(year - cycles * 400).ok().and_then(|y| Date::new(y, 12, 31).ok());
	let at = date.and_then(|d| zone.to_ambiguous_timestamp(d.into()).compatible().ok());
	match at {
		Some(at) => at.as_millisecond() as f64 + cycles as f64 * CYCLE,
		// far past: one fixed offset
		None => {
			let local = days_from_civil(year, 12, 31) as f64 * DAY;
			local - offset(zone, local)
		}
	}
}

fn time_clip(time: f64) -> f64 {
	if time.abs() <= MAX_TIME { time.trunc() + 0.0 } else { f64::NAN }
}

fn sent_at(msg: &Message) -> Option<f64> {
	msg.time.filter(|time| *time != 0.0 && !time.is_nan())
}

fn push_duration(out: &mut JsString, duration: f64) {
	let seconds = (duration / 1000.0).floor();
	let minutes = (seconds / 60.0).floor();
	let hours = (minutes / 60.0).floor();
	jsimpl::push_number(out, hours);
	out.push_str(":");
	push_pad2(out, jsimpl::math_rem(minutes, 60.0));
	out.push_str(":");
	push_pad2(out, jsimpl::math_rem(seconds, 60.0));
}

fn push_pad2(out: &mut JsString, x: f64) {
	if (0.0..10.0).contains(&x) {
		out.push_str("0");
	}
	jsimpl::push_number(out, x);
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
	let z = days + 719_468;
	let era = z.div_euclid(146_097);
	let doe = z.rem_euclid(146_097);
	let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let day = doy - (153 * mp + 2) / 5 + 1;
	let month = if mp < 10 { mp + 3 } else { mp - 9 };
	(yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
	let year = year - i64::from(month <= 2);
	let era = year.div_euclid(400);
	let yoe = year - era * 400;
	let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
	era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
