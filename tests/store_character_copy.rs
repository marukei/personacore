//! **キャラクターを複製する**の永続化の検証
//! （[ADR-0068](../docs/adr/0068-a-character-is-copied-to-start-over.md) / 作業単位 A-25 / marukei/personacore#80）。
//!
//! ここで固定するのは主に次の点:
//!
//!   * **写すのは利用者が書いた設定だけ**（ADR-0068 §決定2 の表）。表示名・人物の定義・出力形式の指示・
//!     尺度・変容のモード・軸の発見の枠・返答の長さの目安・性格値（いまの値）・属性（いまの値）。
//!   * **会話から育ったものは1行も写さない。** 表ごとに数え、数える表の集合を `sqlite_master` と突き合わせる
//!     （表を足したら赤くなって「その表は写すのか」を決めることになる）。
//!   * **属性は既存の書き込み経路を通る**（ADR-0028 §決定5 / ADR-0068 §決定4）——
//!     新しいキャラクターの属性の履歴は、複製で入れた値の追加だけから始まる。
//!   * **元のキャラクターの行は1行も変わらない**（DB の全部の表を、複製の前後で突き合わせる）。
//!   * **途中で失敗したら、新しいキャラクターは1行も残らない**（1つのトランザクション）。
//!   * 元がしまわれていても複製でき、新しいキャラクターはしまわれていない。
//!
//! # ⚠ フィクスチャの値は、どれも既定と違う
//!
//! 写し忘れた欄は既定の値で作られる。**既定と同じ値を元に入れておくと、写し忘れが緑を通る**
//! （CLAUDE.md「見張り番の書き方」）。尺度は `fixture_scale()`（7。既定は 10）、
//! 走らせ方は `on`（既定は未設定）、枠は 3（既定は 0）、目安は 120〜340（既定は未設定）、
//! 形式指示も入れる（既定は未設定）。
//!
//! # ⚠ 選ぶ対象を端に置かない
//!
//! 3体（`akane` / `aoi` / `yuzu`）並べて、**真ん中の `aoi` を複製する。**

use personacore::domain::{
    AttributeKey, AttributeSet, AttributeValue, AxisDiscoverySlots, CharacterAttribute,
    CharacterId, CharacterUpdate, DisplayName, FieldUpdate, Handle, OutputFormat, Persona,
    ResponseLength, StatAlloc, StatAxis, StatDriftMode, Subject,
};
use personacore::store::{CharacterSettings, Store, StoreError};
use sqlx::Row;
use tempfile::TempDir;

mod common;

use common::{
    fixture_scale, insert_character_attribute_ignoring_checks, insert_stat_alloc_directly,
    insert_stat_alloc_ignoring_checks,
};

/// 一時ディレクトリ上に新規 DB を作り、マイグレーション適用済みの `Store` を返す。
async fn setup() -> (TempDir, Store) {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作成できること");
    let store = Store::connect(dir.path().join("personacore.sqlite"))
        .await
        .expect("接続とマイグレーション適用が成功すること");
    (dir, store)
}

fn name(raw: &str) -> Handle {
    Handle::parse(raw).expect("テストで使う識別子は正当であること")
}

fn display(raw: &str) -> DisplayName {
    DisplayName::parse(raw).expect("テストで使う表示名は正当であること")
}

/// 隣のキャラクター（**既定のまま**作る。元と値を分けるため）。
async fn create_plain(store: &Store, handle: &str) -> CharacterId {
    store
        .create_character(
            &name(handle),
            &display("隣"),
            &Persona::parse("隣の部屋の住人。").expect("正当なペルソナ"),
            None,
            fixture_scale(),
        )
        .await
        .expect("キャラクターを作成できること")
}

/// 元の性格値。**値 0 の軸も入れる**（0 の軸を落とす写し方を見張る / ADR-0027 §決定4 の向きの話ではなく、行を落とさないこと）。
fn source_allocs() -> Vec<StatAlloc> {
    let scale = fixture_scale();
    [("好奇心", 5), ("照れ屋", 0), ("慎重", 2)]
        .into_iter()
        .map(|(axis, value)| StatAlloc {
            axis: StatAxis::parse(axis).expect("正当な軸名"),
            value: scale.value(value).expect("尺度の中"),
        })
        .collect()
}

/// 元の属性。**両方の主語を入れる**（主語を落とす写し方を見張る）。
fn source_attributes() -> AttributeSet {
    AttributeSet::parse(
        [
            (Subject::User, "呼び方", "先輩"),
            (Subject::Character, "好物", "紅茶"),
            (Subject::Character, "口癖", "ふむ"),
        ]
        .into_iter()
        .map(|(subject, key, value)| CharacterAttribute {
            subject,
            key: AttributeKey::parse(key).expect("正当なキー"),
            value: AttributeValue::parse(value).expect("正当な値"),
        })
        .collect(),
    )
    .expect("正当な属性の集合")
}

/// **元のキャラクターを、全部の欄に既定と違う値を入れて作る**（モジュールの doc の ⚠）。
async fn create_source(store: &Store, handle: &str) -> CharacterId {
    let id = store
        .create_character_with_settings(
            &name(handle),
            &display("葵"),
            &Persona::parse("静かな図書館の司書。本の話になると早口になる。")
                .expect("正当なペルソナ"),
            Some(&OutputFormat::parse("台詞は「」で囲む。").expect("正当な形式指示")),
            fixture_scale(),
            CharacterSettings {
                stat_drift_mode: Some(StatDriftMode::On),
                response_length: Some(ResponseLength::parse(120, 340).expect("正当な目安")),
            },
        )
        .await
        .expect("元のキャラクターを作成できること");
    store
        .update_character(
            &name(handle),
            &CharacterUpdate {
                axis_discovery_slots: Some(AxisDiscoverySlots::parse(3).expect("正当な枠の数")),
                ..CharacterUpdate::default()
            },
        )
        .await
        .expect("枠を開けられること");
    store
        .replace_stat_allocs(id, &source_allocs())
        .await
        .expect("性格値を置けること");
    store
        .replace_character_attributes(id, &source_attributes())
        .await
        .expect("属性を置けること");
    id
}

/// **会話から育つものを、写さない表の全部に置く**（`tests/store_character_archive.rs` の `populate` と同じ形）。
///
/// `store` に書き口の無い表（要約・挿絵・外見）もあるので、直接の INSERT で置く。
async fn populate_grown_rows(store: &Store, character: CharacterId) {
    let pool = store.pool();
    let id = character.get();
    let exec = |sql: &'static str| sqlx::query(sql);

    exec("INSERT INTO character_appearance (character_id, fixed_tags) VALUES (?, 'tags')")
        .bind(id)
        .execute(pool)
        .await
        .expect("character_appearance");
    exec("INSERT INTO stat_drift_charge (character_id, axis, charge) VALUES (?, '好奇心', 0.5)")
        .bind(id)
        .execute(pool)
        .await
        .expect("stat_drift_charge");

    let session: i64 =
        sqlx::query_scalar("INSERT INTO session (character_id) VALUES (?) RETURNING id")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("session");
    let message: i64 = sqlx::query_scalar(
        "INSERT INTO message (session_id, role, raw_content) VALUES (?, 'user', 'こんにちは') RETURNING id",
    )
    .bind(session)
    .fetch_one(pool)
    .await
    .expect("message");
    exec("INSERT INTO summary (session_id, upto_message_id, content) VALUES (?, ?, '要約')")
        .bind(session)
        .bind(message)
        .execute(pool)
        .await
        .expect("summary");
    exec("INSERT INTO generated_image (session_id, message_id, positive_prompt, negative_prompt, seed, checkpoint, file_path) \
          VALUES (?, ?, 'p', 'n', 1, 'c', 'image.png')")
        .bind(session)
        .bind(message)
        .execute(pool)
        .await
        .expect("generated_image");
    // **返答の印**（ADR-0071 §決定2 / 作業単位 A-29a）。**複製には写さない**（会話を写さないので、付く相手が無い）。
    let reply: i64 = sqlx::query_scalar(
        "INSERT INTO message (session_id, role, raw_content) VALUES (?, 'assistant', '「やあ」') RETURNING id",
    )
    .bind(session)
    .fetch_one(pool)
    .await
    .expect("message（返答）");
    exec("INSERT INTO message_mark (message_id, session_id, kind) VALUES (?, ?, 'good')")
        .bind(reply)
        .bind(session)
        .execute(pool)
        .await
        .expect("message_mark");
    exec("INSERT INTO stat_drift_vote (character_id, session_id, axis, delta) VALUES (?, ?, '好奇心', 'up')")
        .bind(id)
        .bind(session)
        .execute(pool)
        .await
        .expect("stat_drift_vote");

    let newer: i64 = sqlx::query_scalar(
        "INSERT INTO memory (character_id, subject, content) VALUES (?, 'user', '猫が好き') RETURNING id",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("memory");
    exec("INSERT INTO memory (character_id, subject, content, superseded_by) VALUES (?, 'user', '犬が好き', ?)")
        .bind(id)
        .bind(newer)
        .execute(pool)
        .await
        .expect("memory（上書きされた側）");

    let candidate: i64 = sqlx::query_scalar(
        "INSERT INTO stat_axis_candidate (character_id, name, source_memory_id) VALUES (?, '猫好き', ?) RETURNING id",
    )
    .bind(id)
    .bind(newer)
    .fetch_one(pool)
    .await
    .expect("stat_axis_candidate");
    exec("INSERT INTO stat_axis_candidate_transition (candidate_id, state) VALUES (?, 'trial')")
        .bind(candidate)
        .execute(pool)
        .await
        .expect("stat_axis_candidate_transition");
    exec("INSERT INTO stat_axis_trial_vote (candidate_id, session_id, vote) VALUES (?, ?, 'up')")
        .bind(candidate)
        .bind(session)
        .execute(pool)
        .await
        .expect("stat_axis_trial_vote");
    exec("INSERT INTO stat_axis_discovery_attempt (character_id, through_memory_id, outcome) VALUES (?, ?, 'proposed')")
        .bind(id)
        .bind(newer)
        .execute(pool)
        .await
        .expect("stat_axis_discovery_attempt");

    let agreement: i64 = sqlx::query_scalar(
        "INSERT INTO character_agreement (character_id, content, kind, keeper, state, source_session_id) \
         VALUES (?, '毎朝挨拶する', 'promise', 'both', 'active', ?) RETURNING id",
    )
    .bind(id)
    .bind(session)
    .fetch_one(pool)
    .await
    .expect("character_agreement");
    exec(
        "INSERT INTO agreement_transition (agreement_id, before, after) VALUES (?, NULL, 'active')",
    )
    .bind(agreement)
    .execute(pool)
    .await
    .expect("agreement_transition");
}

/// 元とその隣を作り、元に会話から育つものを置く。返すのは元の id。
///
/// # ⚠ 後ろの隣（`yuzu`）にも性格値と属性を置く —— rowid の端に元を置かない
///
/// SQLite は rowid を「いまの最大 + 1」で振る。元の行がその表の最後の行だと、
/// 元の行を消して同じ値で入れ直したとき**同じ rowid が振り直され**、写し取り（`dump`）が
/// 前と同じ文字列になる（実測: `the_dump_tells_a_row_reinserted_with_the_same_values_apart` が
/// この行が無いと赤）。後ろに隣の行を置けば、入れ直した行の rowid は隣より後ろへ動く。
async fn arrange(store: &Store) -> CharacterId {
    create_plain(store, "akane").await;
    let source = create_source(store, "aoi").await;
    let neighbour = create_plain(store, "yuzu").await;
    let scale = fixture_scale();
    store
        .replace_stat_allocs(
            neighbour,
            &[StatAlloc {
                axis: StatAxis::parse("社交").expect("正当な軸名"),
                value: scale.value(1).expect("尺度の中"),
            }],
        )
        .await
        .expect("隣の性格値を置けること");
    store
        .replace_character_attributes(
            neighbour,
            &AttributeSet::parse(vec![CharacterAttribute {
                subject: Subject::Character,
                key: AttributeKey::parse("部屋").expect("正当なキー"),
                value: AttributeValue::parse("二階").expect("正当な値"),
            }])
            .expect("正当な属性の集合"),
        )
        .await
        .expect("隣の属性を置けること");
    populate_grown_rows(store, source).await;
    source
}

// ======================================================================
// 写すもの・写さないもの
// ======================================================================

/// **写すのは設定だけ。** 新しいキャラクターの欄・性格値・属性は元と同じで、
/// 会話から育つものは表ごとに1行も無い。
#[tokio::test]
async fn a_copy_takes_every_setting_and_nothing_that_grew_from_conversations() {
    let (_dir, store) = setup().await;
    assert_owned_rows_cover_every_table(&store).await;
    let source_id = arrange(&store).await;
    for (table, count) in owned_counts(&store, source_id).await {
        assert!(count > 0, "前提: 元の行が {table} に1行以上あること");
    }

    let copied_id = store
        .copy_character(&name("aoi"), &name("aoi-v2"), None)
        .await
        .expect("複製できること");
    assert_ne!(copied_id, source_id, "新しい行であること");

    let source = store
        .find_character_by_handle(&name("aoi"))
        .await
        .expect("読めること")
        .expect("元があること");
    let copied = store
        .find_character_by_handle(&name("aoi-v2"))
        .await
        .expect("読めること")
        .expect("複製があること");

    assert_eq!(copied.id, copied_id, "返した id は新しい行のもの");
    assert_eq!(copied.handle, name("aoi-v2"));
    // **欄ごとに見る**（どの欄を写し忘れたかが赤の行で分かるように）。
    assert_eq!(copied.display_name, source.display_name, "表示名");
    assert_eq!(copied.base_persona, source.base_persona, "人物の定義");
    assert_eq!(
        copied.output_format_instruction, source.output_format_instruction,
        "出力形式の指示"
    );
    assert_eq!(copied.stat_scale, source.stat_scale, "尺度");
    assert_eq!(
        copied.stat_drift_mode, source.stat_drift_mode,
        "変容のモード"
    );
    assert_eq!(
        copied.axis_discovery_slots, source.axis_discovery_slots,
        "軸の発見の枠"
    );
    assert_eq!(
        copied.response_length, source.response_length,
        "返答の長さの目安"
    );
    assert_eq!(copied.archived_at, None, "しまわれていない");

    assert_eq!(
        store
            .stat_allocs(copied_id)
            .await
            .expect("性格値を読めること"),
        source_allocs(),
        "性格値はいまの値（軸・値・並び）を写す"
    );
    assert_eq!(
        store
            .character_attributes(copied_id)
            .await
            .expect("属性を読めること"),
        source_attributes().as_slice().to_vec(),
        "属性はいまの値（主語・キー・値・並び）を写す"
    );

    // **写さない表は1行も無い。写す表は元と同じ数（属性の履歴は複製で入れた分だけ）。**
    let attributes = i64::try_from(source_attributes().len()).expect("小さい数");
    let axes = i64::try_from(source_allocs().len()).expect("小さい数");
    for (table, count) in owned_counts(&store, copied_id).await {
        let expected = match table {
            "character" => 1,
            "stat_alloc" => axes,
            "character_attribute" | "attribute_revision" => attributes,
            _ => 0,
        };
        assert_eq!(count, expected, "新しいキャラクターの {table} の行の数");
    }
}

/// **属性は既存の書き込み経路を通る**（ADR-0028 §決定5 / ADR-0068 §決定4）。
///
/// 経路を通れば、新しいキャラクターの属性の履歴は「無かった → 複製の値」の追加だけになる。
/// 投影へ直に写すと履歴が0件になり、ここが赤くなる。**元の履歴は写らない**
/// （元には置き換えの履歴に加えて、直接入れた1行がある）。
#[tokio::test]
async fn the_attributes_go_through_the_one_writer_and_their_history_starts_at_the_copy() {
    let (_dir, store) = setup().await;
    let source_id = arrange(&store).await;
    // 元の履歴を、複製の値とは違う形で1行増やしておく（写れば数が合わなくなる）。
    sqlx::query(
        "INSERT INTO attribute_revision (character_id, subject, key, before, after) \
         VALUES (?, 'character', '好物', '珈琲', '紅茶')",
    )
    .bind(source_id.get())
    .execute(store.pool())
    .await
    .expect("元の履歴を足せること");
    let source_revisions = store
        .count_attribute_revisions(source_id)
        .await
        .expect("数えられること");

    let copied_id = store
        .copy_character(&name("aoi"), &name("aoi-v2"), None)
        .await
        .expect("複製できること");

    let mut revisions: Vec<(Subject, String, Option<String>, Option<String>)> = store
        .attribute_revisions(copied_id, 100)
        .await
        .expect("履歴を読めること")
        .into_iter()
        .map(|revision| {
            (
                revision.subject(),
                revision.key().as_str().to_owned(),
                revision.before().map(|value| value.as_str().to_owned()),
                revision.after().map(|value| value.as_str().to_owned()),
            )
        })
        .collect();
    revisions.sort_by_key(|revision| revision.1.clone());
    let mut expected: Vec<(Subject, String, Option<String>, Option<String>)> = source_attributes()
        .as_slice()
        .iter()
        .map(|attribute| {
            (
                attribute.subject,
                attribute.key.as_str().to_owned(),
                None,
                Some(attribute.value.as_str().to_owned()),
            )
        })
        .collect();
    expected.sort_by_key(|revision| revision.1.clone());
    assert_eq!(
        revisions, expected,
        "新しいキャラクターの履歴は、複製で入れた値の追加だけ"
    );
    assert_eq!(
        store
            .count_attribute_revisions(source_id)
            .await
            .expect("数えられること"),
        source_revisions,
        "元の履歴は増えも減りもしない"
    );
}

/// **表示名だけは本文で変えられる**（ADR-0068 §決定1）。元の表示名は変わらない。
#[tokio::test]
async fn the_display_name_can_be_replaced_while_copying() {
    let (_dir, store) = setup().await;
    arrange(&store).await;

    store
        .copy_character(&name("aoi"), &name("aoi-v2"), Some(&display("碧")))
        .await
        .expect("複製できること");

    let copied = store
        .find_character_by_handle(&name("aoi-v2"))
        .await
        .expect("読めること")
        .expect("複製があること");
    assert_eq!(copied.display_name, display("碧"));
    let source = store
        .find_character_by_handle(&name("aoi"))
        .await
        .expect("読めること")
        .expect("元があること");
    assert_eq!(source.display_name, display("葵"), "元の表示名は変わらない");
}

/// **元のキャラクターの行は1行も変わらない。** DB の全部の表を、複製の前後で突き合わせる。
///
/// 前にあった行は全部そのまま残り、増えたのは新しいキャラクターの行（写す表の分）だけ。
#[tokio::test]
async fn copying_changes_no_row_that_existed_before() {
    let (_dir, store) = setup().await;
    let source_id = arrange(&store).await;
    // **前提: 元の行が、その表の rowid の端に居ないこと**（`arrange` の ⚠）。
    // 端に居ると、元を同じ値で消して入れ直したときに同じ rowid が振り直され、下の比較が緑を通る。
    assert_source_rows_are_not_last(&store, source_id).await;
    let before = dump(&store).await;

    let copied_id = store
        .copy_character(&name("aoi"), &name("aoi-v2"), None)
        .await
        .expect("複製できること");
    let after = dump(&store).await;

    let mut added = Vec::new();
    for ((table, rows_before), (table_after, rows_after)) in before.iter().zip(&after) {
        assert_eq!(table, table_after, "表の並びは同じ");
        // **前の並びが、後の並びの先頭とそのまま一致する**（包含では足りない）。
        // 写し取りは rowid も綴るので、同じ値で消して入れ直した行（rowid が後ろへ動く）も、
        // 並びが入れ替わった行もここで赤くなる。包含だと、どちらも「同じ行がある」で緑を通る。
        assert!(
            rows_after.len() >= rows_before.len(),
            "{table} の行が減った: 前 {} 行 / 後 {} 行",
            rows_before.len(),
            rows_after.len()
        );
        assert_eq!(
            &rows_after[..rows_before.len()],
            rows_before.as_slice(),
            "{table} の前からあった行が変わった／消えた／入れ直された（先頭が前の並びと一致しない）"
        );
        let new_rows = rows_after.len() - rows_before.len();
        if new_rows > 0 {
            added.push((table.clone(), new_rows));
        }
    }
    let attributes = source_attributes().len();
    let mut expected = vec![
        ("attribute_revision".to_owned(), attributes),
        ("character".to_owned(), 1),
        ("character_attribute".to_owned(), attributes),
        ("stat_alloc".to_owned(), source_allocs().len()),
    ];
    expected.sort();
    added.sort();
    assert_eq!(added, expected, "増えたのは新しいキャラクターの行だけ");
    assert!(
        copied_id.get() > source_id.get(),
        "前提: 新しい行は後ろに入る"
    );
}

/// **元の性格値・属性の行が、その表の rowid の最後に居ないこと**（入れ直しを rowid で見分ける前提）。
///
/// 元の行の `max(rowid)` が表全体の `max(rowid)` より小さいことを、`stat_alloc` と `character_attribute` の
/// 両方で確かめる。表の名前は文字列連結せず、リテラルの SQL を並べる。
async fn assert_source_rows_are_not_last(store: &Store, source: CharacterId) {
    for (table, of_source, of_table) in [
        (
            "stat_alloc",
            "SELECT max(rowid) FROM stat_alloc WHERE character_id = ?",
            "SELECT max(rowid) FROM stat_alloc",
        ),
        (
            "character_attribute",
            "SELECT max(rowid) FROM character_attribute WHERE character_id = ?",
            "SELECT max(rowid) FROM character_attribute",
        ),
    ] {
        let source_max: Option<i64> = sqlx::query_scalar(of_source)
            .bind(source.get())
            .fetch_one(store.pool())
            .await
            .unwrap_or_else(|err| panic!("{table} の元の rowid を読めること: {err}"));
        let table_max: Option<i64> = sqlx::query_scalar(of_table)
            .fetch_one(store.pool())
            .await
            .unwrap_or_else(|err| panic!("{table} の rowid を読めること: {err}"));
        let (Some(source_max), Some(table_max)) = (source_max, table_max) else {
            panic!("前提: {table} に元の行があること");
        };
        assert!(
            source_max < table_max,
            "前提: {table} で元の行が rowid の最後に居ないこと（元 {source_max} / 表 {table_max}）。\
             最後に居ると、同じ値での入れ直しが同じ rowid になって見分けられない（`arrange` の ⚠）"
        );
    }
}

/// **しまわれた元からも複製でき、新しいキャラクターはしまわれていない**（ADR-0068 §決定1）。
/// 元はしまわれたまま。
#[tokio::test]
async fn a_put_away_character_can_be_copied_and_the_copy_is_not_put_away() {
    let (_dir, store) = setup().await;
    arrange(&store).await;
    store
        .update_character(
            &name("aoi"),
            &CharacterUpdate {
                archived: Some(true),
                ..CharacterUpdate::default()
            },
        )
        .await
        .expect("しまえること");

    store
        .copy_character(&name("aoi"), &name("aoi-v2"), None)
        .await
        .expect("しまわれた元からも複製できること");

    let copied = store
        .find_character_by_handle(&name("aoi-v2"))
        .await
        .expect("読めること")
        .expect("複製があること");
    assert_eq!(
        copied.archived_at, None,
        "新しいキャラクターはしまわれていない"
    );
    let source = store
        .find_character_by_handle(&name("aoi"))
        .await
        .expect("読めること")
        .expect("元があること");
    assert!(source.archived_at.is_some(), "元はしまわれたまま");
}

// ======================================================================
// 断る・途中で失敗する
// ======================================================================

/// **元が無ければ `UnknownCharacter`。** 1行も増えない。
#[tokio::test]
async fn copying_an_unknown_character_is_refused_and_writes_nothing() {
    let (_dir, store) = setup().await;
    arrange(&store).await;
    let before = dump(&store).await;

    let err = store
        .copy_character(&name("nobody"), &name("aoi-v2"), None)
        .await
        .expect_err("元が無ければ断ること");
    assert!(
        matches!(err, StoreError::UnknownCharacter),
        "理由は「元が無い」: {err:?}"
    );
    assert_eq!(dump(&store).await, before, "1行も変わらない");
}

/// **新しい識別子が既にあれば UNIQUE 違反**（入口が 409 にする）。**どの表にも1行も増えない。**
///
/// 既にある相手は**元の両隣と、元自身の識別子**の3つを全部試す。
#[tokio::test]
async fn copying_onto_a_handle_that_is_taken_is_refused_and_writes_nothing() {
    let (_dir, store) = setup().await;
    arrange(&store).await;
    let before = dump(&store).await;

    for taken in ["akane", "aoi", "yuzu"] {
        let err = store
            .copy_character(&name("aoi"), &name(taken), None)
            .await
            .expect_err("既にある識別子へは複製できないこと");
        assert!(
            err.is_unique_violation(),
            "理由は識別子の重複（{taken}）: {err:?}"
        );
        assert_eq!(dump(&store).await, before, "1行も変わらない（{taken}）");
    }
}

/// **途中で失敗したら、新しいキャラクターは1行も残らない**（1つのトランザクション）。
///
/// 失敗は**キャラクターの行を書いた後**で起こす —— 性格値の行を書くとき・属性の投影を書くときの2か所。
/// 起こし方は、新しいキャラクターの行にだけ当たる `RAISE(ABORT)` のトリガ（テストの中だけで作る）。
/// 元の行には当たらないことを、トリガを置いたまま元の置き換えが通ることで先に確かめる。
#[tokio::test]
async fn a_failure_after_the_character_row_is_written_leaves_nothing_behind() {
    for (table, trigger) in [
        (
            "stat_alloc",
            "CREATE TRIGGER copy_fails BEFORE INSERT ON stat_alloc \
             WHEN NEW.character_id > 3 BEGIN SELECT RAISE(ABORT, 'copy fails'); END",
        ),
        (
            "character_attribute",
            "CREATE TRIGGER copy_fails BEFORE INSERT ON character_attribute \
             WHEN NEW.character_id > 3 BEGIN SELECT RAISE(ABORT, 'copy fails'); END",
        ),
    ] {
        let (_dir, store) = setup().await;
        let source_id = arrange(&store).await;
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT max(id) FROM character")
                .fetch_one(store.pool())
                .await
                .expect("数えられること"),
            3,
            "前提: トリガの境（3）が、いまの最大の id であること"
        );
        sqlx::query(trigger)
            .execute(store.pool())
            .await
            .expect("トリガを置けること");
        // 対照: 元（id 3 以下）の置き換えには当たらない。
        store
            .replace_stat_allocs(source_id, &source_allocs())
            .await
            .expect("元の性格値の置き換えはトリガに当たらないこと");
        store
            .replace_character_attributes(source_id, &source_attributes())
            .await
            .expect("元の属性の置き換えはトリガに当たらないこと");
        let before = dump(&store).await;

        let err = store
            .copy_character(&name("aoi"), &name("aoi-v2"), None)
            .await
            .expect_err("途中で失敗すること");
        assert!(
            matches!(err, StoreError::Query(_)),
            "失敗は書き込みの失敗（{table}）: {err:?}"
        );
        assert_eq!(
            dump(&store).await,
            before,
            "{table} で失敗したとき、どの表にも1行も残らない"
        );
        assert!(
            store
                .find_character_by_handle(&name("aoi-v2"))
                .await
                .expect("読めること")
                .is_none(),
            "新しいキャラクターは無い（{table}）"
        );
    }
}

/// 元に置く**読めない値**（ADR-0068 §決定4。DB を直接編集して壊した形）。
#[derive(Debug, Clone, Copy)]
enum Broken {
    /// 尺度（7）を超える性格値。素の INSERT で入る（尺度と値を結ぶ CHECK は無い）。
    StatBeyondScale,
    /// 負の性格値（CHECK を外して入れる）。
    StatNegative,
    /// 空白だけの軸名（CHECK を外して入れる）。
    StatBlankAxis,
    /// 上限（12 文字）を超える属性のキー（CHECK を外して入れる）。
    AttributeOverLongKey,
    /// 想定外の主語の属性（CHECK を外して入れる）。
    AttributeUnknownSubject,
    /// 上限（20 文字）を超える属性の値（CHECK を外して入れる）。
    AttributeOverLongValue,
}

impl Broken {
    const ALL: [Self; 6] = [
        Self::StatBeyondScale,
        Self::StatNegative,
        Self::StatBlankAxis,
        Self::AttributeOverLongKey,
        Self::AttributeUnknownSubject,
        Self::AttributeOverLongValue,
    ];

    /// 元（`character`）にその1行を置く。
    async fn plant(self, store: &Store, character: CharacterId) {
        let id = character.get();
        match self {
            Self::StatBeyondScale => insert_stat_alloc_directly(store, id, "大胆", 99).await,
            Self::StatNegative => insert_stat_alloc_ignoring_checks(store, id, "大胆", -1).await,
            Self::StatBlankAxis => insert_stat_alloc_ignoring_checks(store, id, "   ", 1).await,
            Self::AttributeOverLongKey => {
                insert_character_attribute_ignoring_checks(
                    store,
                    id,
                    "character",
                    &"鍵".repeat(13),
                    "紅茶",
                )
                .await;
            }
            Self::AttributeUnknownSubject => {
                insert_character_attribute_ignoring_checks(store, id, "narrator", "趣味", "読書")
                    .await;
            }
            Self::AttributeOverLongValue => {
                insert_character_attribute_ignoring_checks(
                    store,
                    id,
                    "character",
                    "趣味",
                    &"本".repeat(21),
                )
                .await;
            }
        }
    }
}

/// **元が読めなければ `InvalidStoredValue` で止まり、1行も変わらない**（ADR-0068 §決定4）。
///
/// 読めない値を黙って落として写すと（`.unwrap_or_default()` 等）、元と違う設定のキャラクターが
/// 成功の顔で作られる。性格値と属性の両方を、壊し方を変えて全部試す。
#[tokio::test]
async fn an_unreadable_source_stops_the_copy_and_writes_nothing() {
    for broken in Broken::ALL {
        let (_dir, store) = setup().await;
        let source_id = arrange(&store).await;
        broken.plant(&store, source_id).await;
        let before = dump(&store).await;

        let err = store
            .copy_character(&name("aoi"), &name("aoi-v2"), None)
            .await
            .expect_err("元が読めなければ複製しないこと");
        assert!(
            matches!(err, StoreError::InvalidStoredValue),
            "理由は「元が読めない」（{broken:?}）: {err:?}"
        );
        assert_eq!(dump(&store).await, before, "1行も変わらない（{broken:?}）");
    }
}

/// **元の属性に、正規化すると同じになるキーが同じ主語で重なっていたら `InvalidStoredValue`**（ADR-0068 §決定4）。
///
/// スキーマの主キーは生のキーの綴りなので、`"好物"` と `" 好物"` は同居できる（素の INSERT で入る）。
/// 読みは両方を `"好物"` に正規化するので、そのまま写すと新しい側の主キーの違反になり、
/// 入口が 409 `character_already_exists`（新しい識別子が既にある）と読み違える。読んだ段階で止める。
///
/// **対照: 主語が違えば重なりではない**（同じキーを `user` と `character` が持つのは正当）ので、複製できる。
#[tokio::test]
async fn attribute_keys_that_collide_after_normalising_stop_the_copy() {
    let (_dir, store) = setup().await;
    let source_id = arrange(&store).await;
    // 元の属性の「好物」は character の側にある（`source_attributes`）。同じ主語で重ねる。
    sqlx::query(
        "INSERT INTO character_attribute (character_id, subject, key, value) \
         VALUES (?, 'character', ' 好物', '珈琲')",
    )
    .bind(source_id.get())
    .execute(store.pool())
    .await
    .expect("前提: 生の綴りが違えばスキーマは通すこと");
    let before = dump(&store).await;

    let err = store
        .copy_character(&name("aoi"), &name("aoi-v2"), None)
        .await
        .expect_err("重なったキーを持つ元は複製しないこと");
    assert!(
        !err.is_unique_violation(),
        "主キーの違反のまま返さない（入口が 409 に読み違える）: {err:?}"
    );
    assert!(
        matches!(err, StoreError::InvalidStoredValue),
        "理由は「元が読めない」: {err:?}"
    );
    assert_eq!(dump(&store).await, before, "1行も変わらない");

    // 対照: 主語が違う同じキー（user の「好物」）は重なりではない。
    let (_dir, store) = setup().await;
    let source_id = arrange(&store).await;
    sqlx::query(
        "INSERT INTO character_attribute (character_id, subject, key, value) \
         VALUES (?, 'user', ' 好物', '珈琲')",
    )
    .bind(source_id.get())
    .execute(store.pool())
    .await
    .expect("前提: 主語が違う行は入ること");
    let copied = store
        .copy_character(&name("aoi"), &name("aoi-v2"), None)
        .await
        .expect("主語が違えば複製できること");
    assert_eq!(
        store
            .character_attributes(copied)
            .await
            .expect("読めること")
            .len(),
        source_attributes().len() + 1,
        "主語の違う同じキーも写る"
    );
}

// ======================================================================
// 行を数える・写し取る
// ======================================================================

/// **そのキャラクターのものである行の数**を、表ごとに数える文（`(表, 文)`。表の名前順）。
///
/// `tests/store_character_archive.rs` の `OWNED_ROWS` と同じ形。表の名前はバインドできないので、
/// **文字列を連結せずリテラルの SQL を並べる。**
const OWNED_ROWS: [(&str, &str); 19] = [
    (
        "agreement_transition",
        "SELECT count(*) FROM agreement_transition \
         JOIN character_agreement ON character_agreement.id = agreement_transition.agreement_id \
         WHERE character_agreement.character_id = ?",
    ),
    (
        "attribute_revision",
        "SELECT count(*) FROM attribute_revision WHERE character_id = ?",
    ),
    ("character", "SELECT count(*) FROM character WHERE id = ?"),
    (
        "character_agreement",
        "SELECT count(*) FROM character_agreement WHERE character_id = ?",
    ),
    (
        "character_appearance",
        "SELECT count(*) FROM character_appearance WHERE character_id = ?",
    ),
    (
        "character_attribute",
        "SELECT count(*) FROM character_attribute WHERE character_id = ?",
    ),
    (
        "generated_image",
        "SELECT count(*) FROM generated_image \
         JOIN session ON session.id = generated_image.session_id WHERE session.character_id = ?",
    ),
    (
        "memory",
        "SELECT count(*) FROM memory WHERE character_id = ?",
    ),
    (
        "message",
        "SELECT count(*) FROM message \
         JOIN session ON session.id = message.session_id WHERE session.character_id = ?",
    ),
    // **返答の印は写さない**（ADR-0071 §決定2 / 作業単位 A-29a）。
    (
        "message_mark",
        "SELECT count(*) FROM message_mark \
         JOIN session ON session.id = message_mark.session_id WHERE session.character_id = ?",
    ),
    (
        "session",
        "SELECT count(*) FROM session WHERE character_id = ?",
    ),
    (
        "stat_alloc",
        "SELECT count(*) FROM stat_alloc WHERE character_id = ?",
    ),
    (
        "stat_axis_candidate",
        "SELECT count(*) FROM stat_axis_candidate WHERE character_id = ?",
    ),
    (
        "stat_axis_candidate_transition",
        "SELECT count(*) FROM stat_axis_candidate_transition \
         JOIN stat_axis_candidate ON stat_axis_candidate.id = stat_axis_candidate_transition.candidate_id \
         WHERE stat_axis_candidate.character_id = ?",
    ),
    (
        "stat_axis_discovery_attempt",
        "SELECT count(*) FROM stat_axis_discovery_attempt WHERE character_id = ?",
    ),
    (
        "stat_axis_trial_vote",
        "SELECT count(*) FROM stat_axis_trial_vote \
         JOIN stat_axis_candidate ON stat_axis_candidate.id = stat_axis_trial_vote.candidate_id \
         WHERE stat_axis_candidate.character_id = ?",
    ),
    (
        "stat_drift_charge",
        "SELECT count(*) FROM stat_drift_charge WHERE character_id = ?",
    ),
    (
        "stat_drift_vote",
        "SELECT count(*) FROM stat_drift_vote WHERE character_id = ?",
    ),
    (
        "summary",
        "SELECT count(*) FROM summary \
         JOIN session ON session.id = summary.session_id WHERE session.character_id = ?",
    ),
];

/// 表ごとの「そのキャラクターの行の数」（[`OWNED_ROWS`] の順）。
async fn owned_counts(store: &Store, character: CharacterId) -> Vec<(&'static str, i64)> {
    let mut counts = Vec::with_capacity(OWNED_ROWS.len());
    for (table, sql) in OWNED_ROWS {
        let count: i64 = sqlx::query_scalar(sql)
            .bind(character.get())
            .fetch_one(store.pool())
            .await
            .unwrap_or_else(|err| panic!("{table} を数えられること: {err}"));
        counts.push((table, count));
    }
    counts
}

/// 実際の表の名前（名前順）。
async fn table_names(store: &Store) -> Vec<String> {
    sqlx::query(
        "SELECT name FROM sqlite_master \
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations' \
         ORDER BY name",
    )
    .fetch_all(store.pool())
    .await
    .expect("表の一覧を取得できること")
    .iter()
    .map(|row| row.get::<String, _>("name"))
    .collect()
}

/// **数える表の集合が、実際の表の集合と一致する**（表を足したら「写すのか」を決めて足すこと）。
async fn assert_owned_rows_cover_every_table(store: &Store) {
    let owned: Vec<String> = OWNED_ROWS
        .iter()
        .map(|(table, _)| (*table).to_owned())
        .collect();
    assert_eq!(
        owned,
        table_names(store).await,
        "数える表が実際の表と一致すること（表を足したら、複製でその表を写すのかを決めて足すこと）"
    );
}

/// **DB の全部の表の全部の行を、文字列に写し取る**（表の名前順・行は rowid 順）。
///
/// 値は SQLite の `quote()` で綴る（型の違い —— `1` と `'1'` —— も見分ける）。
///
/// **先頭に rowid も綴る。** 綴らないと、同じ値で消して入れ直した行が前と同じ文字列になり、
/// 「元の行を1行も変えない」の検査（`copying_changes_no_row_that_existed_before`）を緑で通る。
/// rowid を綴れば、入れ直した行は rowid が後ろへ動いて別の文字列になる。
/// WITHOUT ROWID の表はいまは無い（あれば `rowid` が読めずにここで落ちる）。
///
/// # ⚠ この関数だけは、SQL を文字列から組み立てる
///
/// 表と列の名前はバインドできない。組み立てに使う名前は**この DB の `sqlite_master` と
/// `pragma_table_info` から読んだものだけ**で、外からの入力は1つも入らない（テストの中の道具）。
async fn dump(store: &Store) -> Vec<(String, Vec<String>)> {
    let mut tables = Vec::new();
    for table in table_names(store).await {
        let columns: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                .bind(&table)
                .fetch_all(store.pool())
                .await
                .expect("列の一覧を読めること");
        assert!(!columns.is_empty(), "前提: {table} の列を読めること");
        let quoted: Vec<String> = std::iter::once("quote(rowid)".to_owned())
            .chain(columns.iter().map(|column| format!("quote(\"{column}\")")))
            .collect();
        let sql = format!(
            "SELECT {} AS row FROM \"{table}\" ORDER BY rowid",
            quoted.join(" || '|' || ")
        );
        // 組み立てに使った名前は、すぐ上の doc のとおり DB から読んだものだけ（外からの入力は無い）。
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_all(store.pool())
            .await
            .unwrap_or_else(|err| panic!("{table} を写し取れること: {err}"));
        tables.push((table, rows));
    }
    tables
}

/// **対照: 写し取りは、行の中身の違いを見分ける**（同じ数の行でも、値が変われば違うものになる）。
#[tokio::test]
async fn the_dump_tells_a_changed_value_apart() {
    let (_dir, store) = setup().await;
    arrange(&store).await;
    let before = dump(&store).await;
    assert!(
        before.iter().all(|(_, rows)| !rows.is_empty()),
        "前提: どの表にも行があること: {before:?}"
    );

    store
        .update_character(
            &name("aoi"),
            &CharacterUpdate {
                output_format_instruction: FieldUpdate::Clear,
                ..CharacterUpdate::default()
            },
        )
        .await
        .expect("更新できること");

    let after = dump(&store).await;
    assert_ne!(after, before, "1列の違いでも写し取りは変わること");
    let changed: Vec<&String> = before
        .iter()
        .zip(&after)
        .filter(|(b, a)| b != a)
        .map(|(b, _)| &b.0)
        .collect();
    assert_eq!(changed, vec!["character"], "変わったのはその表だけ");
}

/// **対照: 写し取りは、同じ値で消して入れ直した行を見分ける**（rowid を綴っているため）。
///
/// 元の性格値・属性を、それぞれ同じ値で置き換える（置き換えは消してから入れ直す）。値は1つも変わらないが、
/// 写し取りは変わる。**`copying_changes_no_row_that_existed_before` が見張る2つの表の両方で**確かめる
/// （属性は差分が無いので履歴は増えず、変わるのは投影の表だけ）。
#[tokio::test]
async fn the_dump_tells_a_row_reinserted_with_the_same_values_apart() {
    for reinserted in ["stat_alloc", "character_attribute"] {
        let (_dir, store) = setup().await;
        let source_id = arrange(&store).await;
        let before = dump(&store).await;

        if reinserted == "stat_alloc" {
            store
                .replace_stat_allocs(source_id, &source_allocs())
                .await
                .expect("同じ値で置き換えられること");
            assert_eq!(
                store.stat_allocs(source_id).await.expect("読めること"),
                source_allocs(),
                "前提: 値は1つも変わっていない"
            );
        } else {
            store
                .replace_character_attributes(source_id, &source_attributes())
                .await
                .expect("同じ値で置き換えられること");
            assert_eq!(
                store
                    .character_attributes(source_id)
                    .await
                    .expect("読めること"),
                source_attributes().as_slice().to_vec(),
                "前提: 値は1つも変わっていない"
            );
        }

        let after = dump(&store).await;
        let changed: Vec<&String> = before
            .iter()
            .zip(&after)
            .filter(|(b, a)| b != a)
            .map(|(b, _)| &b.0)
            .collect();
        assert_eq!(changed, vec![reinserted], "入れ直した表だけが変わる");
        let (_, rows_before) = &before[before
            .iter()
            .position(|(table, _)| table == reinserted)
            .expect("表がある")];
        let (_, rows_after) = &after[after
            .iter()
            .position(|(table, _)| table == reinserted)
            .expect("表がある")];
        assert_eq!(
            rows_after.len(),
            rows_before.len(),
            "行の数は同じ（{reinserted}）"
        );
        assert_ne!(
            rows_after, rows_before,
            "同じ値でも入れ直した行は別の文字列になる（{reinserted}）"
        );
    }
}
