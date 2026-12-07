use chrono::{
    DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime,
    SecondsFormat, TimeZone, Timelike, Utc,
};

use crate::core::error::{CraftoriaError, Result};

/// Supported schedule timezone configurations (`FR-F1-001`: UTC, Local, or explicit fixed offset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleTimezone {
    Utc,
    Local,
    Fixed(FixedOffset),
}

impl ScheduleTimezone {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("UTC")
            || trimmed.eq_ignore_ascii_case("Z")
        {
            return Ok(Self::Utc);
        }
        if trimmed.eq_ignore_ascii_case("local") {
            return Ok(Self::Local);
        }
        let offset_str = trimmed
            .strip_prefix("UTC")
            .or_else(|| trimmed.strip_prefix("utc"))
            .unwrap_or(trimmed);
        if let Some(offset) = parse_fixed_offset(offset_str) {
            return Ok(Self::Fixed(offset));
        }
        Err(CraftoriaError::validation_field(
            "INVALID_TIMEZONE",
            "timezone",
            "expected 'UTC', 'Local', or a fixed offset like '+07:00' or '-05:00'",
            format!("invalid timezone '{raw}'"),
        ))
    }
}

fn parse_fixed_offset(s: &str) -> Option<FixedOffset> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let sign = match bytes[0] {
        b'+' => 1i32,
        b'-' => -1i32,
        _ => return None,
    };
    let rest = &s[1..];
    let (hours, mins) = if let Some((h, m)) = rest.split_once(':') {
        (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?)
    } else if rest.len() == 4 {
        (
            rest[..2].parse::<i32>().ok()?,
            rest[2..].parse::<i32>().ok()?,
        )
    } else if rest.len() == 1 || rest.len() == 2 {
        (rest.parse::<i32>().ok()?, 0)
    } else {
        return None;
    };

    if !(0..=23).contains(&hours) || !(0..=59).contains(&mins) {
        return None;
    }
    let total_secs = sign * (hours * 3600 + mins * 60);
    FixedOffset::east_opt(total_secs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CronField {
    allowed: Vec<bool>,
    is_wildcard: bool,
    min: u32,
}

impl CronField {
    fn matches(&self, val: u32) -> bool {
        val >= self.min && self.allowed.get(val as usize).copied().unwrap_or(false)
    }
}

/// Standard 5-field cron schedule (`minute hour day_of_month month day_of_week`) + macros.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    raw: String,
    minutes: CronField,
    hours: CronField,
    dom: CronField,
    months: CronField,
    dow: CronField,
}

impl CronSchedule {
    pub fn parse(expr: &str) -> Result<Self> {
        let trimmed = expr.trim();
        let expanded = match trimmed.to_ascii_lowercase().as_str() {
            "@yearly" | "@annually" => "0 0 1 1 *",
            "@monthly" => "0 0 1 * *",
            "@weekly" => "0 0 * * 0",
            "@daily" | "@midnight" => "0 0 * * *",
            "@hourly" => "0 * * * *",
            _ => trimmed,
        };

        let parts: Vec<&str> = expanded.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(CraftoriaError::validation_field(
                "INVALID_CRON_EXPRESSION",
                "cron_expr",
                "cron expression must contain exactly 5 fields (minute hour day_of_month month day_of_week) or a standard @macro",
                format!("invalid cron expression '{expr}'"),
            ));
        }

        let minutes = parse_field(parts[0], 0, 59, false, "minute")?;
        let hours = parse_field(parts[1], 0, 23, false, "hour")?;
        let dom = parse_field(parts[2], 1, 31, false, "day_of_month")?;
        let months = parse_field(parts[3], 1, 12, true, "month")?;
        let dow = parse_dow_field(parts[4])?;

        // Ensure at least one calendar month/day combination can actually exist (e.g. reject Feb 30/31).
        if !dom.is_wildcard && !has_possible_calendar_day(&dom, &months) {
            return Err(CraftoriaError::validation_field(
                "INVALID_CRON_EXPRESSION",
                "cron_expr",
                "specified day_of_month and month combination never occurs on the calendar",
                format!("impossible cron calendar date in '{expr}'"),
            ));
        }

        Ok(Self {
            raw: trimmed.to_string(),
            minutes,
            hours,
            dom,
            months,
            dow,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Compute the next scheduled UTC timestamp strictly after `after_utc`.
    pub fn next_run_after(
        &self,
        after_utc: DateTime<Utc>,
        tz: ScheduleTimezone,
    ) -> Result<DateTime<Utc>> {
        match tz {
            ScheduleTimezone::Utc => self.next_in_tz(after_utc, &Utc),
            ScheduleTimezone::Local => self.next_in_tz(after_utc, &Local),
            ScheduleTimezone::Fixed(offset) => self.next_in_tz(after_utc, &offset),
        }
    }

    pub fn next_run_after_iso(
        &self,
        after_utc: DateTime<Utc>,
        tz: ScheduleTimezone,
    ) -> Result<String> {
        let dt = self.next_run_after(after_utc, tz)?;
        Ok(dt.to_rfc3339_opts(SecondsFormat::Millis, true))
    }

    fn next_in_tz<Tz: TimeZone>(&self, after_utc: DateTime<Utc>, tz: &Tz) -> Result<DateTime<Utc>> {
        let start_local = (after_utc + Duration::minutes(1)).with_timezone(tz);
        let mut date = start_local.date_naive();
        let mut hour = start_local.hour();
        let mut minute = start_local.minute();
        let max_date = date + Duration::days(366 * 8);

        while date <= max_date {
            if !self.months.matches(date.month()) {
                // Jump cleanly to the first day of the next month.
                date = next_month_first_day(date);
                hour = 0;
                minute = 0;
                continue;
            }

            if !self.matches_day(date) {
                date = date
                    .succ_opt()
                    .ok_or_else(|| CraftoriaError::Internal("cron date overflow".to_string()))?;
                hour = 0;
                minute = 0;
                continue;
            }

            let mut found_time = None;
            for h in hour..24 {
                if !self.hours.matches(h) {
                    minute = 0;
                    continue;
                }
                for m in minute..60 {
                    if self.minutes.matches(m) {
                        found_time = NaiveTime::from_hms_opt(h, m, 0);
                        break;
                    }
                }
                if found_time.is_some() {
                    break;
                }
                minute = 0;
            }

            if let Some(t) = found_time {
                let naive = NaiveDateTime::new(date, t);
                if let Some(resolved) = tz.from_local_datetime(&naive).earliest() {
                    let utc_dt = resolved.with_timezone(&Utc);
                    if utc_dt > after_utc {
                        return Ok(utc_dt);
                    }
                }
            }

            date = date
                .succ_opt()
                .ok_or_else(|| CraftoriaError::Internal("cron date overflow".to_string()))?;
            hour = 0;
            minute = 0;
        }

        Err(CraftoriaError::validation_field(
            "INVALID_CRON_EXPRESSION",
            "cron_expr",
            "no matching run time found within 8 years",
            "cron expression does not match any upcoming timestamp",
        ))
    }

    fn matches_day(&self, date: NaiveDate) -> bool {
        let dom_match = self.dom.matches(date.day());
        let dow_num = date.weekday().num_days_from_sunday();
        let dow_match = self.dow.matches(dow_num);
        match (self.dom.is_wildcard, self.dow.is_wildcard) {
            (true, true) => true,
            (false, true) => dom_match,
            (true, false) => dow_match,
            // Standard Vixie cron: if both day_of_month and day_of_week are restricted, match either.
            (false, false) => dom_match || dow_match,
        }
    }
}

fn next_month_first_day(date: NaiveDate) -> NaiveDate {
    let (y, m) = if date.month() == 12 {
        (date.year() + 1, 1)
    } else {
        (date.year(), date.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(date + Duration::days(31))
}

fn has_possible_calendar_day(dom: &CronField, months: &CronField) -> bool {
    const MAX_DAYS: [u32; 13] = [0, 31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    for m in 1..=12u32 {
        if !months.matches(m) {
            continue;
        }
        for d in 1..=MAX_DAYS[m as usize] {
            if dom.matches(d) {
                return true;
            }
        }
    }
    false
}

fn parse_field(
    raw: &str,
    min: u32,
    max: u32,
    allow_month_names: bool,
    field_name: &str,
) -> Result<CronField> {
    let mut allowed = vec![false; (max as usize) + 1];
    let is_wildcard = raw == "*";

    for segment in raw.split(',') {
        if segment.is_empty() {
            return Err(cron_err(field_name, raw));
        }
        let (range_part, step) = if let Some((l, r)) = segment.split_once('/') {
            let s = r.parse::<u32>().map_err(|_| cron_err(field_name, raw))?;
            if s == 0 || s > max {
                return Err(cron_err(field_name, raw));
            }
            (l, s)
        } else {
            (segment, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_atom(a, min, max, allow_month_names, false, field_name, raw)?;
            let sb = parse_atom(b, min, max, allow_month_names, false, field_name, raw)?;
            if sa > sb {
                return Err(cron_err(field_name, raw));
            }
            (sa, sb)
        } else {
            let v = parse_atom(
                range_part,
                min,
                max,
                allow_month_names,
                false,
                field_name,
                raw,
            )?;
            let end = if segment.contains('/') { max } else { v };
            (v, end)
        };

        let mut cur = start;
        while cur <= end {
            allowed[cur as usize] = true;
            cur = cur.saturating_add(step);
            if step == 0 {
                break;
            }
        }
    }

    Ok(CronField {
        allowed,
        is_wildcard,
        min,
    })
}

fn parse_dow_field(raw: &str) -> Result<CronField> {
    let mut allowed = vec![false; 7];
    let is_wildcard = raw == "*";

    for segment in raw.split(',') {
        if segment.is_empty() {
            return Err(cron_err("day_of_week", raw));
        }
        let (range_part, step) = if let Some((l, r)) = segment.split_once('/') {
            let s = r.parse::<u32>().map_err(|_| cron_err("day_of_week", raw))?;
            if s == 0 || s > 7 {
                return Err(cron_err("day_of_week", raw));
            }
            (l, s)
        } else {
            (segment, 1)
        };

        let (start, end) = if range_part == "*" {
            (0, 6)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_atom(a, 0, 7, false, true, "day_of_week", raw)?;
            let sb = parse_atom(b, 0, 7, false, true, "day_of_week", raw)?;
            if sa > sb {
                return Err(cron_err("day_of_week", raw));
            }
            (sa, sb)
        } else {
            let v = parse_atom(range_part, 0, 7, false, true, "day_of_week", raw)?;
            let normalized = if v == 7 { 0 } else { v };
            let end = if segment.contains('/') { 6 } else { normalized };
            (normalized, end)
        };

        let mut cur = start;
        while cur <= end {
            let idx = if cur == 7 { 0 } else { cur };
            allowed[idx as usize] = true;
            cur = cur.saturating_add(step);
        }
    }

    Ok(CronField {
        allowed,
        is_wildcard,
        min: 0,
    })
}

fn parse_atom(
    token: &str,
    min: u32,
    max: u32,
    allow_month_names: bool,
    allow_dow_names: bool,
    field_name: &str,
    raw: &str,
) -> Result<u32> {
    if let Ok(num) = token.parse::<u32>() {
        if (min..=max).contains(&num) {
            return Ok(num);
        }
        return Err(cron_err(field_name, raw));
    }

    let lower = token.to_ascii_lowercase();
    if allow_month_names {
        let m = match lower.as_str() {
            "jan" => Some(1),
            "feb" => Some(2),
            "mar" => Some(3),
            "apr" => Some(4),
            "may" => Some(5),
            "jun" => Some(6),
            "jul" => Some(7),
            "aug" => Some(8),
            "sep" => Some(9),
            "oct" => Some(10),
            "nov" => Some(11),
            "dec" => Some(12),
            _ => None,
        };
        if let Some(val) = m {
            return Ok(val);
        }
    }
    if allow_dow_names {
        let d = match lower.as_str() {
            "sun" => Some(0),
            "mon" => Some(1),
            "tue" => Some(2),
            "wed" => Some(3),
            "thu" => Some(4),
            "fri" => Some(5),
            "sat" => Some(6),
            _ => None,
        };
        if let Some(val) = d {
            return Ok(val);
        }
    }

    Err(cron_err(field_name, raw))
}

fn cron_err(field_name: &str, raw: &str) -> CraftoriaError {
    CraftoriaError::validation_field(
        "INVALID_CRON_EXPRESSION",
        "cron_expr",
        format!("invalid {field_name} value '{raw}'"),
        format!("invalid cron expression field '{field_name}'"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_expressions_macros_and_computes_next_runs() {
        let sched = CronSchedule::parse("15 9 * * 1-5").expect("valid weekday cron");
        // 2026-11-27 is Friday
        let fri_morning = DateTime::parse_from_rfc3339("2026-11-27T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next = sched
            .next_run_after(fri_morning, ScheduleTimezone::Utc)
            .unwrap();
        assert_eq!(next.to_rfc3339(), "2026-11-27T09:15:00+00:00");

        // Next after Friday 09:15 skips Saturday & Sunday -> Monday 2026-11-30 09:15
        let next_mon = sched.next_run_after(next, ScheduleTimezone::Utc).unwrap();
        assert_eq!(next_mon.to_rfc3339(), "2026-11-30T09:15:00+00:00");

        // Named months/weekdays and macros
        let daily = CronSchedule::parse("@daily").expect("@daily macro");
        let after = daily
            .next_run_after(fri_morning, ScheduleTimezone::Utc)
            .unwrap();
        assert_eq!(after.to_rfc3339(), "2026-11-28T00:00:00+00:00");

        let named = CronSchedule::parse("30 14 15 jan,nov mon,sun").expect("named fields");
        let after_named = named
            .next_run_after(fri_morning, ScheduleTimezone::Utc)
            .unwrap();
        assert!(after_named > fri_morning);
    }

    #[test]
    fn timezone_offset_shifts_utc_execution_time() {
        let sched = CronSchedule::parse("0 9 * * *").unwrap();
        let tz = ScheduleTimezone::parse("+07:00").unwrap();
        let base = DateTime::parse_from_rfc3339("2026-11-27T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let next = sched.next_run_after(base, tz).unwrap();
        // 09:00+07:00 == 02:00Z
        assert_eq!(next.to_rfc3339(), "2026-11-27T02:00:00+00:00");
    }

    #[test]
    fn ac_f1_002_rejects_invalid_cron_expressions_and_timezones() {
        for bad in [
            "",
            "* * *",
            "* * * * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * 32 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "10-5 * * * *",
            "0 0 31 2 *",
            "not a cron",
        ] {
            let err = CronSchedule::parse(bad).unwrap_err();
            assert_eq!(err.error_code(), "INVALID_CRON_EXPRESSION", "expr={bad}");
        }

        let tz_err = ScheduleTimezone::parse("Invalid/Zone").unwrap_err();
        assert_eq!(tz_err.error_code(), "INVALID_TIMEZONE");
    }
}
