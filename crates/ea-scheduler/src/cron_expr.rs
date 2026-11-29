use std::collections::BTreeSet;

use chrono::{Datelike, Local, TimeZone, Timelike};

/// Standard 5-field POSIX Cron expression: `<min> <hour> <dom> <month> <dow>`.
#[derive(Debug, Clone)]
pub struct CronExpr {
    minutes: BTreeSet<u32>,
    hours: BTreeSet<u32>,
    days_of_month: BTreeSet<u32>,
    months: BTreeSet<u32>,
    days_of_week: BTreeSet<u32>,
    dom_wildcard: bool,
    dow_wildcard: bool,
}

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(format!(
                "cron expression must have 5 fields (<min> <hour> <dom> <month> <dow>), got {}",
                parts.len()
            ));
        }

        let minutes = parse_field(parts[0], 0, 59, false)?;
        let hours = parse_field(parts[1], 0, 23, false)?;
        let dom_wildcard = parts[2] == "*";
        let days_of_month = parse_field(parts[2], 1, 31, false)?;
        let months = parse_field(parts[3], 1, 12, false)?;
        let dow_wildcard = parts[4] == "*";
        let days_of_week = parse_field(parts[4], 0, 7, true)?;

        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_wildcard,
            dow_wildcard,
        })
    }

    /// Computes the next local timestamp (in epoch milliseconds) strictly after `from_ms`.
    pub fn next_after(&self, from_ms: i64) -> Result<i64, String> {
        let base_secs = (from_ms / 1000) + 60;
        let aligned_secs = base_secs - (base_secs.rem_euclid(60));
        let mut dt = Local
            .timestamp_opt(aligned_secs, 0)
            .single()
            .ok_or_else(|| "invalid timestamp for cron evaluation".to_string())?;

        // Scan up to 366 days (527,040 minutes)
        for _ in 0..527_040 {
            let m = dt.minute();
            let h = dt.hour();
            let dom = dt.day();
            let mon = dt.month();
            let dow = dt.weekday().num_days_from_sunday(); // 0=Sun..6=Sat

            let day_matches = if self.dom_wildcard && self.dow_wildcard {
                true
            } else if self.dom_wildcard {
                self.days_of_week.contains(&dow)
            } else if self.dow_wildcard {
                self.days_of_month.contains(&dom)
            } else {
                self.days_of_month.contains(&dom) || self.days_of_week.contains(&dow)
            };

            if self.months.contains(&mon)
                && self.hours.contains(&h)
                && self.minutes.contains(&m)
                && day_matches
            {
                return Ok(dt.timestamp_millis());
            }

            dt += chrono::Duration::minutes(1);
        }

        Err("cron expression did not match any date within 366 days".to_string())
    }
}

fn parse_field(raw: &str, min: u32, max: u32, is_dow: bool) -> Result<BTreeSet<u32>, String> {
    let mut set = BTreeSet::new();
    for segment in raw.split(',') {
        let seg = segment.trim();
        if seg.is_empty() {
            return Err(format!("empty cron segment in `{raw}`"));
        }

        let (range_part, step) = if let Some((l, r)) = seg.split_once('/') {
            let s: u32 = r
                .parse()
                .map_err(|_| format!("invalid cron step `{r}` in `{raw}`"))?;
            if s == 0 {
                return Err("cron step cannot be 0".to_string());
            }
            (l, s)
        } else {
            (seg, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let va = parse_num(a, is_dow)?;
            let vb = parse_num(b, is_dow)?;
            if va > vb || va < min || vb > max {
                return Err(format!("invalid cron range `{range_part}`"));
            }
            (va, vb)
        } else {
            let v = parse_num(range_part, is_dow)?;
            if v < min || v > max {
                return Err(format!("cron value {v} out of range [{min}, {max}]"));
            }
            if step > 1 { (v, max) } else { (v, v) }
        };

        let mut cur = start;
        while cur <= end {
            let normalized = if is_dow && cur == 7 { 0 } else { cur };
            set.insert(normalized);
            cur = cur.saturating_add(step);
        }
    }
    if set.is_empty() {
        return Err(format!("cron field `{raw}` resolved to empty set"));
    }
    Ok(set)
}

fn parse_num(tok: &str, is_dow: bool) -> Result<u32, String> {
    if is_dow {
        match tok.to_ascii_lowercase().as_str() {
            "sun" => return Ok(0),
            "mon" => return Ok(1),
            "tue" => return Ok(2),
            "wed" => return Ok(3),
            "thu" => return Ok(4),
            "fri" => return Ok(5),
            "sat" => return Ok(6),
            _ => {}
        }
    }
    tok.parse::<u32>()
        .map_err(|_| format!("invalid cron token `{tok}`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_5_mins_and_weekday_930() {
        let c1 = CronExpr::parse("*/5 * * * *").unwrap();
        let base = Local.with_ymd_and_hms(2026, 11, 29, 10, 2, 15).unwrap();
        let next = c1.next_after(base.timestamp_millis()).unwrap();
        let next_dt = Local.timestamp_millis_opt(next).unwrap();
        assert_eq!(next_dt.hour(), 10);
        assert_eq!(next_dt.minute(), 5);

        let c2 = CronExpr::parse("30 9 * * 1-5").unwrap();
        // 2026-11-29 is Sunday -> next weekday 09:30 is Monday 2026-11-30
        let next2 = c2.next_after(base.timestamp_millis()).unwrap();
        let next2_dt = Local.timestamp_millis_opt(next2).unwrap();
        assert_eq!(next2_dt.day(), 30);
        assert_eq!(next2_dt.hour(), 9);
        assert_eq!(next2_dt.minute(), 30);

        assert!(CronExpr::parse("bad cron").is_err());
    }
}
