//! `html.select`: what a CSS selector finds in a page, as plain data.

use std::collections::BTreeMap;

use scraper::{ElementRef, Html, Node, Selector};

/// One element a selector matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The text inside, tags dropped: a line ends where a block or `<br>` ends
    /// or where the source has a line break; each line's whitespace is folded
    /// to single spaces and trimmed, and empty lines are dropped.
    pub text: String,
    pub attrs: BTreeMap<String, String>,
    /// The element with its tags, as HTML.
    pub html: String,
}

/// Every element `selector` matches in `document`, in document order.
pub fn select(document: &str, selector: &str) -> Result<Vec<Found>, String> {
    let parsed = Selector::parse(selector)
        .map_err(|e| format!("{selector:?} is not a CSS selector: {e}"))?;
    Ok(Html::parse_document(document)
        .select(&parsed)
        .map(found)
        .collect())
}

fn found(element: ElementRef<'_>) -> Found {
    let mut raw = String::new();
    gather(element, &mut raw);
    Found {
        text: lines(&raw),
        attrs: element
            .value()
            .attrs()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        html: element.html(),
    }
}

/// The text inside an element. A `<br>` and the end of a block element end a line.
fn gather(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(inner) => {
                if inner.name() == "br" {
                    out.push('\n');
                    continue;
                }
                if let Some(inner) = ElementRef::wrap(child) {
                    gather(inner, out);
                }
                if is_block(inner.name()) {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
}

/// One line per block or source line: empty lines dropped, the rest folded and trimmed.
fn lines(raw: &str) -> String {
    raw.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The elements whose end breaks a line in the text.
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tr"
            | "ul"
    )
}

#[cfg(test)]
mod tests;
