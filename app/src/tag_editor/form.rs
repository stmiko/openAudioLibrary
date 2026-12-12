//! Entry status of the Tag Editor page, without file and screen access.

#![forbid(unsafe_code)]

use super::fields::{validate, Changes, Field, Fields, Picture};

/// Entries to a loaded file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    /// One text per field in the order of [`Field::ALL`].
    texts: [String; 7],
    cover: Option<Picture>,
}

fn slot(field: Field) -> usize {
    Field::ALL
        .iter()
        .position(|&f| f == field)
        .unwrap_or_default()
}

impl Form {
    pub fn from_fields(fields: &Fields) -> Self {
        let mut form = Form {
            texts: Default::default(),
            cover: fields.cover.clone(),
        };
        for field in Field::ALL {
            if let Some(text) = form.texts.get_mut(slot(field)) {
                fields.get(field).unwrap_or_default().clone_into(text);
            }
        }
        form
    }

    /// Text of a field for editing.
    pub fn text_mut(&mut self, field: Field) -> Option<&mut String> {
        self.texts.get_mut(slot(field))
    }

    pub fn cover(&self) -> Option<&Picture> {
        self.cover.as_ref()
    }

    pub fn set_cover(&mut self, cover: Option<Picture>) {
        self.cover = cover;
    }

    /// The inputs as information, adjusted as when reading.
    pub fn fields(&self) -> Fields {
        let mut fields = Fields::default();
        for field in Field::ALL {
            fields.set(field, self.texts.get(slot(field)).cloned());
        }
        fields.cover.clone_from(&self.cover);
        fields
    }

    pub fn changes(&self, loaded: &Fields) -> Changes {
        Changes::between(loaded, &self.fields())
    }

    pub fn is_dirty(&self, loaded: &Fields) -> bool {
        !self.changes(loaded).is_empty()
    }

    /// Errors in changed fields. Unchanged values are not checked: they are already in the
    /// file (for example, a date with a month in a Vorbis comment) and are not rewritten.
    pub fn errors(&self, loaded: &Fields) -> Vec<(Field, String)> {
        let changes = self.changes(loaded);
        Field::ALL
            .into_iter()
            .filter(|&field| changes.text(field).is_some())
            .filter_map(|field| {
                let text = self.texts.get(slot(field))?;
                validate(field, text).err().map(|error| (field, error))
            })
            .collect()
    }

    /// Save is possible if something is changed and all changed fields are valid.
    pub fn can_save(&self, loaded: &Fields) -> bool {
        self.is_dirty(loaded) && self.errors(loaded).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag_editor::testdata;

    fn loaded() -> Fields {
        let mut fields = Fields::default();
        fields.set(Field::Title, Some("Titel".into()));
        // So a date can be in a Vorbis comment.
        fields.set(Field::Year, Some("2001-05-03".into()));
        fields
    }

    #[test]
    fn an_unchanged_form_cannot_be_saved() {
        let loaded = loaded();
        let form = Form::from_fields(&loaded);
        assert!(!form.is_dirty(&loaded));
        assert!(!form.can_save(&loaded));
        // An existing date with month does not block anything as long as it is not changed.
        assert_eq!(form.errors(&loaded), Vec::<(Field, String)>::new());
        assert_eq!(form.fields(), loaded);
    }

    #[test]
    fn whitespace_alone_is_no_change() {
        let loaded = loaded();
        let mut form = Form::from_fields(&loaded);
        form.text_mut(Field::Title).unwrap().push_str("  ");
        form.text_mut(Field::Genre).unwrap().push(' ');
        assert!(!form.is_dirty(&loaded));
    }

    #[test]
    fn changed_fields_are_validated() {
        let loaded = loaded();
        let mut form = Form::from_fields(&loaded);
        *form.text_mut(Field::Year).unwrap() = "98".into();
        *form.text_mut(Field::Track).unwrap() = "3/2".into();
        assert!(form.is_dirty(&loaded));
        let fields: Vec<Field> = form.errors(&loaded).into_iter().map(|(f, _)| f).collect();
        assert_eq!(fields, [Field::Year, Field::Track]);
        assert!(!form.can_save(&loaded));
        *form.text_mut(Field::Year).unwrap() = "1998".into();
        *form.text_mut(Field::Track).unwrap() = "2/3".into();
        assert!(form.can_save(&loaded));
        // Empty removes a field and is always valid.
        *form.text_mut(Field::Year).unwrap() = String::new();
        assert!(form.can_save(&loaded));
        assert_eq!(form.changes(&loaded).text(Field::Year), Some(None));
    }

    #[test]
    fn cover_edits_count_as_changes() {
        let loaded = loaded();
        let mut form = Form::from_fields(&loaded);
        form.set_cover(Some(testdata::jpeg()));
        assert!(form.can_save(&loaded));
        assert_eq!(form.changes(&loaded).summary(), "Cover");
        form.set_cover(None);
        assert!(!form.is_dirty(&loaded));
    }
}
