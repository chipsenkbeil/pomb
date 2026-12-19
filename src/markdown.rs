use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use ammonia::Builder;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd, html};
use rand::Rng;
use sha2::{Digest, Sha256};

use crate::models::TaskAttachment;

/// Allowlist for rendered markdown: no `input`, `img`, `style` or script-capable markup. The only
/// images a rendering holds are the ones [`render_in`] puts in after sanitizing.
static SANITIZER: LazyLock<Builder<'static>> = LazyLock::new(|| {
    let mut builder = Builder::default();
    builder
        .rm_tags(["img"])
        .add_tags(["del", "table", "thead", "tbody", "tr", "th", "td"])
        .add_tag_attributes("th", ["align"])
        .add_tag_attributes("td", ["align"])
        .set_tag_attribute_value("a", "target", "_blank")
        .link_rel(Some("noopener noreferrer"))
        .url_schemes(HashSet::from(["http", "https", "mailto"]));
    builder
});

/// Represents whether the task-list boxes of a rendering can be clicked.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Boxes {
    /// Every box is disabled, as in a comment or for a viewer who cannot edit.
    Disabled,
    /// Every box is enabled, for a viewer who may tick it.
    Tickable,
}

/// The task a rendering belongs to, which decides the attachment images it may show.
#[derive(Copy, Clone, Debug)]
pub struct Scope<'a> {
    /// The id of the task whose text is rendered.
    pub task_id: &'a str,
    /// The attachments that task holds.
    pub attachments: &'a [TaskAttachment],
    /// The ids of those attachments whose bytes the image route serves.
    pub servable: &'a HashSet<String>,
    /// The board's commit URL template, which turns a commit hash in the text into a link.
    pub commit_url_template: Option<&'a str>,
    /// The card-shaped words of the text that name a card or comment the reader can see, which
    /// link to their card. Any other card-shaped word is read as a commit hash.
    pub cards: &'a HashSet<String>,
}

impl Scope<'_> {
    /// Returns the id `![alt](attachment:ID)` names when the task holds an attachment of that id
    /// and the image route serves its bytes.
    fn image_id(&self, dest: &str) -> Option<String> {
        let id = dest.strip_prefix("attachment:")?;
        self.attachments
            .iter()
            .any(|a| a.id == id && self.servable.contains(id))
            .then(|| id.to_string())
    }
}

/// Returns the parser options both [`render`] and [`toggle`] read the source with.
fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// Renders `source` as sanitized HTML with disabled task-list boxes, safe to emit without further
/// escaping.
pub fn render(source: &str) -> String {
    render_with(source, Boxes::Disabled, None)
}

/// Renders `source` like [`render`], with `![alt](attachment:ID)` showing the image attachment `ID`
/// of the task in `scope` as an `img` that loads from the image route, and any other image as a
/// link to its source.
#[must_use]
pub fn render_in(source: &str, scope: Scope<'_>) -> String {
    render_with(source, Boxes::Disabled, Some(scope))
}

/// Renders `source` like [`render_in`], with the task-list boxes enabled so a click can tick them.
#[must_use]
pub fn render_tickable_in(source: &str, scope: Scope<'_>) -> String {
    render_with(source, Boxes::Tickable, Some(scope))
}

/// Returns the ids of the attachments `source` shows as images with `![alt](attachment:ID)`,
/// which a code block or a code span never does.
#[must_use]
pub fn attachment_ids(source: &str) -> HashSet<String> {
    Parser::new_ext(source, options())
        .filter_map(|event| match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                dest_url.strip_prefix("attachment:").map(str::to_string)
            }
            _ => None,
        })
        .collect()
}

/// Returns the card-shaped words of `source` that [`render_in`] would turn into a card link if they
/// named a card, which a code block, a code span, a link or an image never holds.
#[must_use]
pub fn card_id_words(source: &str) -> HashSet<String> {
    let mut inert = 0usize;
    let mut found = HashSet::new();
    for event in Parser::new_ext(source, options()) {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => inert += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => {
                inert = inert.saturating_sub(1);
            }
            Event::Text(text) if inert == 0 => {
                found.extend(
                    words(&text)
                        .map(|(_, word)| word)
                        .filter(|word| is_card_id(word))
                        .map(str::to_string),
                );
            }
            _ => {}
        }
    }
    found
}

/// Returns the lowercase hex SHA-256 of `source`, which names one revision of a description.
pub fn hash(source: &str) -> String {
    format!("{:x}", Sha256::digest(source.as_bytes()))
}

/// Returns `source` with its `index`-th task-list box set to `checked`, or [`None`] when it has
/// fewer boxes.
///
/// Boxes are found by their source offset in the same parse [`render`] numbers them by, so text
/// that only looks like a box, in a code block for instance, never counts. Only the one byte
/// between the brackets changes.
pub fn toggle(source: &str, index: usize, checked: bool) -> Option<String> {
    let (_, range) = Parser::new_ext(source, options())
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::TaskListMarker(_)))
        .nth(index)?;
    let open = range.start + source.get(range.clone())?.find('[')?;
    let mark = open + 1;
    if !matches!(source.as_bytes().get(mark)?, b' ' | b'x' | b'X') {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    out.push_str(&source[..mark]);
    out.push(if checked { 'x' } else { ' ' });
    out.push_str(&source[mark + 1..]);
    Some(out)
}

/// Task-list boxes are marked with a random token drawn for this call, so source text cannot
/// produce it. The marker survives sanitizing and becomes a checkbox afterwards, numbered by its
/// place among the boxes. An image of the task becomes a marker the same way and an `img` after
/// sanitizing. Every other image becomes a link to its source.
fn render_with(source: &str, boxes: Boxes, scope: Option<Scope<'_>>) -> String {
    let token = format!("cf{:032x}", rand::thread_rng().r#gen::<u128>());
    let mut next = 0usize;
    let mut images: Vec<(String, String)> = Vec::new();
    let mut capture: Option<(String, String, usize)> = None;
    let mut events = Vec::new();
    let template = scope.and_then(|s| s.commit_url_template);
    let mut inert = 0usize;
    for event in Parser::new_ext(source, options()) {
        if let Some((id, alt, depth)) = capture.as_mut() {
            match event {
                Event::Start(Tag::Image { .. }) => *depth += 1,
                Event::End(TagEnd::Image) if *depth > 0 => *depth -= 1,
                Event::End(TagEnd::Image) => {
                    events.push(Event::Text(format!("{token}g{}_", images.len()).into()));
                    images.push((std::mem::take(id), std::mem::take(alt)));
                    capture = None;
                }
                Event::Text(text) | Event::Code(text) => alt.push_str(&text),
                Event::SoftBreak | Event::HardBreak => alt.push(' '),
                _ => {}
            }
            continue;
        }
        events.push(match event {
            Event::TaskListMarker(checked) => {
                let state = if checked { 'x' } else { 'o' };
                let marker = format!("{token}{state}{next}_");
                next += 1;
                Event::Text(marker.into())
            }
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                if let Some(image) = scope.as_ref().and_then(|s| s.image_id(&dest_url)) {
                    capture = Some((image, String::new(), 0));
                    continue;
                }
                inert += 1;
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                })
            }
            Event::End(TagEnd::Image) => {
                inert = inert.saturating_sub(1);
                Event::End(TagEnd::Link)
            }
            Event::Start(Tag::Link { .. } | Tag::CodeBlock(_)) => {
                inert += 1;
                event
            }
            Event::End(TagEnd::Link | TagEnd::CodeBlock) => {
                inert = inert.saturating_sub(1);
                event
            }
            Event::Text(text) if inert == 0 && scope.is_some() => {
                let cards = scope.map(|s| s.cards);
                push_word_links(&text, template, cards, &mut events);
                continue;
            }
            other => other,
        });
    }
    let mut unsafe_html = String::new();
    html::push_html(&mut unsafe_html, events.into_iter());
    let clean = SANITIZER.clean(&unsafe_html).to_string();
    let task_id = scope.map_or("", |scope| scope.task_id);
    let shown = put_images(&clean, &token, task_id, &images);
    put_boxes(&shown, &token, boxes)
}

/// Returns the words of `text` with their byte offsets, a word being a run of alphanumeric
/// characters and underscores.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut word_start = None;
    text.char_indices()
        .chain([(text.len(), ' ')])
        .filter_map(move |(at, c)| {
            let in_word = c.is_alphanumeric() || c == '_';
            match (word_start, in_word) {
                (None, true) => {
                    word_start = Some(at);
                    None
                }
                (Some(start), false) => {
                    word_start = None;
                    Some((start, &text[start..at]))
                }
                _ => None,
            }
        })
}

/// Pushes `text` onto `events`, with each word of `cards` in it turned into a link to its card
/// and, when `template` is given, each other commit hash into a link to `template` with `{hash}`
/// replaced by the hash.
fn push_word_links(
    text: &str,
    template: Option<&str>,
    cards: Option<&HashSet<String>>,
    events: &mut Vec<Event<'_>>,
) {
    let mut last = 0;
    for (start, word) in words(text) {
        let dest = if is_card_id(word) && cards.is_some_and(|cards| cards.contains(word)) {
            format!("/t/{word}")
        } else if let Some(template) = template
            && is_commit_hash(word)
        {
            template.replace("{hash}", word)
        } else {
            continue;
        };
        if start > last {
            events.push(Event::Text(text[last..start].to_string().into()));
        }
        events.push(Event::Start(Tag::Link {
            link_type: LinkType::Inline,
            dest_url: dest.into(),
            title: "".into(),
            id: "".into(),
        }));
        events.push(Event::Text(word.to_string().into()));
        events.push(Event::End(TagEnd::Link));
        last = start + word.len();
    }
    if last < text.len() {
        events.push(Event::Text(text[last..].to_string().into()));
    }
}

/// Returns whether `word` is 8 lowercase hex digits with at least one decimal digit and one letter,
/// so a number such as `20261119` or a word such as `deadbeef` is never taken for a card id.
#[must_use]
fn is_card_id(word: &str) -> bool {
    word.len() == 8
        && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_lowercase())
}

/// The fewest hex digits a word needs to be taken for a commit hash.
const MIN_COMMIT_HASH_LEN: usize = 7;

/// The most hex digits a word may have to be taken for a commit hash, the length of a full SHA-1.
const MAX_COMMIT_HASH_LEN: usize = 40;

/// Returns whether `word` is 7 to 40 hex digits with at least one decimal digit, so a word such as
/// `defaced` is never taken for a hash.
#[must_use]
fn is_commit_hash(word: &str) -> bool {
    (MIN_COMMIT_HASH_LEN..=MAX_COMMIT_HASH_LEN).contains(&word.len())
        && word.bytes().all(|b| b.is_ascii_hexdigit())
        && word.bytes().any(|b| b.is_ascii_digit())
}

/// Replaces each image marker `token` left in `clean` with an `img` that loads the image from the
/// image route of task `task_id`.
fn put_images(clean: &str, token: &str, task_id: &str, images: &[(String, String)]) -> String {
    let prefix = format!("{token}g");
    let mut out = String::with_capacity(clean.len());
    let mut rest = clean;
    while let Some(at) = rest.find(&prefix) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + prefix.len()..];
        let parsed = tail.split_once('_').and_then(|(index, after)| {
            let (id, alt) = images.get(index.parse::<usize>().ok()?)?;
            Some((id, alt, after))
        });
        let Some((id, alt, after)) = parsed else {
            rest = tail;
            continue;
        };
        let alt = ammonia::clean_text(alt);
        let _ = write!(
            out,
            r#"<img src="/api/tasks/{task_id}/attachments/{id}/image" alt="{alt}" loading="lazy">"#
        );
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Replaces each marker `token` left in `clean` with its checkbox.
fn put_boxes(clean: &str, token: &str, boxes: Boxes) -> String {
    let disabled = match boxes {
        Boxes::Disabled => " disabled",
        Boxes::Tickable => "",
    };
    let mut out = String::with_capacity(clean.len());
    let mut rest = clean;
    while let Some(at) = rest.find(token) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + token.len()..];
        let parsed = tail.split_once('_').and_then(|(spec, after)| {
            let (state, index) = spec.split_at_checked(1)?;
            let index = index.parse::<usize>().ok()?;
            Some((state == "x", index, after))
        });
        let Some((checked, index, after)) = parsed else {
            rest = tail;
            continue;
        };
        let checked = if checked { " checked" } else { "" };
        let _ = write!(
            out,
            r#"<input type="checkbox"{disabled}{checked} data-checklist-index="{index}"> "#
        );
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::RoleStamp;

    #[test]
    fn render_should_strip_script_handlers_and_javascript_links() {
        let out = render(
            "<script>alert(1)</script>\n\n<img src=x onerror=\"alert(2)\">\n\n[x](javascript:alert(3))\n\n<a href=\"javascript:alert(4)\" onclick=\"z()\">y</a>",
        );
        assert!(!out.contains("<script"), "{out}");
        assert!(!out.contains("onerror"), "{out}");
        assert!(!out.contains("onclick"), "{out}");
        assert!(!out.contains("javascript:"), "{out}");
    }

    #[test]
    fn render_should_open_links_with_noopener_noreferrer() {
        let out = render("[a](https://example.com)");
        assert!(out.contains(r#"href="https://example.com""#), "{out}");
        assert!(out.contains(r#"rel="noopener noreferrer""#), "{out}");
        assert!(out.contains(r#"target="_blank""#), "{out}");
    }

    #[test]
    fn render_should_force_blank_target_over_a_raw_target() {
        let out = render(r#"<a href="https://example.com" target="_self">x</a>"#);
        assert!(out.contains(r#"target="_blank""#), "{out}");
        assert!(!out.contains("_self"), "{out}");
        assert!(out.contains(r#"rel="noopener noreferrer""#), "{out}");
    }

    #[test]
    fn render_should_show_tables_code_blocks_and_task_lists() {
        let out = render(
            "|a|b|\n|-|-|\n|1|2|\n\n```rust\nlet x = 1;\n```\n\n- [x] done\n- [ ] todo\n\n~~gone~~",
        );
        assert!(
            out.contains("<table>") && out.contains("<td>1</td>"),
            "{out}"
        );
        assert!(
            out.contains("<pre><code") && out.contains("let x = 1;"),
            "{out}"
        );
        assert!(out.contains("<del>gone</del>"), "{out}");
    }

    #[test]
    fn render_should_disable_task_list_boxes() {
        let out = render("- [x] done\n- [ ] todo");
        assert!(
            out.contains(
                r#"<input type="checkbox" disabled checked data-checklist-index="0"> done"#
            ),
            "{out}"
        );
        assert!(
            out.contains(r#"<input type="checkbox" disabled data-checklist-index="1"> todo"#),
            "{out}"
        );
    }

    #[test]
    fn render_should_number_the_boxes() {
        let out = render("- [x] a\n  - [ ] b\n- [ ] c");
        for (index, state) in [(0, " checked"), (1, ""), (2, "")] {
            let tag = format!(
                r#"<input type="checkbox" disabled{state} data-checklist-index="{index}">"#
            );
            assert!(out.contains(&tag), "{tag} in {out}");
        }
    }

    #[test]
    fn render_tickable_should_leave_the_boxes_enabled() {
        let scope = Scope {
            task_id: "t",
            attachments: &[],
            servable: &HashSet::new(),
            commit_url_template: None,
            cards: &HashSet::new(),
        };
        let out = render_tickable_in("- [ ] a", scope);
        assert!(
            out.contains(r#"<input type="checkbox" data-checklist-index="0"> a"#),
            "{out}"
        );
        assert!(!out.contains("disabled"), "{out}");
    }

    #[test]
    fn render_should_not_number_boxes_in_code() {
        let out = render("```\n- [ ] not a box\n```\n\n    - [ ] nor this\n\n- [ ] real");
        assert_eq!(out.matches("<input").count(), 1, "{out}");
        assert!(out.contains(r#"data-checklist-index="0""#), "{out}");
    }

    #[test]
    fn render_should_not_let_source_forge_an_index() {
        let out = render(r#"<input type="checkbox" data-checklist-index="3">"#);
        assert!(!out.contains("<input"), "{out}");
        assert!(!out.contains("data-checklist-index"), "{out}");
    }

    #[test]
    fn hash_should_be_the_hex_sha256() {
        assert_eq!(
            hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn toggle_should_rewrite_only_the_marker_byte() {
        let source = "# T\n\n- [ ] one\n- [x] two\n";
        assert_eq!(
            toggle(source, 0, true).as_deref(),
            Some("# T\n\n- [x] one\n- [x] two\n")
        );
        assert_eq!(
            toggle(source, 1, false).as_deref(),
            Some("# T\n\n- [ ] one\n- [ ] two\n")
        );
    }

    #[test]
    fn toggle_should_skip_markers_in_fences_and_indented_code() {
        let source = "```\n- [ ] fenced\n```\n\n    - [ ] indented\n\n- [ ] real\n";
        assert_eq!(
            toggle(source, 0, true).as_deref(),
            Some("```\n- [ ] fenced\n```\n\n    - [ ] indented\n\n- [x] real\n")
        );
        assert_eq!(toggle(source, 1, true), None);
    }

    #[test]
    fn toggle_should_count_nested_boxes_in_document_order() {
        let source = "- [ ] a\n  - [ ] b\n    - [x] c\n- [ ] d\n";
        assert_eq!(
            toggle(source, 2, false).as_deref(),
            Some("- [ ] a\n  - [ ] b\n    - [ ] c\n- [ ] d\n")
        );
        assert_eq!(
            toggle(source, 3, true).as_deref(),
            Some("- [ ] a\n  - [ ] b\n    - [x] c\n- [x] d\n")
        );
    }

    #[test]
    fn toggle_should_keep_crlf_line_endings() {
        let source = "- [ ] a\r\n- [ ] b\r\n";
        assert_eq!(
            toggle(source, 1, true).as_deref(),
            Some("- [ ] a\r\n- [x] b\r\n")
        );
    }

    #[test]
    fn toggle_should_read_an_uppercase_x_and_write_a_lowercase_one() {
        assert_eq!(toggle("- [X] a", 0, false).as_deref(), Some("- [ ] a"));
        assert_eq!(toggle("- [X] a", 0, true).as_deref(), Some("- [x] a"));
    }

    #[test]
    fn toggle_should_find_a_box_after_multibyte_text() {
        let source = "héllo wörld ✓\n\n- [ ] ünï\n- [ ] 日本語\n";
        assert_eq!(
            toggle(source, 1, true).as_deref(),
            Some("héllo wörld ✓\n\n- [ ] ünï\n- [x] 日本語\n")
        );
    }

    #[test]
    fn toggle_should_refuse_an_index_past_the_last_box() {
        assert_eq!(toggle("- [ ] a", 1, true), None);
        assert_eq!(toggle("no boxes", 0, true), None);
    }

    #[test]
    fn toggle_should_ignore_a_box_that_only_looks_like_one() {
        let source = "[ ] bare\n\n- [ ]no space\n\n- [ ] real\n";
        assert_eq!(
            toggle(source, 0, true).as_deref(),
            Some("[ ] bare\n\n- [ ]no space\n\n- [x] real\n")
        );
    }

    #[test]
    fn render_should_neutralise_raw_inputs() {
        let out = render(
            "<input type=password name=p>\n\n<input type=checkbox checked>\n\n<input type=text value=x>",
        );
        assert!(!out.contains("<input"), "{out}");
        assert!(!out.contains("password"), "{out}");
    }

    #[test]
    fn render_should_not_let_source_forge_a_checkbox() {
        for source in [
            "\u{E000}x forged",
            "&#xE000;x forged",
            "&#xE000;o forged",
            "[a](https://e.com \"&#xE000;o\")",
            "<a href=\"https://e.com\" title=\"&#xE000;x\">a</a>",
        ] {
            let out = render(source);
            assert!(!out.contains("<input"), "{out}");
            if out.contains("<a ") {
                assert!(out.contains(r#"rel="noopener noreferrer""#), "{out}");
            }
        }
    }

    #[test]
    fn render_should_strip_dangerous_urls_and_elements() {
        let out = render(
            "[d](data:text/html,x) [v](vbscript:x)\n\n<p style=\"position:fixed\">s</p>\n\n<iframe src=\"https://e.com\"></iframe>\n\n<svg onload=\"x()\"><circle/></svg>\n\n<base href=\"https://e.com\">\n\n<meta http-equiv=\"refresh\" content=\"0\">",
        );
        for bad in [
            "data:",
            "vbscript:",
            "style",
            "iframe",
            "svg",
            "<base",
            "<meta",
            "onload",
        ] {
            assert!(!out.contains(bad), "{bad} in {out}");
        }
    }

    #[test]
    fn render_should_turn_images_into_links_and_drop_raw_img() {
        let out = render("![alt text](https://e.com/p.png)\n\n<img src=\"https://e.com/q.png\">");
        assert!(!out.contains("<img"), "{out}");
        assert!(
            out.contains(r#"<a href="https://e.com/p.png""#) && out.contains("alt text"),
            "{out}"
        );
    }

    #[test]
    fn render_should_escape_plain_text() {
        assert_eq!(render("a < b & c"), "<p>a &lt; b &amp; c</p>\n");
    }

    fn attachment(id: &str, mime: &str) -> TaskAttachment {
        TaskAttachment {
            id: id.to_string(),
            name: id.to_string(),
            mime: mime.to_string(),
            size: 0,
            uploaded_by: String::new(),
            token_name: None,
            parent_token: None,
            stamp: RoleStamp::default(),
            created_at: String::new(),
            sha256: None,
            url: None,
            edited_at: None,
            versions: Vec::new(),
        }
    }

    #[test]
    fn render_in_should_show_an_image_of_the_task_and_nothing_else() {
        let attachments = [
            attachment("a1", "image/png"),
            attachment("t1", "text/plain"),
        ];
        let servable = HashSet::from(["a1".to_string()]);
        let scope = Scope {
            task_id: "task9",
            attachments: &attachments,
            servable: &servable,
            commit_url_template: None,
            cards: &HashSet::new(),
        };
        let out = render_in(
            "![a *b* \"c\"](attachment:a1) ![x](attachment:t1) ![y](attachment:zz) ![z](http://e.com/p.png)",
            scope,
        );
        assert_eq!(out.matches("<img").count(), 1, "{out}");
        assert!(
            out.contains(r#"<img src="/api/tasks/task9/attachments/a1/image" alt="a&#32;b&#32;&quot;c&quot;" loading="lazy">"#),
            "{out}"
        );
        assert!(out.contains(">x</a>") && out.contains(">y</a>"), "{out}");
        assert!(!out.contains("attachment:"), "{out}");
    }

    const TEMPLATE: &str = "https://git.example.test/commit/{hash}";

    #[must_use]
    fn render_commits(source: &str, template: Option<&str>) -> String {
        render_cards(source, template, &HashSet::new())
    }

    #[must_use]
    fn render_cards(source: &str, template: Option<&str>, cards: &HashSet<String>) -> String {
        let scope = Scope {
            task_id: "t",
            attachments: &[],
            servable: &HashSet::new(),
            commit_url_template: template,
            cards,
        };
        render_in(source, scope)
    }

    #[test]
    fn render_should_link_a_commit_hash() {
        // Link a short hash and a full hash
        let out = render_commits(
            "Landed abc1234 and (0123456789abcdef0123456789abcdef01234567).",
            Some(TEMPLATE),
        );
        assert!(
            out.contains(r#"<a href="https://git.example.test/commit/abc1234""#),
            "{out}"
        );
        assert!(
            out.contains(">abc1234</a> and (<a href=\"https://git.example.test/commit/0123456789abcdef0123456789abcdef01234567\""),
            "{out}"
        );

        // Leave every word alone when no template is set
        let source =
            "Landed abc1234, 123456 and 41 digits 0123456789abcdef0123456789abcdef012345678";
        assert_eq!(render_commits(source, None), render(source));

        // Link only the hash in range when a template is set
        assert_eq!(
            render_commits(source, Some(TEMPLATE))
                .matches("<a ")
                .count(),
            1
        );
    }

    #[test]
    fn render_in_should_link_a_card_id() {
        let source = "Landed d80dd74b, 20261119, deadbeef, `d80dd74b` and [d80dd74b](https://e.com) in xd80dd74b";
        let cards = HashSet::from(["d80dd74b".to_string()]);
        let out = render_cards(source, None, &cards);
        assert!(out.contains(r#"<a href="/t/d80dd74b""#), "{out}");
        assert_eq!(out.matches("<a ").count(), 2, "{out}");
        assert!(out.contains("20261119, deadbeef,"), "{out}");
        assert!(!render(source).contains("/t/"));
    }

    #[test]
    fn render_should_link_an_unknown_card_shaped_word_as_a_commit() {
        let source = "Landed abc12345 and d80dd74b";
        let cards = HashSet::from(["d80dd74b".to_string()]);

        let out = render_cards(source, Some(TEMPLATE), &cards);
        assert!(
            out.contains(r#"<a href="https://git.example.test/commit/abc12345""#),
            "{out}"
        );
        assert!(out.contains(r#"<a href="/t/d80dd74b""#), "{out}");
        assert_eq!(out.matches("<a ").count(), 2, "{out}");

        let out = render_cards(source, None, &cards);
        assert!(out.contains("Landed abc12345 and"), "{out}");
        assert_eq!(out.matches("<a ").count(), 1, "{out}");
    }

    #[test]
    fn card_id_words_should_list_the_card_shaped_words_outside_code_and_links() {
        let words = card_id_words(
            "See d80dd74b, deadbeef and abc1234 with `1a2b3c4d`\n\n```\n5e6f7a8b\n```\n\n[9a8b7c6d](https://e.com) ![0a1b2c3d](https://e.com/p.png) 12345678",
        );
        assert_eq!(words, HashSet::from(["d80dd74b".to_string()]));
    }

    #[test]
    fn render_should_leave_hash_like_text_in_code_alone() {
        let out = render_commits(
            "`abc1234` defaced\n\n```\nabc1234\n```\n\n[abc1234](https://e.com) ![abc1234](https://e.com/p.png)",
            Some(TEMPLATE),
        );
        assert!(!out.contains("commit/"), "{out}");
        assert!(out.contains("defaced"), "{out}");
        assert_eq!(out.matches("<a ").count(), 2, "{out}");
    }

    #[test]
    fn render_in_should_keep_raw_img_and_forged_markers_out() {
        let attachments = [attachment("a1", "image/png")];
        let servable = HashSet::from(["a1".to_string()]);
        let scope = Scope {
            task_id: "t",
            attachments: &attachments,
            servable: &servable,
            commit_url_template: None,
            cards: &HashSet::new(),
        };
        let out = render_in(
            "<img src=\"/api/tasks/t/attachments/a1/image\">\n\ncf00g0_ ![a](attachment:a1)",
            scope,
        );
        assert_eq!(out.matches("<img").count(), 1, "{out}");
        assert_eq!(render("![a](attachment:a1)").matches("<img").count(), 0);
    }

    #[test]
    fn attachment_ids_should_list_the_images_outside_code() {
        let ids = |source: &str| {
            let mut ids: Vec<_> = attachment_ids(source).into_iter().collect();
            ids.sort();
            ids
        };
        assert_eq!(
            ids("a ![x](attachment:a1) ![y](attachment:a10)"),
            ["a1", "a10"]
        );
        assert!(ids("[x](attachment:a1)").is_empty());
        assert!(ids("`![x](attachment:a1)`").is_empty());
        assert!(ids("```\n![x](attachment:a1)\n```").is_empty());
    }
}
