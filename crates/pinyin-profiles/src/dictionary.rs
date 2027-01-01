use super::{
    deserialize_pinyin, normalize_pinyin, valid_text, validate_pinyin, AccountId, Error,
    ProfileData, ProfileStore, RecordedInput, Result, TemporaryWord, UserWord, Word,
    MAX_FREQUENCIES, MAX_TEMPORARY_WORDS,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WordKey {
    simplified: String,
    #[serde(deserialize_with = "deserialize_pinyin")]
    pinyin: String,
}

impl WordKey {
    fn new(simplified: &str, pinyin: &str) -> Result<Self> {
        let key = Self {
            simplified: simplified.trim().into(),
            pinyin: normalize_pinyin(pinyin),
        };
        key.validate()?;
        Ok(key)
    }

    pub(super) fn validate(&self) -> Result<()> {
        if !valid_text(&self.simplified, 40) {
            return Err(Error::Invalid("word text"));
        }
        validate_pinyin(&self.pinyin)
    }

    fn matches(&self, word: &Word) -> bool {
        word.key() == (self.simplified.as_str(), self.pinyin.as_str())
    }
}

impl From<&Word> for WordKey {
    fn from(word: &Word) -> Self {
        Self {
            simplified: word.simplified.clone(),
            pinyin: word.pinyin.clone(),
        }
    }
}

pub enum DictionaryWordSource<'a> {
    New,
    User { simplified: &'a str, pinyin: &'a str },
    Temporary { simplified: &'a str, pinyin: &'a str },
}

impl ProfileStore {
    /// Return the pending observations for this account.
    pub fn temporary_words(&self, id: AccountId) -> Result<Vec<TemporaryWord>> {
        Ok(self.dictionary_profile(id)?.temporary_words)
    }

    /// Accumulate a new-word observation if collection is enabled for the account.
    pub fn observe_temporary_word(&self, id: AccountId, word: Word) -> Result<()> {
        self.record_input(id, Some(word), None)
    }

    /// Promote a pending word. Pass a replacement to save edits with the promotion.
    pub fn confirm_temporary_word(
        &self,
        id: AccountId,
        simplified: &str,
        pinyin: &str,
        replacement: Option<Word>,
        weight: u8,
    ) -> Result<()> {
        let key = WordKey::new(simplified, pinyin)?;
        self.update_profile(id, |data| {
            let pending = data.temporary_words.remove(temporary_index(data, &key)?);
            let word = match replacement {
                Some(word) => normalize_word(word)?,
                None => pending.word,
            };
            replace_user_word(data, None, UserWord { manual_weight: false, word, weight });
            Ok(())
        })
    }

    /// Remove a pending word and suppress future automatic collection of its key.
    pub fn ignore_temporary_word(
        &self,
        id: AccountId,
        simplified: &str,
        pinyin: &str,
    ) -> Result<()> {
        let key = WordKey::new(simplified, pinyin)?;
        self.change(|state| {
            let index = state.index(id)?;
            let data = &mut state.accounts[index].data;
            data.temporary_words.remove(temporary_index(data, &key)?);
            state
                .ignored_temporary_words
                .entry(id)
                .or_default()
                .insert(key);
            Ok(())
        })
    }

    /// Remove a pending observation and allow the key to be collected again.
    pub fn delete_temporary_word(
        &self,
        id: AccountId,
        simplified: &str,
        pinyin: &str,
    ) -> Result<()> {
        let key = WordKey::new(simplified, pinyin)?;
        self.update_profile(id, |data| {
            data.temporary_words.remove(temporary_index(data, &key)?);
            Ok(())
        })
    }

    /// Clear pending observations while retaining the account's ignored keys.
    pub fn clear_temporary_words(&self, id: AccountId) -> Result<()> {
        self.update_profile(id, |data| {
            data.temporary_words.clear();
            Ok(())
        })
    }

    /// Return the formal user dictionary for this account.
    pub fn user_words(&self, id: AccountId) -> Result<Vec<UserWord>> {
        Ok(self.dictionary_profile(id)?.user_words)
    }

    pub fn add_user_word(&self, id: AccountId, mut item: UserWord) -> Result<()> {
        item.word = normalize_word(item.word)?;
        item.manual_weight = item.word.simplified.chars().count() == 1;
        self.update_profile(id, |data| {
            replace_user_word(data, None, item);
            Ok(())
        })
    }

    /// Replace the word and weight identified by the previous simplified form and pinyin.
    pub fn update_user_word(
        &self,
        id: AccountId,
        simplified: &str,
        pinyin: &str,
        mut replacement: UserWord,
    ) -> Result<()> {
        let key = WordKey::new(simplified, pinyin)?;
        replacement.word = normalize_word(replacement.word)?;
        replacement.manual_weight = replacement.word.simplified.chars().count() == 1;
        self.update_profile(id, |data| {
            let index = user_word_index(data, &key)?;
            replace_user_word(data, Some(index), replacement);
            Ok(())
        })
    }

    pub fn delete_user_word(&self, id: AccountId, simplified: &str, pinyin: &str) -> Result<()> {
        let key = WordKey::new(simplified, pinyin)?;
        self.update_profile(id, |data| {
            data.user_words.remove(user_word_index(data, &key)?);
            Ok(())
        })
    }

    /// Save a settings edit and apply its manual weight to all readings of the new text.
    pub fn save_dictionary_word(
        &self,
        id: AccountId,
        source: DictionaryWordSource<'_>,
        mut item: UserWord,
    ) -> Result<()> {
        item.word = normalize_word(item.word)?;
        item.manual_weight = item.word.simplified.chars().count() == 1;
        self.update_profile(id, |data| {
            let index = match source {
                DictionaryWordSource::New => None,
                DictionaryWordSource::User { simplified, pinyin } => {
                    Some(user_word_index(data, &WordKey::new(simplified, pinyin)?)?)
                }
                DictionaryWordSource::Temporary { simplified, pinyin } => {
                    data.temporary_words.remove(temporary_index(
                        data,
                        &WordKey::new(simplified, pinyin)?,
                    )?);
                    None
                }
            };
            for existing in &mut data.user_words {
                if existing.word.simplified == item.word.simplified {
                    existing.weight = item.weight;
                    existing.manual_weight = item.manual_weight;
                }
            }
            replace_user_word(data, index, item);
            Ok(())
        })
    }

    /// Append a reviewed import only if the target still matches the preview.
    /// Comparison and persistence use the same store lock.
    pub fn append_user_words_if_current(
        &self,
        id: AccountId,
        expected_name: &str,
        expected_words: &[UserWord],
        additions: &[UserWord],
    ) -> Result<bool> {
        self.change_if(|state| {
            let index = state.index(id)?;
            let profile = &mut state.accounts[index];
            if profile.name != expected_name || profile.data.user_words != expected_words {
                return Ok((false, false));
            }
            profile.data.user_words.extend_from_slice(additions);
            Ok((true, !additions.is_empty()))
        })
    }

    /// Set the manual weight (1–100) for one word and pronunciation.
    pub fn set_user_word_weight(
        &self,
        id: AccountId,
        simplified: &str,
        pinyin: &str,
        weight: u8,
    ) -> Result<()> {
        let key = WordKey::new(simplified, pinyin)?;
        self.update_profile(id, |data| {
            let index = user_word_index(data, &key)?;
            let item = &mut data.user_words[index];
            item.weight = weight;
            item.manual_weight = item.word.simplified.chars().count() == 1;
            Ok(())
        })
    }

    /// Record a new-word observation and/or a +1 learning delta for a committed
    /// candidate's simplified text. Each signal uses its account's own switch.
    /// A full section skips new keys while continuing to update existing keys.
    pub fn record_input(
        &self,
        id: AccountId,
        new_word: Option<Word>,
        learned_word: Option<&str>,
    ) -> Result<()> {
        self.record_input_with_revision(id, new_word, learned_word).map(|_| ())
    }

    /// Record input and identify the committed revisions for a caller that
    /// already applied the learning delta locally. A successful write with
    /// unavailable revision metadata returns `None`.
    pub fn record_input_with_revision(
        &self,
        id: AccountId,
        new_word: Option<Word>,
        learned_word: Option<&str>,
    ) -> Result<Option<RecordedInput>> {
        let _lock = self.lock()?;
        let before = self.snapshot_revision()?;
        let mut cache = self.lock_cache();
        // Keep edits out of the cache until the commit succeeds.
        let mut cached = self.load_cached(before.clone(), cache.take())?
            .ok_or(Error::NoValidSnapshot)?;
        let loaded = &mut cached.loaded;
        let state = &mut loaded.state;
        let index = state.index(id)?;
        let data = &mut state.accounts[index].data;

        // The loaded state is valid. Only these two collections can change.
        let mut changed = false;
        if let Some(word) = new_word.filter(|_| data.input.collect_temporary_words) {
            let word = normalize_word(word)?;
            let key = WordKey::from(&word);
            let ignored = state.ignored_temporary_words.get(&id);
            if !ignored.is_some_and(|words| words.contains(&key)) {
                changed = observe(data, word, &key);
            }
        }
        let learning = match learned_word {
            Some(word) if data.input.learning => learn(data, word)?,
            Some(_) => Learning::Skipped,
            None => Learning::Unchanged,
        };
        if changed || learning == Learning::Updated {
            state.generation = state.generation.checked_add(1).ok_or(Error::Invalid("generation"))?;
            let target = 1 - loaded.slot;
            self.save(state, target)?;
            let Ok(revision) = self.snapshot_revision() else {
                return Ok(None);
            };
            cached.revision = revision;
            loaded.slot = target;
            loaded.recovered = false;
        }
        let after = cached.revision.clone();
        *cache = Some(cached);
        Ok(Some(RecordedInput { before, after, learning_in_sync: learning != Learning::Skipped }))
    }

    fn dictionary_profile(&self, id: AccountId) -> Result<ProfileData> {
        self.snapshot()?
            .accounts
            .into_iter()
            .find(|profile| profile.id == id)
            .map(|profile| profile.data)
            .ok_or(Error::AccountNotFound(id))
    }
}

fn normalize_word(mut word: Word) -> Result<Word> {
    word.pinyin = normalize_pinyin(&word.pinyin);
    word.validate()?;
    Ok(word)
}

fn temporary_index(data: &ProfileData, key: &WordKey) -> Result<usize> {
    data.temporary_words
        .iter()
        .position(|item| key.matches(&item.word))
        .ok_or(Error::Invalid("temporary word not found"))
}

fn user_word_index(data: &ProfileData, key: &WordKey) -> Result<usize> {
    data.user_words
        .iter()
        .position(|item| key.matches(&item.word))
        .ok_or(Error::Invalid("user word not found"))
}

fn replace_user_word(data: &mut ProfileData, index: Option<usize>, item: UserWord) {
    remove_matching_temporary(data, &item.word);
    if let Some(index) = index {
        data.user_words[index] = item;
    } else {
        data.user_words.push(item);
    }
}

fn remove_matching_temporary(data: &mut ProfileData, word: &Word) {
    data.temporary_words
        .retain(|item| item.word.key() != word.key());
}

fn observe(data: &mut ProfileData, word: Word, key: &WordKey) -> bool {
    if data.user_words.iter().any(|item| key.matches(&item.word)) {
        return false;
    }
    if let Some(item) = data
        .temporary_words
        .iter_mut()
        .find(|item| key.matches(&item.word))
    {
        let previous = item.observations;
        item.observations = previous.saturating_add(1);
        return item.observations != previous;
    }
    if data.temporary_words.len() >= MAX_TEMPORARY_WORDS {
        return false;
    }
    data.temporary_words.push(TemporaryWord {
        word,
        observations: 1,
    });
    true
}

#[derive(PartialEq)]
enum Learning {
    Skipped,
    Unchanged,
    Updated,
}

fn learn(data: &mut ProfileData, word: &str) -> Result<Learning> {
    if !valid_text(word, 64) {
        return Err(Error::Invalid("frequency snapshot"));
    }
    let previous = data.frequencies.get(word).copied();
    let next = previous.unwrap_or_default().saturating_add(1);
    if previous == Some(next) {
        return Ok(Learning::Unchanged);
    }
    if previous.is_none() && data.frequencies.len() >= MAX_FREQUENCIES {
        return Ok(Learning::Skipped);
    }
    if next == 0 {
        data.frequencies.remove(word);
    } else {
        data.frequencies.insert(word.into(), next);
    }
    Ok(Learning::Updated)
}
