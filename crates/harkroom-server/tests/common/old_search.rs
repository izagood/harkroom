//! 틀 DB 는 새 DB 라 312 가 검색을 새 모습(새 표의 색인·복사 끝·옛 색인 없음)으로 만들어 둔다. 옛 모습에서 출발하는 시험이 되돌려 쓴다.

/// 글이 있던 DB 에 312 가 돈 모습 — 옛 색인이 있고, 새 표는 색인도 복사도 없다. 옛 색인 문장은 001·044 와 같다.
pub async fn restore(pool: &sqlx::PgPool) {
    sqlx::raw_sql(
        "drop index message_search_body_trgm_idx, message_search_tsv_idx; \
         truncate message_search_copy; \
         create index message_search_idx on message using gin (search); \
         create index message_body_trgm_idx on message using gin (lower(body) gin_trgm_ops);",
    )
    .execute(pool)
    .await
    .unwrap();
}
