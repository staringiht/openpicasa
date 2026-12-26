//! 热力图时间分桶与日期计算（从 `hig_library.rs` 拆出）。

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeatBucketKind {
    Day,
    Xun,
    Month,
    Quarter,
}

impl HeatBucketKind {
    fn noun(self) -> &'static str {
        match self {
            Self::Day => "日",
            Self::Xun => "旬",
            Self::Month => "月",
            Self::Quarter => "季度",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Day => "按日",
            Self::Xun => "按旬",
            Self::Month => "按月",
            Self::Quarter => "按季度",
        }
    }
}

pub(super) fn heat_month_index(d: NaiveDate) -> i64 {
    d.year() as i64 * 12 + d.month0() as i64
}

pub(super) fn heat_xun_index(d: NaiveDate) -> i64 {
    heat_month_index(d) * 3 + ((d.day() - 1) / 10) as i64
}

pub(super) fn heat_quarter_index(d: NaiveDate) -> i64 {
    d.year() as i64 * 4 + (d.month0() / 3) as i64
}

pub(super) fn heat_bucket_ordinal(d: NaiveDate, kind: HeatBucketKind) -> i64 {
    match kind {
        HeatBucketKind::Day => d.num_days_from_ce() as i64,
        HeatBucketKind::Xun => heat_xun_index(d),
        HeatBucketKind::Month => heat_month_index(d),
        HeatBucketKind::Quarter => heat_quarter_index(d),
    }
}

pub(super) fn heat_date_from_month_index(idx: i64) -> Option<NaiveDate> {
    let year = idx.div_euclid(12) as i32;
    let month = (idx.rem_euclid(12) + 1) as u32;
    NaiveDate::from_ymd_opt(year, month, 1)
}

pub(super) fn heat_date_from_ordinal(ord: i64, kind: HeatBucketKind) -> Option<NaiveDate> {
    match kind {
        HeatBucketKind::Day => NaiveDate::from_num_days_from_ce_opt(ord as i32),
        HeatBucketKind::Xun => {
            let month_idx = ord.div_euclid(3);
            let xun = ord.rem_euclid(3) as u32;
            heat_date_from_month_index(month_idx)?.with_day(1 + xun * 10)
        }
        HeatBucketKind::Month => heat_date_from_month_index(ord),
        HeatBucketKind::Quarter => {
            let year = ord.div_euclid(4) as i32;
            let month = (ord.rem_euclid(4) * 3 + 1) as u32;
            NaiveDate::from_ymd_opt(year, month, 1)
        }
    }
}

/// 某个日期所在桶的 [开始日期, 下一桶开始日期)（日期均为本地日历日）。
pub(super) fn heat_bucket_range(d: NaiveDate, kind: HeatBucketKind) -> (NaiveDate, NaiveDate) {
    let start = heat_date_from_ordinal(heat_bucket_ordinal(d, kind), kind).unwrap_or(d);
    let next = heat_date_from_ordinal(heat_bucket_ordinal(d, kind) + 1, kind)
        .or_else(|| start.succ_opt())
        .unwrap_or(start);
    (start, next)
}

/// 覆盖 [min_date, max_date] 所需的桶数。
pub(super) fn heat_bucket_span(min_date: NaiveDate, max_date: NaiveDate, kind: HeatBucketKind) -> i64 {
    let a = heat_bucket_ordinal(heat_bucket_range(min_date, kind).0, kind);
    let b = heat_bucket_ordinal(heat_bucket_range(max_date, kind).0, kind);
    (b - a + 1).max(1)
}

/// 选能装下全部照片日期的最细粒度；均超过 98 格时退回季度。
pub(super) fn heat_pick_kind(min_date: NaiveDate, max_date: NaiveDate) -> HeatBucketKind {
    for kind in [
        HeatBucketKind::Day,
        HeatBucketKind::Xun,
        HeatBucketKind::Month,
    ] {
        if heat_bucket_span(min_date, max_date, kind) <= 98 {
            return kind;
        }
    }
    HeatBucketKind::Quarter
}

pub(super) fn heat_bucket_tooltip(start: NaiveDate, end_excl: NaiveDate, kind: HeatBucketKind, count: u64) -> String {
    let last = end_excl.pred_opt().unwrap_or(start);
    let label = match kind {
        HeatBucketKind::Day => start.format("%Y-%m-%d").to_string(),
        HeatBucketKind::Xun => format!(
            "{} ～ {}",
            start.format("%Y-%m-%d"),
            last.format("%Y-%m-%d")
        ),
        HeatBucketKind::Month => start.format("%Y-%m").to_string(),
        HeatBucketKind::Quarter => format!("{} Q{}", start.year(), (start.month() - 1) / 3 + 1),
    };
    format!("{label} · {count} 张（点击按此{}筛选）", kind.noun())
}

pub(super) fn compact_count(n: u64) -> String {
    if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}
