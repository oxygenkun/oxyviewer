//! Folder and tag sessions, grid presentation, search and selection.
pub(crate) mod bursts;
pub(crate) mod catalog;
pub(crate) mod directory;
mod folders;
pub(crate) mod grid;
pub(crate) mod history;
pub(crate) mod library;
mod outline;
pub(crate) mod roots;
mod saved;
pub(crate) mod search;
pub(crate) mod selection;

use icu_collator::{
    Collator, CollatorPreferences,
    options::{CollatorOptions, Strength},
    preferences::CollationNumericOrdering,
};
use icu_locale_core::locale;

pub(crate) fn name_collator(chinese: bool) -> icu_collator::CollatorBorrowed<'static> {
    let locale = if chinese {
        locale!("zh")
    } else {
        locale!("en")
    };
    let mut preferences = CollatorPreferences::from(locale);
    preferences.numeric_ordering = Some(CollationNumericOrdering::True);
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    Collator::try_new(preferences, options).expect("bundled English and Chinese collations")
}
