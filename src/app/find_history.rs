//! 尋找與取代用過的文字：只放在記憶體，程式關閉就沒了。最新的在最前面，各最多 [`MAX`] 筆。

const MAX: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Query,
    Replacement,
}

#[derive(Default)]
pub struct History {
    query: Vec<String>,
    replacement: Vec<String>,
}

impl History {
    pub fn list(&self, field: Field) -> &[String] {
        match field {
            Field::Query => &self.query,
            Field::Replacement => &self.replacement,
        }
    }

    fn list_mut(&mut self, field: Field) -> &mut Vec<String> {
        match field {
            Field::Query => &mut self.query,
            Field::Replacement => &mut self.replacement,
        }
    }

    /// 放到最前面；重複的拿掉，超過上限的最舊項目被擠掉。
    pub fn add(&mut self, field: Field, text: &str) {
        if text.is_empty() {
            return;
        }
        let list = self.list_mut(field);
        list.retain(|t| t != text);
        list.insert(0, text.to_string());
        list.truncate(MAX);
    }

    pub fn clear(&mut self, field: Field) {
        self.list_mut(field).clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_first_without_duplicates() {
        let mut h = History::default();
        for i in 0..12 {
            h.add(Field::Query, &format!("t{i}"));
        }
        h.add(Field::Query, "t5");
        h.add(Field::Query, "");
        let list = h.list(Field::Query);
        assert_eq!((list.len(), list[0].as_str()), (MAX, "t5"));
        assert!(h.list(Field::Replacement).is_empty());
        h.clear(Field::Query);
        assert!(h.list(Field::Query).is_empty());
    }
}
