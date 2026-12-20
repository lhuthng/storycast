use super::*;

fn chapter(url: &str) -> Node {
    Node {
        id: NodeId::Chapter {
            id: ChapterId::from_url(url),
        },
        kind: NodeKind::Chapter,
        ordinal: 0,
        title: String::new(),
        url: Some(url.to_owned()),
        chapter: None,
        children: Vec::new(),
    }
}

fn volume(n: u32, children: Vec<Node>) -> Node {
    Node {
        id: NodeId::Volume { n },
        kind: NodeKind::Volume,
        ordinal: n,
        title: String::new(),
        url: None,
        chapter: None,
        children,
    }
}

#[test]
fn reading_order_is_the_tree_walked_depth_first() {
    let c1 = chapter("https://e.com/1");
    let c2 = chapter("https://e.com/2");
    let c3 = chapter("https://e.com/3");
    let c4 = chapter("https://e.com/4");
    let ids = [&c1, &c2, &c3, &c4].map(|n| match n.id {
        NodeId::Chapter { id } => id,
        _ => unreachable!(),
    });
    let book = Book {
        title: "t".to_owned(),
        source: "https://e.com".to_owned(),
        tree: vec![
            volume(
                1,
                vec![volume(10, vec![c1.clone(), c2.clone()]), c3.clone()],
            ),
            c4.clone(),
        ],
    };
    assert_eq!(book.chapters(), ids);
    assert_eq!(book.find(NodeId::Chapter { id: ids[2] }), Some(&c3));
    let inner = book.find(NodeId::Volume { n: 10 }).unwrap();
    assert_eq!(inner.children, vec![c1, c2]);
    assert_eq!(book.find(NodeId::Volume { n: 99 }), None);
}

/// A flat book whose chapters are the ones named, in that order.
fn tree(title: &str, chapters: &[(&str, &str)]) -> Book {
    Book {
        title: title.to_owned(),
        source: "https://e.com/".to_owned(),
        tree: chapters
            .iter()
            .enumerate()
            .map(|(at, (url, title))| Node {
                id: NodeId::Chapter {
                    id: ChapterId::from_url(url),
                },
                kind: NodeKind::Chapter,
                ordinal: at as u32 + 1,
                title: (*title).to_owned(),
                url: Some((*url).to_owned()),
                chapter: None,
                children: Vec::new(),
            })
            .collect(),
    }
}

#[test]
fn a_first_crawl_takes_the_tree_as_it_comes() {
    let found = tree(
        "Sách",
        &[("https://e.com/1", "One"), ("https://e.com/2", "Two")],
    );
    assert_eq!(Book::reconcile(None, found.clone()), found);
}

#[test]
fn a_recrawl_appends_new_chapters_and_keeps_the_rest() {
    let before = tree(
        "Sách cũ",
        &[("https://e.com/1", "Old one"), ("https://e.com/2", "Two")],
    );
    let found = tree(
        "Sách",
        &[
            ("https://e.com/2", "Two anew"),
            ("https://e.com/3", "Three"),
            ("https://e.com/1", "One anew"),
        ],
    );
    let after = Book::reconcile(Some(&before), found);
    // The book keeps its order; the new chapter joins the end.
    let mut order = before.chapters();
    order.push(ChapterId::from_url("https://e.com/3"));
    assert_eq!(after.chapters(), order);
    let titles: Vec<&str> = after.tree.iter().map(|node| node.title.as_str()).collect();
    assert_eq!(titles, ["One anew", "Two anew", "Three"]);
    assert_eq!(after.title, "Sách");
}

#[test]
fn an_empty_book_has_no_chapters_and_is_a_contract() {
    let book = Book::empty("mybook");
    assert_eq!(book.title, "mybook");
    assert!(book.chapters().is_empty());
    assert_eq!(Book::NAME, "Book");
    let text = serde_json::to_string(&book).unwrap();
    assert_eq!(serde_json::from_str::<Book>(&text).unwrap(), book);
}
