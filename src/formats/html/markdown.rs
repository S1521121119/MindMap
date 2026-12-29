//! 節點文件的 Markdown 轉 HTML：mermaid 區塊轉成內嵌 SVG，本機圖片轉成 data URI。

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

/// `load_image` 收到圖片的相對（或本機）路徑，回傳 data URI；回 None 就保留原路徑。
pub fn to_html(md: &str, load_image: &mut dyn FnMut(&str) -> Option<String>) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let mut events = Vec::new();
    // 正在收集的 mermaid 原始碼。
    let mut mermaid: Option<String> = None;
    for event in Parser::new_ext(md, options) {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))) if is_mermaid(&lang) => {
                mermaid = Some(String::new());
            }
            Event::End(TagEnd::CodeBlock) if mermaid.is_some() => {
                let source = mermaid.take().unwrap_or_default();
                events.push(Event::Html(render_mermaid(&source).into()));
            }
            Event::Text(text) if mermaid.is_some() => {
                if let Some(source) = mermaid.as_mut() {
                    source.push_str(&text);
                }
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let dest_url = if is_local(&dest_url) { load_image(&dest_url).map_or(dest_url, CowStr::from) } else { dest_url };
                events.push(Event::Start(Tag::Image { link_type, dest_url, title, id }));
            }
            other => events.push(other),
        }
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

fn is_mermaid(lang: &str) -> bool {
    lang.split_whitespace().next().is_some_and(|l| l.eq_ignore_ascii_case("mermaid"))
}

/// 轉不出圖時不讓匯出失敗：原始碼與錯誤訊息照樣放進頁面。
fn render_mermaid(source: &str) -> String {
    match mermaid_rs_renderer::render(source) {
        Ok(svg) => format!("<div class=\"mermaid\">{svg}</div>\n"),
        Err(e) => format!(
            "<pre class=\"mermaid-error\"><code>{}</code>\n<span class=\"err\">{}</span></pre>\n",
            escape(source),
            escape(&e.to_string())
        ),
    }
}

/// 沒有協定（或只是 Windows 磁碟機代號）的路徑視為本機檔；http(s)、data、file、錨點都保留。
pub fn is_local(dest: &str) -> bool {
    if dest.is_empty() || dest.starts_with("//") || dest.starts_with('#') {
        return false;
    }
    match dest.find(':') {
        Some(i) => i == 1 && dest.as_bytes()[0].is_ascii_alphabetic(),
        None => true,
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(md: &str) -> String {
        to_html(md, &mut |_| None)
    }

    #[test]
    fn mermaid_block_becomes_inline_svg() {
        let out = convert("前言\n\n```mermaid\nflowchart LR\n  A[開始] --> B[結束]\n```\n");
        assert!(out.contains("<div class=\"mermaid\"><svg"), "{out}");
        assert!(!out.contains("<pre"), "{out}");
    }

    #[test]
    fn bad_mermaid_keeps_escaped_source_and_error() {
        let out = convert("```mermaid\nthis is <not> & a diagram\n```\n");
        assert!(out.contains("class=\"mermaid-error\""), "{out}");
        assert!(out.contains("this is &lt;not&gt; &amp; a diagram"), "{out}");
        assert!(out.contains("class=\"err\""), "{out}");
    }

    #[test]
    fn other_code_blocks_stay_code() {
        let out = convert("```rust\nlet a = 1 < 2;\n```\n");
        assert!(out.contains("<pre><code class=\"language-rust\">let a = 1 &lt; 2;"), "{out}");
    }

    #[test]
    fn local_image_uses_loader_and_remote_is_untouched() {
        let mut asked = Vec::new();
        let mut loader = |path: &str| {
            asked.push(path.to_string());
            Some("data:image/png;base64,AAAA".to_string())
        };
        let out = to_html(
            "![圖](img/a.png)\n\n![網](https://example.com/b.png)\n\n![內](data:image/gif;base64,R0lG)\n",
            &mut loader,
        );
        assert!(out.contains("src=\"data:image/png;base64,AAAA\""), "{out}");
        assert!(out.contains("src=\"https://example.com/b.png\""), "{out}");
        assert!(out.contains("src=\"data:image/gif;base64,R0lG\""), "{out}");
        assert_eq!(asked, ["img/a.png"]);
    }

    #[test]
    fn unloadable_image_keeps_original_path() {
        assert!(convert("![x](missing.png)").contains("src=\"missing.png\""));
    }

    #[test]
    fn tables_tasklists_and_strikethrough_render() {
        let out = convert("| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] 完成\n\n~~舊~~\n");
        assert!(out.contains("<table>"), "{out}");
        assert!(out.contains("type=\"checkbox\""), "{out}");
        assert!(out.contains("<del>舊</del>"), "{out}");
    }

    #[test]
    fn local_path_detection() {
        assert!(is_local("a.png") && is_local("../a.png") && is_local("C:\\x\\a.png") && is_local("a%20b.png"));
        assert!(!is_local("http://x/a.png") && !is_local("data:image/png;base64,AA") && !is_local("//cdn/a.png"));
        assert!(!is_local("") && !is_local("#top") && !is_local("file:///a.png"));
    }
}
