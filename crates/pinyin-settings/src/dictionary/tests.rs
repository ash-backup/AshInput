use super::*;
use tempfile::{tempdir, TempDir};

fn store() -> (TempDir, ProfileStore, AccountId) {
    let dir = tempdir().unwrap();
    let store = ProfileStore::open(dir.path()).unwrap();
    let account = store.snapshot().unwrap().current;
    (dir, store, account)
}

fn call(
    store: &ProfileStore,
    account: AccountId,
    command: &str,
    mut payload: Value,
) -> Result<Value, String> {
    payload["account_id"] = json!(account);
    handle(store, command, payload)
}

fn add(store: &ProfileStore, account: AccountId, simplified: &str, pinyin: &str, weight: u8) {
    call(
        store,
        account,
        "words.add",
        json!({ "word": {
            "simplified": simplified, "pinyin": pinyin, "weight": weight
        }}),
    )
    .unwrap();
}

fn preview(imports: &mut Imports, store: &ProfileStore, account: AccountId, input: &str) -> Value {
    let file = store.directory().join("words.txt");
    std::fs::write(&file, input).unwrap();
    imports.handle(store, "words.google.preview", json!({ "account_id": account, "path": file }), || {}).unwrap()
}

fn action(
    imports: &mut Imports,
    store: &ProfileStore,
    account: AccountId,
    command: &str,
    preview: &Value,
) -> Result<Value, String> {
    imports.handle(
        store,
        command,
        json!({ "account_id": account, "preview_id": preview["preview_id"] }),
        || {},
    )
}

#[test]
fn dictionary_filters_and_rejects_duplicate_keys_and_invalid_weights() {
    let (_dir, store, account) = store();
    add(&store, account, "女儿", "nü er", 1);
    add(&store, account, "女儿", "ru er", 100);
    add(&store, account, "青竹", "qing zhu", 30);
    let duplicate = call(
        &store,
        account,
        "words.add",
        json!({ "word": {
            "simplified": " 女儿 ", "pinyin": "NV\tER", "weight": 98
        }}),
    )
    .unwrap_err();
    assert!(duplicate.contains("已存在"));
    for weight in [
        json!(0),
        json!(-1),
        json!(101),
        json!(1.5),
        json!("50"),
        Value::Null,
    ] {
        assert!(call(
            &store,
            account,
            "words.add",
            json!({ "word": {
                "simplified": "错误", "pinyin": "cuo wu", "weight": weight
            }})
        )
        .is_err());
    }
    let list = call(&store, account, "words.list", json!({})).unwrap();
    assert_eq!(list["total_user_words"], 3);
    assert_eq!(list["user_words"][0]["weight"], 100);
    assert_eq!(list["user_words"][1]["weight"], 100);
    assert_eq!(list["user_words"][2]["weight"], 30);
    for query in ["女儿", "NV E", "NÜ\tE", "NÜ'ER"] {
        let filtered = call(&store, account, "words.list", json!({ "query": query })).unwrap();
        assert_eq!(filtered["user_words"][0]["word"]["simplified"], "女儿");
        assert_eq!(
            filtered["user_words"].as_array().unwrap().len(),
            if query == "女儿" { 2 } else { 1 }
        );
    }
    let separator = call(&store, account, "words.list", json!({ "query": "'" })).unwrap();
    assert!(separator["user_words"].as_array().unwrap().is_empty());
    call(
        &store,
        account,
        "words.edit",
        json!({
            "original": { "simplified": "女儿", "pinyin": "nv er" },
            "word": { "simplified": "女儿", "pinyin": "nv er", "weight": 1 }
        }),
    )
    .unwrap();
    assert!(store
        .user_words(account)
        .unwrap()
        .iter()
        .filter(|item| item.word.simplified == "女儿")
        .all(|item| item.weight == 1));
    call(
        &store,
        account,
        "words.delete",
        json!({ "simplified": "女儿", "pinyin": "ru er" }),
    )
    .unwrap();
    assert_eq!(store.user_words(account).unwrap().len(), 2);
}

#[test]
fn temporary_promotion_failure_and_switches_preserve_account_data() {
    let (_dir, store, account) = store();
    let other = store.create_account("工作").unwrap();
    add(&store, account, "春风", "chun feng", 68);
    let observed = Word::new("春雨", "春雨", "chun yu").unwrap();
    store
        .record_input(account, Some(observed.clone()), Some("春风"))
        .unwrap();
    store
        .observe_temporary_word(account, observed.clone())
        .unwrap();
    let original = json!({ "simplified": "春雨", "pinyin": "chun yu" });
    let before = store.temporary_words(account).unwrap();
    assert_eq!(before[0].observations, 2);
    assert!(call(
        &store,
        account,
        "words.confirm_temporary",
        json!({
            "original": original,
            "word": { "simplified": "春风", "pinyin": "chun feng", "weight": 90 }
        })
    )
    .is_err());
    assert_eq!(store.temporary_words(account).unwrap(), before);
    assert_eq!(store.user_words(account).unwrap()[0].weight, 68);

    call(
        &store,
        account,
        "words.set_collection",
        json!({ "enabled": false }),
    )
    .unwrap();
    call(
        &store,
        account,
        "words.set_learning",
        json!({ "enabled": false }),
    )
    .unwrap();
    store
        .record_input(account, Some(observed.clone()), Some("春风"))
        .unwrap();
    let state = store.snapshot().unwrap();
    let data = &state.account(account).unwrap().data;
    assert_eq!(data.temporary_words, before);
    assert_eq!(data.frequencies.get("春风"), Some(&1));
    assert!(state.account(other).unwrap().data.input.learning);
    assert!(state
        .account(other)
        .unwrap()
        .data
        .temporary_words
        .is_empty());
    call(
        &store,
        account,
        "words.confirm_temporary",
        json!({
            "original": original,
            "word": { "simplified": "春雨", "pinyin": "chun yu" }
        }),
    )
    .unwrap();
    assert!(store.temporary_words(account).unwrap().is_empty());
    assert_eq!(store.user_words(account).unwrap()[1].weight, 50);

    call(&store, other, "words.ignore_temporary", original.clone()).unwrap_err();
    store
        .observe_temporary_word(other, observed.clone())
        .unwrap();
    call(&store, other, "words.delete_temporary", original.clone()).unwrap();
    assert!(store.temporary_words(other).unwrap().is_empty());
    store.observe_temporary_word(other, observed.clone()).unwrap();
    assert_eq!(store.temporary_words(other).unwrap()[0].observations, 1);
    call(&store, other, "words.ignore_temporary", original).unwrap();
    let collectable = Word::new("山泉", "山泉", "shan quan").unwrap();
    call(
        &store,
        account,
        "words.set_collection",
        json!({ "enabled": true }),
    )
    .unwrap();
    store.observe_temporary_word(other, collectable.clone()).unwrap();
    store.observe_temporary_word(account, collectable.clone()).unwrap();
    call(&store, other, "words.clear_temporary", json!({})).unwrap();
    assert!(store.temporary_words(other).unwrap().is_empty());
    assert_eq!(store.temporary_words(account).unwrap()[0].word, collectable);
    store.observe_temporary_word(other, observed).unwrap();
    assert!(store.temporary_words(other).unwrap().is_empty());
    store.observe_temporary_word(other, collectable.clone()).unwrap();
    assert_eq!(store.temporary_words(other).unwrap()[0].word, collectable);
}

#[test]
fn google_retarget_recounts_disjoint_rows_and_keeps_accounts_isolated() {
    let (dir, store, active) = store();
    let target = store.create_account("工作").unwrap();
    add(&store, active, "行", "xing", 72);
    add(&store, target, "西安", "xi an", 30);
    add(&store, target, "行", "hang", 81);
    store
        .observe_temporary_word(target, Word::new("春雨", "春雨", "chun yu").unwrap())
        .unwrap();
    let before = store.snapshot().unwrap();
    let input = "行 9 XING\n行 99 xing\n\n西安 xi'an\n缺少拼音\n春雨 chun yu\n\
                 青竹 37 qing zhu\n春风 1000 chun feng\n明月 0 ming yue\n白云 -1 bai yun\n\
                 青竹 99 QING ZHU";
    let file = dir.path().join("用户词库.dic");
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(input.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(&file, bytes).unwrap();
    let mut imports = Imports::default();
    let first = imports.handle(
        &store,
        "words.google.preview",
        json!({ "account_id": active, "path": file }),
        || {},
    ).unwrap();
    // Retargeting operates on the scanned rows even after the source changes.
    std::fs::remove_file(file).unwrap();
    assert_eq!(first["added"]["count"], 5);
    assert_eq!(first["duplicate"]["count"], 3);
    assert_eq!(first["invalid"]["count"], 2);
    assert_eq!(first["invalid"]["details"][0]["line"], 5);
    assert_eq!(first["invalid"]["details"][1]["line"], 10);
    assert_eq!(store.snapshot().unwrap(), before);
    assert!(action(&mut imports, &store, target, "words.google.confirm", &first).is_err());

    let second = action(&mut imports, &store, target, "words.google.retarget", &first).unwrap();
    assert_eq!(second["account_name"], "工作");
    assert_eq!(second["added"]["count"], 5);
    assert_eq!(second["added"]["details"][0]["line"], 1);
    assert_eq!(second["duplicate"]["count"], 3);
    assert_eq!(second["duplicate"]["details"][0]["line"], 2);
    assert_eq!(second["duplicate"]["details"][1]["line"], 4);
    assert_eq!(second["duplicate"]["details"][2]["line"], 11);
    assert_eq!(second["invalid"]["count"], 2);
    assert!(action(&mut imports, &store, active, "words.google.confirm", &first).is_err());
    let outcome = action(&mut imports, &store, target, "words.google.confirm", &second).unwrap();
    for category in ["added", "duplicate", "invalid"] {
        assert_eq!(outcome[category], second[category]["count"]);
    }

    let after = ProfileStore::open(dir.path()).unwrap().snapshot().unwrap();
    assert_eq!(after.current, active);
    assert_eq!(after.account(active), before.account(active));
    let words = &after.account(target).unwrap().data.user_words;
    let saved: Vec<_> = words
        .iter()
        .map(|item| {
            (
                item.word.simplified.as_str(),
                item.word.pinyin.as_str(),
                item.weight,
            )
        })
        .collect();
    assert_eq!(
        saved,
        [
            ("西安", "xi an", 30),
            ("行", "hang", 81),
            ("行", "xing", 81),
            ("春雨", "chun yu", 50),
            ("青竹", "qing zhu", 37),
            ("春风", "chun feng", 100),
            ("明月", "ming yue", 1),
        ]
    );
    assert_eq!(
        after.account(target).unwrap().data.temporary_words,
        before.account(target).unwrap().data.temporary_words,
    );
    assert!(action(&mut imports, &store, target, "words.google.confirm", &second).is_err());
}

#[test]
fn google_detects_external_changes_requires_new_confirmation_and_cancels() {
    let (dir, store, account) = store();
    let mut imports = Imports::default();
    let first = preview(&mut imports, &store, account, "西安 xi an\n春雨 chun yu");
    let other_handle = ProfileStore::open(dir.path()).unwrap();
    add(&other_handle, account, "西安", "xi an", 89);
    let before = store.snapshot().unwrap();
    let current = action(&mut imports, &store, account, "words.google.confirm", &first).unwrap();
    assert_eq!(current["status"], "refreshed");
    assert_ne!(current["preview_id"], first["preview_id"]);
    assert_eq!(current["added"]["count"], 1);
    assert_eq!(current["duplicate"]["count"], 1);
    assert_eq!(store.snapshot().unwrap(), before);
    assert!(action(&mut imports, &store, account, "words.google.confirm", &first).is_err());
    action(&mut imports, &store, account, "words.google.cancel", &current).unwrap();
    assert!(action(&mut imports, &store, account, "words.google.confirm", &current).is_err());
    assert_eq!(store.snapshot().unwrap(), before);

    let only_duplicate = preview(&mut imports, &store, account, "西安 xi an");
    assert_eq!(only_duplicate["can_confirm"], false);
    assert!(action(&mut imports, &store, account, "words.google.confirm", &only_duplicate).is_err());
    action(&mut imports, &store, account, "words.google.cancel", &only_duplicate).unwrap();
    let retry = preview(&mut imports, &store, account, "西安 xi an\n西安 xi yan");
    other_handle
        .set_user_word_weight(account, "西安", "xi an", 97)
        .unwrap();
    let changed_weight = action(&mut imports, &store, account, "words.google.confirm", &retry).unwrap();
    assert_eq!(changed_weight["status"], "refreshed");
    assert_eq!(changed_weight["added"]["count"], retry["added"]["count"]);
    assert_eq!(
        action(&mut imports, &store, account, "words.google.confirm", &changed_weight).unwrap()["added"],
        1
    );
    assert_eq!(store.user_words(account).unwrap()[1].weight, 97);
}

#[test]
fn google_reselection_expires_previous_preview_and_rejects_all_invalid_rows() {
    let (_dir, store, account) = store();
    let mut imports = Imports::default();
    let first = preview(&mut imports, &store, account, "春雨 chun yu");
    let invalid = preview(&mut imports, &store, account, "坏词条\n缺少拼音\n无效词\n错误行\n");
    assert_eq!(invalid["added"]["count"], 0);
    assert_eq!(invalid["duplicate"]["count"], 0);
    assert_eq!(invalid["invalid"]["count"], 4);
    assert_eq!(invalid["invalid"]["details"].as_array().unwrap().len(), 3);
    assert_eq!(invalid["can_confirm"], false);
    assert!(action(&mut imports, &store, account, "words.google.confirm", &first).is_err());
    action(&mut imports, &store, account, "words.google.cancel", &first).unwrap();
    assert!(action(&mut imports, &store, account, "words.google.confirm", &invalid)
        .unwrap_err().contains("没有可新增的词条"));
    assert!(store.user_words(account).unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn failed_google_and_promotion_writes_preserve_data_and_can_retry() {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};

    let (dir, store, account) = store();
    let pending = Word::new("西安", "西安", "xi an").unwrap();
    store.observe_temporary_word(account, pending).unwrap();
    let mut imports = Imports::default();
    let draft = preview(&mut imports, &store, account, "青竹 qing zhu");
    let request = json!({
        "original": { "simplified": "西安", "pinyin": "xi an" },
        "word": { "simplified": "西安", "pinyin": "xi an", "weight": 65 }
    });
    let before = store.snapshot().unwrap();
    let guard = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.path().join("profiles-a.json"))
        .unwrap();
    assert!(action(&mut imports, &store, account, "words.google.confirm", &draft).is_err());
    assert!(call(&store, account, "words.confirm_temporary", request.clone()).is_err());
    drop(guard);
    assert_eq!(store.snapshot().unwrap(), before);
    assert_eq!(
        action(&mut imports, &store, account, "words.google.confirm", &draft).unwrap()["added"],
        1
    );
    call(&store, account, "words.confirm_temporary", request).unwrap();
    assert!(store.temporary_words(account).unwrap().is_empty());
}
