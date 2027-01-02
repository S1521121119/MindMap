//! 檔案與文字格式（規格 §5）。

pub mod csv;
pub mod html;
pub mod markdown;
pub mod native;
pub mod outline;
pub mod paste_text;
pub mod tree_text;

/// 讀檔警告：相同文字只留第一則。
#[derive(Default, Debug, Clone)]
pub struct Warnings(Vec<String>);

impl Warnings {
    pub fn push(&mut self, text: String) {
        if !self.0.contains(&text) {
            self.0.push(text);
        }
    }

    pub fn extend(&mut self, other: Warnings) {
        for w in other.0 {
            self.push(w);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(test)]
    pub fn list(&self) -> &[String] {
        &self.0
    }

    pub fn joined(&self) -> String {
        self.0.join("\n")
    }
}
