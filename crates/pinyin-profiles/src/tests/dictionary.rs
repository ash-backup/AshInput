use super::*;

fn word(simplified: &str, traditional: &str, pinyin: &str) -> Word {
    Word::new(simplified, traditional, pinyin).unwrap()
}

#[test]
fn pending_words_stay_local_until_an_atomic_promotion() {
    let directory = TempDir::new();
    let store = directory.open();
    let id = store.snapshot().unwrap().current;
    let first = word("女儿", "女兒", "nv er");
    let alternate = Word {
        pinyin: " NÜ\tER ".into(),
        traditional: "女儿".into(),
        ..first.clone()
    };
    store
        .record_input(id, Some(first.clone()), Some("女儿"))
        .unwrap();
    store
        .record_input(id, Some(alternate), Some("朋友"))
        .unwrap();

    let pending = vec![TemporaryWord {
        word: first.clone(),
        observations: 2,
    }];
    assert_eq!(store.temporary_words(id).unwrap(), pending);
    assert!(store.user_words(id).unwrap().is_empty());
    let bytes = store.export_account(id, ExportSections::ALL).unwrap();
    let export: Export = serde_json::from_slice(&bytes).unwrap();
    assert!(export.user_words.unwrap().is_empty());
    assert_eq!(
        export.learned_frequencies.unwrap(),
        BTreeMap::from([("朋友".into(), 1)])
    );
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("女儿"));

    let generation = store.load().unwrap().unwrap().state.generation;
    let slots = SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap());
    let edited = word("女儿", "女兒", "nv er");
    assert!(store
        .confirm_temporary_word(id, "女儿", "NÜ ER", Some(edited.clone()), 0)
        .is_err());
    let staging = directory.0.join("profiles.pending");
    fs::create_dir(&staging).unwrap();
    assert!(matches!(
        store.confirm_temporary_word(id, "女儿", "nv er", Some(edited.clone()), 55),
        Err(Error::Io(_))
    ));
    assert_eq!(
        SLOTS.map(|name| fs::read(directory.0.join(name)).unwrap()),
        slots
    );
    assert_eq!(store.temporary_words(id).unwrap(), pending);
    assert!(store.user_words(id).unwrap().is_empty());
    fs::remove_dir(staging).unwrap();

    let edited = word("女儿家", "女兒家", "nv er jia");
    store
        .confirm_temporary_word(id, "女儿", "NÜ ER", Some(edited.clone()), 55)
        .unwrap();
    assert_eq!(
        store.load().unwrap().unwrap().state.generation,
        generation + 1
    );
    let store = directory.open();
    let confirmed = vec![UserWord {
        manual_weight: false,
        word: edited,
        weight: 55,
    }];
    assert!(store.temporary_words(id).unwrap().is_empty());
    assert_eq!(store.user_words(id).unwrap(), confirmed);
    let bytes = store.export_account(id, ExportSections::default()).unwrap();
    assert_eq!(
        ProfileStore::preview_import(&bytes)
            .unwrap()
            .data
            .user_words,
        confirmed
    );
}

#[test]
fn ignore_delete_and_clear_have_distinct_account_local_effects() {
    let directory = TempDir::new();
    let store = directory.open();
    let personal = store.snapshot().unwrap().current;
    let work = store.create_account("工作").unwrap();
    let ignored = word("长词", "長詞", "chang ci");
    let another_reading = word("长词", "長詞", "zhang ci");
    let deleted = word("青竹", "青竹", "qing zhu");

    store
        .observe_temporary_word(personal, ignored.clone())
        .unwrap();
    store
        .ignore_temporary_word(personal, "长词", "CHANG   CI")
        .unwrap();
    store
        .observe_temporary_word(personal, deleted.clone())
        .unwrap();
    store
        .delete_temporary_word(personal, "青竹", "QING ZHU")
        .unwrap();
    let reopened = directory.open();
    reopened
        .observe_temporary_word(personal, ignored.clone())
        .unwrap();
    reopened
        .observe_temporary_word(personal, another_reading.clone())
        .unwrap();
    reopened
        .observe_temporary_word(personal, deleted.clone())
        .unwrap();
    reopened
        .observe_temporary_word(work, ignored.clone())
        .unwrap();
    assert_eq!(
        reopened.temporary_words(personal).unwrap(),
        [
            TemporaryWord {
                word: another_reading,
                observations: 1
            },
            TemporaryWord {
                word: deleted.clone(),
                observations: 1
            },
        ]
    );
    reopened.clear_temporary_words(personal).unwrap();
    assert!(reopened.temporary_words(personal).unwrap().is_empty());
    reopened
        .observe_temporary_word(personal, ignored.clone())
        .unwrap();
    reopened
        .observe_temporary_word(personal, deleted.clone())
        .unwrap();
    assert_eq!(
        reopened.temporary_words(personal).unwrap(),
        [TemporaryWord {
            word: deleted,
            observations: 1
        }]
    );
    assert_eq!(
        reopened.temporary_words(work).unwrap(),
        [TemporaryWord {
            word: ignored,
            observations: 1
        }]
    );
    let export = reopened
        .export_account(personal, ExportSections::ALL)
        .unwrap();
    let export = std::str::from_utf8(&export).unwrap();
    assert!(!export.contains("长词"));
    assert!(!export.contains("青竹"));
    reopened.delete_account(personal).unwrap();
    assert!(directory
        .open()
        .load()
        .unwrap()
        .unwrap()
        .state
        .ignored_temporary_words
        .is_empty());
}

#[test]
fn user_word_edits_and_weights_use_the_simplified_pronunciation_key() {
    let directory = TempDir::new();
    let store = directory.open();
    let id = store.snapshot().unwrap().current;
    let first = UserWord {
        manual_weight: false,
        word: word("朝阳", "朝陽", "zhao yang"),
        weight: 50,
    };
    let second = UserWord {
        manual_weight: false,
        word: word("朝阳", "朝陽", "chao yang"),
        weight: 60,
    };
    store
        .observe_temporary_word(id, first.word.clone())
        .unwrap();
    store
        .confirm_temporary_word(id, "朝阳", "zhao yang", None, first.weight)
        .unwrap();
    store
        .observe_temporary_word(id, first.word.clone())
        .unwrap();
    assert!(store.temporary_words(id).unwrap().is_empty());
    store
        .observe_temporary_word(id, second.word.clone())
        .unwrap();
    store.add_user_word(id, second.clone()).unwrap();
    assert!(store.temporary_words(id).unwrap().is_empty());
    assert!(store.add_user_word(id, first.clone()).is_err());
    assert!(store
        .update_user_word(id, "朝阳", "zhao yang", second.clone())
        .is_err());
    assert!(store
        .set_user_word_weight(id, "朝阳", "zhao yang", 101)
        .is_err());
    assert_eq!(store.user_words(id).unwrap(), [first, second.clone()]);

    let renamed = UserWord {
        manual_weight: false,
        word: word("朝阳花", "朝陽花", "zhao yang hua"),
        weight: 70,
    };
    store
        .update_user_word(id, "朝阳", " ZHAO   YANG ", renamed.clone())
        .unwrap();
    store.record_input(id, None, Some("朝阳花")).unwrap();
    store
        .set_user_word_weight(id, "朝阳花", "ZHAO YANG HUA", 100)
        .unwrap();
    store.delete_user_word(id, "朝阳", "CHAO YANG").unwrap();
    let reopened = directory.open();
    assert_eq!(
        reopened.user_words(id).unwrap(),
        [UserWord {
            manual_weight: false,
            weight: 100,
            ..renamed
        }]
    );
    assert_eq!(
        reopened
            .snapshot()
            .unwrap()
            .account(id)
            .unwrap()
            .data
            .frequencies["朝阳花"],
        1
    );
    reopened
        .observe_temporary_word(id, second.word.clone())
        .unwrap();
    assert_eq!(
        reopened.temporary_words(id).unwrap(),
        [TemporaryWord {
            word: second.word,
            observations: 1
        }]
    );
}

#[test]
fn record_input_uses_account_switches_and_preserves_both_signals() {
    let directory = TempDir::new();
    let store = directory.open();
    let collect = store.snapshot().unwrap().current;
    let learn = store.create_account("学习").unwrap();
    store
        .update_profile(collect, |data| {
            data.input.learning = false;
            Ok(())
        })
        .unwrap();
    store
        .update_profile(learn, |data| {
            data.input.collect_temporary_words = false;
            Ok(())
        })
        .unwrap();
    store.switch_account(learn).unwrap();
    let new_word = word("青竹", "青竹", "qing zhu");
    store
        .record_input(collect, Some(new_word.clone()), Some("朋友"))
        .unwrap();
    store
        .record_input(learn, Some(new_word.clone()), Some("朋友"))
        .unwrap();
    let snapshot = store.snapshot().unwrap();
    assert_eq!(
        snapshot.account(collect).unwrap().data.temporary_words[0].observations,
        1
    );
    assert!(snapshot
        .account(collect)
        .unwrap()
        .data
        .frequencies
        .is_empty());
    assert!(snapshot
        .account(learn)
        .unwrap()
        .data
        .temporary_words
        .is_empty());
    assert_eq!(snapshot.account(learn).unwrap().data.frequencies["朋友"], 1);

    store
        .update_profile(collect, |data| {
            data.input.learning = true;
            Ok(())
        })
        .unwrap();
    let generation = store.load().unwrap().unwrap().state.generation;
    assert!(store
        .record_input(collect, Some(new_word.clone()), Some("\n"))
        .is_err());
    assert_eq!(store.load().unwrap().unwrap().state.generation, generation);
    let worker = directory.open();
    let second_word = new_word.clone();
    let thread = std::thread::spawn(move || {
        for _ in 0..4 {
            worker
                .record_input(collect, Some(second_word.clone()), Some("朋友"))
                .unwrap();
        }
    });
    for _ in 0..4 {
        store
            .record_input(collect, Some(new_word.clone()), Some("朋友"))
            .unwrap();
    }
    thread.join().unwrap();
    let reopened = directory.open();
    assert_eq!(
        reopened.load().unwrap().unwrap().state.generation,
        generation + 8
    );
    let snapshot = reopened.snapshot().unwrap();
    let data = &snapshot.account(collect).unwrap().data;
    assert_eq!(
        data.temporary_words,
        [TemporaryWord {
            word: new_word,
            observations: 9
        }]
    );
    assert_eq!(data.frequencies["朋友"], 8);
    assert_eq!(snapshot.account(learn).unwrap().data.frequencies["朋友"], 1);
}

#[test]
fn reads_version_one_snapshots_without_ignored_words() {
    let directory = TempDir::new();
    let store = directory.open();
    let id = store.snapshot().unwrap().current;
    let legacy_word = word("女儿", "女兒", "nv er");
    populate(&store, id, legacy_word.clone(), 80);
    let legacy: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.0.join(SLOTS[1])).unwrap()).unwrap();
    assert_eq!(legacy["version"], 1);
    assert!(legacy.get("ignored_temporary_words").is_none());
    let reopened = directory.open();
    assert!(!reopened.snapshot().unwrap().recovered_from_backup);
    assert_eq!(
        reopened.user_words(id).unwrap(),
        [UserWord {
            manual_weight: false,
            word: legacy_word,
            weight: 80
        }]
    );
    assert_eq!(reopened.temporary_words(id).unwrap()[0].observations, 80);
    reopened
        .ignore_temporary_word(id, "天气", "tian qi")
        .unwrap();
    let reopened = directory.open();
    reopened
        .observe_temporary_word(id, word("天气", "天氣", "tian qi"))
        .unwrap();
    assert!(reopened.temporary_words(id).unwrap().is_empty());
}

#[test]
fn open_local_uses_the_shared_profile_directory() {
    const CHILD: &str = "PINYIN_PROFILES_TEST_OPEN_LOCAL_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let store = ProfileStore::open_local().unwrap();
        let directory = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        let direct = ProfileStore::open(directory.join("PinyinInput").join("profiles")).unwrap();
        assert_eq!(store.snapshot().unwrap(), direct.snapshot().unwrap());
        return;
    }

    let directory = TempDir::new();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::dictionary::open_local_uses_the_shared_profile_directory",
        ])
        .env(CHILD, "1")
        .env("LOCALAPPDATA", &directory.0)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(directory
        .0
        .join("PinyinInput")
        .join("profiles")
        .join(SLOTS[0])
        .is_file());
}

#[test]
fn legacy_character_weights_are_relative_until_manually_edited() {
    let directory = TempDir::new();
    let store = directory.open();
    let id = store.snapshot().unwrap().current;
    let imported = UserWord {
        manual_weight: false,
        word: word("异", "異", "yi"),
        weight: 2,
    };
    assert!(!serde_json::to_string(&imported).unwrap().contains("manual_weight"));
    let name = store.snapshot().unwrap().account(id).unwrap().name.clone();
    assert!(store.append_user_words_if_current(id, &name, &[], &[imported]).unwrap());
    assert!(!directory.open().user_words(id).unwrap()[0].manual_weight);
    store.set_user_word_weight(id, "异", "yi", 1).unwrap();
    let words = directory.open().user_words(id).unwrap();
    assert!(words[0].manual_weight);
    assert_eq!(words[0].weight, 1);
}
