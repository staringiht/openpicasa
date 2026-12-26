//! 设置表键值读写（从 `lib.rs` 拆出）。

use super::*;

impl Db {
    // ---------------------------------------------------------------- settings

    /// 读一个设置项的**值**。`None` 的两个来源（行不存在 / 值是 SQL NULL）在这里
    /// 被合并——想让它们可区分时用 [`Db::setting_row_present`]。
    ///
    /// 为什么不给 `get(key) -> String` 加默认值：`grid_cell_px` 的 NULL 就是
    /// 「用默认刻度」这个语义，归一成某个具体数字后，「用户拖过滑块又拖回来」
    /// 与「从没拖过」就分不出来了。
    pub fn setting_raw(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// 这一行设置**存在吗**（值可能是 NULL）。
    ///
    /// 存在的意义：迁移会预置 `grid_cell_px = NULL`（`07-A` §6）。若只看
    /// [`Db::setting_raw`]，预置成功的库与「v6 迁移没跑」的库长得一模一样，
    /// 于是「设置页读不到默认刻度」这类缺陷会被误诊成读取方的问题。
    pub fn setting_row_present(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM settings WHERE key = ?1", params![key], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .is_some())
    }

    /// `settings.grid_cell_px`（`07-A` ZOOM-06）。`None` = 用默认刻度。
    pub fn grid_cell_px(&self) -> Result<Option<i64>> {
        self.setting_i64("grid_cell_px")
    }

    /// `settings.recurse_subfolders`（`07-A` §6 预置为 `"0"`）。
    pub fn recurse_subfolders(&self) -> Result<bool> {
        self.setting_bool("recurse_subfolders", false)
    }

    /// 写 `settings.recurse_subfolders`。
    pub fn set_recurse_subfolders(&self, on: bool) -> Result<()> {
        self.set_setting_raw("recurse_subfolders", Some(if on { "1" } else { "0" }))
    }

    /// 写 `settings.grid_cell_px`。
    pub fn set_grid_cell_px(&self, px: i64) -> Result<()> {
        self.set_setting_raw("grid_cell_px", Some(&px.to_string()))
    }

    /// 整数设置项。`None` = 用默认值（行不存在或值为 NULL 都算）。
    pub fn setting_i64(&self, key: &str) -> Result<Option<i64>> {
        Ok(self
            .setting_raw(key)?
            .and_then(|v| v.trim().parse::<i64>().ok()))
    }

    /// 布尔设置项（`"1"` / `"0"`）。认不出的值按 `fallback` 处理而不是报错：
    /// 设置项坏掉不该让应用起不来。
    pub fn setting_bool(&self, key: &str, fallback: bool) -> Result<bool> {
        Ok(match self.setting_raw(key)?.as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => fallback,
        })
    }

    /// 写一个设置项（`None` 写成 SQL NULL）。
    pub fn set_setting_raw(&self, key: &str, value: Option<&str>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}
