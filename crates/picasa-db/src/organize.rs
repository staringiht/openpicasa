//! 收藏 / 标签 / 说明等用户整理字段读写（从 `lib.rs` 拆出）。

use super::*;

// ============================================================ 收藏 / 标签 / 说明 (v7)
//
// 数据边界（产品定义）：只写应用数据库，不写照片文件 / IPTC / XMP。

impl Db {
    /// 设置 / 取消一批照片的收藏。批量走一个事务：多选 1000 张也是一次落盘。
    pub fn set_starred(&self, photo_ids: &[i64], on: bool) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare("UPDATE photos SET starred = ?1 WHERE id = ?2")?;
            for id in photo_ids {
                st.execute(rusqlite::params![if on { 1 } else { 0 }, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 给一批照片打分（0–5）。`0` 表示清除评分（`21` S15「点已选中的同一颗 = 清零」）。
    ///
    /// 只写应用库，不碰照片文件。越界值夹到 0–5，不做静默截断之外的额外动作。
    pub fn set_rating(&self, photo_ids: &[i64], rating: i64) -> Result<()> {
        let r = rating.clamp(0, 5);
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare("UPDATE photos SET rating = ?1 WHERE id = ?2")?;
            for id in photo_ids {
                st.execute(rusqlite::params![r, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 给一批照片置/清旗标。只写应用库，不碰照片文件。
    pub fn set_flag(&self, photo_ids: &[i64], on: bool) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare("UPDATE photos SET flag = ?1 WHERE id = ?2")?;
            for id in photo_ids {
                st.execute(rusqlite::params![if on { 1 } else { 0 }, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 读一批照片现在的评分/旗标（打完后刷新界面用，避免整页重查）。
    pub fn rating_flag_of(&self, photo_id: i64) -> Result<(i64, bool)> {
        let mut st = self
            .conn
            .prepare("SELECT COALESCE(rating, 0), COALESCE(flag, 0) FROM photos WHERE id = ?1")?;
        let row = st.query_row(rusqlite::params![photo_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0))
        })?;
        Ok(row)
    }

    /// 给一批照片打一个标签（幂等：已有的不会重复插）。
    pub fn add_tag(&self, photo_ids: &[i64], label: &str) -> Result<()> {
        let label = label.trim();
        if label.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st =
                tx.prepare("INSERT OR IGNORE INTO tags(photo_id, label) VALUES (?1, ?2)")?;
            for id in photo_ids {
                st.execute(rusqlite::params![id, label])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 从一批照片上摘掉一个标签。
    pub fn remove_tag(&self, photo_ids: &[i64], label: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare("DELETE FROM tags WHERE photo_id = ?1 AND label = ?2")?;
            for id in photo_ids {
                st.execute(rusqlite::params![id, label])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 一批照片各自的标签（多选面板展示用）。只查命中的 id。
    pub fn tags_of(&self, photo_id: i64) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT label FROM tags WHERE photo_id = ?1 ORDER BY label")?;
        let rows = st.query_map([photo_id], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 全库标签清单（筛选面板用）：标签名 + 用它多少次，按次数降序。
    pub fn all_tags(&self) -> Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare(
            "SELECT label, COUNT(*) AS n FROM tags GROUP BY label ORDER BY n DESC, label",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 当前视图范围内的标签计数（M4.3 `IDX-22` P1 的「本视图 N」）。
    ///
    /// 与 [`Db::all_tags`] 的区别只在**范围**：这里只数落在 `folder_ids` 里、
    /// 且 root 未被关闭的照片（与栅格同一 `active_root_clause` 口径）——
    /// 左栏两个数字必须是「同一批照片」的两种切法，否则用户会看到
    /// 「全库 12、本视图 5、可网格只画出 3 张」这种三方对不上的局面。
    ///
    /// `folder_ids` 为 `None` 表示全库（此时结果与 `all_tags` 的集合一致，
    /// 只是排序不同、且不含 0 计数）。
    pub fn tag_counts_visible(&self, folder_ids: Option<&[i64]>) -> Result<Vec<(String, i64)>> {
        // 两条路径，按「要不要触到 folders / roots」分流。
        //
        // ⚠️ 这里去掉过 `COUNT(DISTINCT t.photo_id)`：`tags` 的主键是
        // `(photo_id, label)`，一行 tag 只对应一张照片，`COUNT(*)` 与
        // 「有几张照片带这个标签」严格等价。旧写法的 DISTINCT 让 SQLite 必须
        // 建临时去重结构，25 万张 / 35 万行 tag 实测 171 ms，换成 `COUNT(*)` 后
        // 降到几十毫秒——**这不是「差不多」的差别，是能不能进 25 ms 预算的差别**。
        //
        // 全库口径（`folder_ids == None`）且所有根都可见时，可见性条件恒真，
        // 直接在主键覆盖索引上做一次分组即可；否则才 join photos / folders。
        let all_roots_visible = self
            .conn
            .query_row("SELECT COUNT(*) FROM roots WHERE state <> 0", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n == 0)
            .unwrap_or(false);
        if folder_ids.is_none() && all_roots_visible {
            let mut st = self
                .conn
                .prepare("SELECT label, COUNT(*) AS n FROM tags GROUP BY label ORDER BY label")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            return Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?);
        }

        // 通用路径：从 photos 驱动（`idx_photos_folder_taken` 或主键扫描），
        // 再按 `tags` 主键回查——比「先扫全部 tag 行再逐行判可见」省掉大量回表。
        let mut sql = String::from(
            "SELECT t.label, COUNT(*) AS n \
             FROM photos p \
             JOIN tags t ON t.photo_id = p.id \
             JOIN folders f ON f.id = p.folder_id",
        );
        if let Some(w) = self.build_scope(folder_ids, true) {
            sql.push_str(&w);
        }
        sql.push_str(" GROUP BY t.label ORDER BY t.label");
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 写说明（一张照片一段；空串 = 删除说明行，不留空壳）。
    pub fn set_caption(&self, photo_id: i64, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            self.conn
                .execute("DELETE FROM captions WHERE photo_id = ?1", [photo_id])?;
        } else {
            self.conn.execute(
                "INSERT INTO captions(photo_id, text) VALUES (?1, ?2)
                 ON CONFLICT(photo_id) DO UPDATE SET text = excluded.text",
                rusqlite::params![photo_id, text],
            )?;
        }
        Ok(())
    }

    /// 读说明。没有说明行 = 空串。
    pub fn caption_of(&self, photo_id: i64) -> Result<String> {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT text FROM captions WHERE photo_id = ?1",
                [photo_id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        Ok(v.unwrap_or_default())
    }

    /// 筛选：只收藏。返回收藏的 photo_id 集合（查询侧用它拼 IN 子句太重，
    /// 直接返回 id 让调用方走 `photos_page` 的 folder_ids 通道不合适——
    /// 这里提供独立分页查询，见 `starred_page`）。
    pub fn starred_ids(&self) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM photos WHERE starred = 1 ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 筛选：打某标签的照片 id。
    pub fn ids_with_tag(&self, label: &str) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT photo_id FROM tags WHERE label = ?1 ORDER BY photo_id")?;
        let rows = st.query_map([label], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// M4.2 `M42-UI-06`：一次查库拿到「选中集里每张照片各自的标签」。
    ///
    /// 批量标签浮层算三态时，M4.1 的写法是**对每个标签各查一次**
    /// `ids_with_tag`（O(标签数) 次查库、且每帧重复）。这里改成一条
    /// `IN (...)` 把整个选中集的 `tags` 行一次取回，在内存里按 photo_id 聚合，
    /// 查库次数与标签数量无关（始终 1 次；选中集为空时 0 次）。
    ///
    /// 约束：只查 `tags` 关联表、不读原图、不新增表、不改 schema（R-M42-2）。
    pub fn tags_for_ids(&self, photo_ids: &[i64]) -> Result<HashMap<i64, Vec<String>>> {
        let mut out: HashMap<i64, Vec<String>> = HashMap::new();
        // 选中集为空必须短路：否则会拼出 `IN ()` 触发 SQL 语法错误
        // （与 build_scope :1568 的 `folder_ids == Some(&[])` 同类边界）。
        if photo_ids.is_empty() {
            return Ok(out);
        }
        let holes = std::iter::repeat_n("?", photo_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT photo_id, label FROM tags WHERE photo_id IN ({holes}) ORDER BY photo_id, label"
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(photo_ids.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, label) = row?;
            out.entry(id).or_default().push(label);
        }
        Ok(out)
    }
}
