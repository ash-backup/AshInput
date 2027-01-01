use super::*;
use std::io::Cursor;

#[test]
fn large_google_import_and_configuration_round_trip() {
    const OLD_WORD_LIMIT: usize = 1_000;
    const ADDITIONS: usize = 35_000;
    const INVALID_LINES: usize = 117;
    const MIB: u64 = 1024 * 1024;

    let directory = TempDir::new();
    let store = directory.open();
    let source = store.snapshot().unwrap().current;
    let other = store.create_account("独立账号").unwrap();
    let stem = "𠀀".repeat(39);
    let pinyin = format!("{}zhuang zhuang", "a ".repeat(52));
    let shared_word = format!("{stem}𠀁");
    populate(
        &store,
        other,
        Word::new(&shared_word, &shared_word, &pinyin).unwrap(),
        79,
    );
    let seed = (0..OLD_WORD_LIMIT)
        .map(|index| {
            let text = format!("词{index}");
            UserWord {
                manual_weight: false,
                word: Word::new(&text, &text, "ci").unwrap(),
                weight: 17,
            }
        })
        .collect::<Vec<_>>();
    store
        .update_profile(source, |data| {
            data.user_words.clone_from(&seed);
            data.frequencies.insert("词0".into(), -5);
            data.input.traditional = true;
            data.appearance.font_size = 24;
            Ok(())
        })
        .unwrap();
    let before = store.snapshot().unwrap();

    let dictionary = directory.0.join("large.dic");
    let mut writer = BufWriter::new(File::create(&dictionary).unwrap());
    for index in 0..ADDITIONS {
        let suffix = char::from_u32(0x20001 + index as u32).unwrap();
        writeln!(writer, "{stem}{suffix} 100 {pinyin}").unwrap();
    }
    writeln!(writer, "{stem}𠀁 1 {pinyin}\n词0 99 ci").unwrap();
    for _ in 0..INVALID_LINES {
        writeln!(writer, "无拼音").unwrap();
    }
    writer.flush().unwrap();
    drop(writer);
    let google_bytes = fs::metadata(&dictionary).unwrap().len();
    assert!(google_bytes > 4 * MIB);

    let preview = store
        .preview_google_pinyin_import_reader(
            source,
            BufReader::new(File::open(&dictionary).unwrap()),
        )
        .unwrap();
    assert_eq!(preview.encoding(), GooglePinyinEncoding::Utf8);
    assert_eq!(preview.entries().len(), ADDITIONS + 1);
    assert_eq!(preview.entries()[0].user_word.weight, 100);
    assert_eq!(
        preview
            .entries()
            .iter()
            .filter(|item| item.already_exists)
            .count(),
        1
    );
    assert_eq!(preview.duplicate_lines(), 1);
    assert_eq!(preview.issues().len(), INVALID_LINES);
    assert_eq!(store.snapshot().unwrap().accounts, before.accounts);
    assert_eq!(
        store.confirm_google_pinyin_import(&preview).unwrap(),
        GooglePinyinImportResult {
            added: ADDITIONS,
            already_present: 1,
        }
    );
    drop(store);

    let store = directory.open();
    let snapshot = store.snapshot().unwrap();
    assert_eq!(snapshot.account(other), before.account(other));
    let data = &snapshot.account(source).unwrap().data;
    assert_eq!(data.user_words.len(), OLD_WORD_LIMIT + ADDITIONS);
    assert_eq!(data.user_words[..OLD_WORD_LIMIT], seed);
    assert!(data.user_words[OLD_WORD_LIMIT..].iter().eq(preview
        .entries()
        .iter()
        .filter(|item| !item.already_exists)
        .map(|item| &item.user_word)));
    assert_eq!(
        data.frequencies,
        before.account(source).unwrap().data.frequencies
    );

    let package = directory.0.join("large.json");
    store
        .export_account_to_writer(source, ExportSections::ALL, File::create(&package).unwrap())
        .unwrap();
    let package_bytes = fs::metadata(&package).unwrap().len();
    assert!(package_bytes > 4 * MIB);
    let import = ProfileStore::preview_import_reader(File::open(&package).unwrap()).unwrap();
    assert_eq!(import.sections(), ExportSections::ALL);
    assert_eq!(import.source_name(), snapshot.account(source).unwrap().name);
    assert_eq!(import.user_word_count(), OLD_WORD_LIMIT + ADDITIONS);
    assert_eq!(&import.data, data);

    let copy = store.import_account(&import, "全部配置副本").unwrap();
    let store_bytes = SLOTS
        .iter()
        .filter_map(|name| fs::metadata(directory.0.join(name)).ok())
        .map(|metadata| metadata.len())
        .max()
        .unwrap();
    assert!(store_bytes > 32 * MIB);
    drop(store);
    let restored = directory.open().snapshot().unwrap();
    assert!(!restored.recovered_from_backup);
    assert_eq!(&restored.account(copy).unwrap().data, data);
    assert_eq!(&restored.account(source).unwrap().data, data);
    assert_eq!(restored.account(other), before.account(other));
    println!("Google: {google_bytes} bytes; package: {package_bytes} bytes; store: {store_bytes} bytes; added: {ADDITIONS}; total: {}", data.user_words.len());
}

#[test]
fn reviewed_append_keeps_temporary_and_learning_limits() {
    let directory = TempDir::new();
    let store = directory.open();
    let id = store.snapshot().unwrap().current;
    store
        .update_profile(id, |data| {
            for index in 0..MAX_TEMPORARY_WORDS {
                let text = format!("词{index}");
                let temporary = format!("临{index}");
                data.user_words.push(UserWord {
                    manual_weight: false,
                    word: Word::new(&text, &text, "ci")?,
                    weight: 1,
                });
                data.temporary_words.push(TemporaryWord {
                    word: Word::new(&temporary, &temporary, "lin")?,
                    observations: 1,
                });
            }
            data.frequencies
                .extend((0..MAX_FREQUENCIES).map(|index| (format!("词{index}"), 1)));
            Ok(())
        })
        .unwrap();
    let before = store.snapshot().unwrap();
    let profile = before.account(id).unwrap();
    let word = Word::new("新词", "新词", "xin ci").unwrap();
    let addition = UserWord {
        manual_weight: false,
        word: word.clone(),
        weight: 2,
    };

    assert!(matches!(
        store.update_profile(id, |data| {
            data.temporary_words.push(TemporaryWord {
                word,
                observations: 1,
            });
            Ok(())
        }),
        Err(Error::Invalid("word count"))
    ));
    assert!(matches!(
        store.update_profile(id, |data| {
            data.frequencies.insert("新词".into(), 1);
            Ok(())
        }),
        Err(Error::Invalid("frequency snapshot"))
    ));

    let append = || {
        store
            .append_user_words_if_current(
                id,
                &profile.name,
                &profile.data.user_words,
                std::slice::from_ref(&addition),
            )
            .unwrap()
    };
    assert!(append());
    assert!(!append());
    let after = directory.open().snapshot().unwrap();
    let data = &after.account(id).unwrap().data;
    assert_eq!(data.user_words.len(), profile.data.user_words.len() + 1);
    assert_eq!(data.user_words.last(), Some(&addition));
    assert_eq!(data.temporary_words, profile.data.temporary_words);
    assert_eq!(data.frequencies, profile.data.frequencies);
}

#[test]
fn google_reader_handles_split_code_units_and_late_encoding_errors() {
    let text = "\n上 1 shang\r\n𠀁 2 chuan";
    let utf8_bom = format!("\u{feff}{text}");
    let mut utf16le = vec![0xff, 0xfe];
    let mut utf16be = vec![0xfe, 0xff];
    for unit in text.encode_utf16() {
        utf16le.extend(unit.to_le_bytes());
        utf16be.extend(unit.to_be_bytes());
    }
    for (body, encoding) in [
        (text.as_bytes(), GooglePinyinEncoding::Utf8),
        (utf8_bom.as_bytes(), GooglePinyinEncoding::Utf8),
        (&utf16le, GooglePinyinEncoding::Utf16Le),
        (&utf16be, GooglePinyinEncoding::Utf16Be),
        (
            b"\n\xc9\xcf 1 shang\r\n\xb0\xa2 2 chuan",
            GooglePinyinEncoding::Gbk,
        ),
    ] {
        let mut input = b"skip".to_vec();
        input.extend_from_slice(body);
        let mut cursor = Cursor::new(input);
        cursor.set_position(4);
        let mut rows = Vec::new();
        let reader = BufReader::with_capacity(1, cursor);
        assert_eq!(
            scan_google_pinyin_dictionary_reader(reader, |row| rows.push(row.unwrap())).unwrap(),
            encoding
        );
        let last = if encoding == GooglePinyinEncoding::Gbk {
            "阿"
        } else {
            "𠀁"
        };
        assert_eq!(
            rows.iter()
                .map(|row| (row.line, row.user_word.word.simplified.as_str()))
                .collect::<Vec<_>>(),
            [(2, "上"), (3, last)]
        );
    }

    utf16be.push(0);
    let late_gbk = b"a a\n\xb0\xa2 a\n\xb0";
    for input in [&utf16be[..], late_gbk] {
        let reader = BufReader::with_capacity(1, Cursor::new(input));
        assert!(matches!(
            scan_google_pinyin_dictionary_reader(reader, |_| panic!("invalid file emitted a row")),
            Err(Error::Invalid("Google Pinyin dictionary encoding"))
        ));
    }
}
