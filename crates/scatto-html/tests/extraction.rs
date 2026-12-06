use scatto_html::{Document, HtmlError};

#[test]
fn repairs_an_agency_listing_and_extracts_links_in_document_order() {
    let doc = Document::parse(include_str!("fixtures/agency-list.html")).unwrap();
    let links = doc.select("main#agencies article.story > a[HREF]").unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].name(), "a");
    assert_eq!(links[0].attr("HREF"), Some("/article?id=1&edition=rome"));
    assert_eq!(links[0].attr("title"), None);
    assert_eq!(links[0].text().unwrap(), "Prima notizia");
    assert_eq!(links[1].text().unwrap(), "Seconda è notizia");

    let title = doc.select("article[data-agency = 'ANSA'] h2").unwrap();
    assert_eq!(title[0].text().unwrap(), "Politica & istituzioni");
    let list_items = doc.select("ul > li").unwrap();
    assert_eq!(list_items.len(), 2);
    assert_eq!(list_items[0].text().unwrap(), "Roma");
    assert_eq!(list_items[1].text().unwrap(), "Milano");

    let brief = doc.select("table > tbody > tr > td.brief").unwrap();
    assert_eq!(brief.len(), 1);
    assert_eq!(brief[0].text().unwrap().trim(), "Breve");
    assert_eq!(doc.select("noscript .fallback").unwrap().len(), 1);
    assert!(doc.select("template a").unwrap().is_empty());
    assert!(doc.select("script a").unwrap().is_empty());
    assert!(doc.select("article[data-agency=ansa]").unwrap().is_empty());
}

#[test]
fn descendant_matching_considers_earlier_ancestors_and_preserves_child_rules() {
    let doc = Document::parse(
        r#"<div class="outer"><div class="branch"><div><div class="branch"><span class="leaf" data-x="è &amp;">
                text
            </span></div></div></div></div>"#,
    )
    .unwrap();
    assert_eq!(doc.select(".outer > .branch .leaf").unwrap().len(), 1);
    assert!(doc.select(".outer > .branch > .leaf").unwrap().is_empty());
    assert_eq!(doc.select("DIV .leaf[data-x='è &']").unwrap().len(), 1,);
    let text = doc.select(".leaf").unwrap()[0].text().unwrap();
    assert!(text.starts_with('\n'));
    assert_eq!(text.trim(), "text");
}

#[test]
fn rejects_unsupported_and_invalid_selectors_at_the_byte_offset() {
    let doc = Document::parse("<a href=\"/\">link</a>").unwrap();
    for (selector, offset) in [
        ("", 0),
        ("a, p", 1),
        ("a:hover", 1),
        ("a + p", 2),
        ("a[href^='x']", 6),
        ("a[href='x'", 10),
        ("article >", 9),
        ("a [title='è']:", 14),
    ] {
        assert_eq!(
            doc.select(selector).unwrap_err(),
            HtmlError::InvalidSelector { offset },
            "{selector}",
        );
    }
    for selector in [
        "a".repeat(513),
        "a a a a a a a a a".to_owned(),
        "a.x.x.x.x.x.x.x.x".to_owned(),
    ] {
        assert_eq!(doc.select(&selector).unwrap_err(), HtmlError::SelectorLimit);
    }
}

#[test]
fn fails_closed_at_the_input_dom_and_extraction_limits() {
    assert_eq!(
        Document::parse(&" ".repeat(1024 * 1024 + 1)).unwrap_err(),
        HtmlError::InputLimit,
    );
    assert_eq!(
        Document::parse(&"<span></span>".repeat(16_384)).unwrap_err(),
        HtmlError::NodeLimit,
    );
    assert_eq!(
        Document::parse(&"<div>".repeat(129)).unwrap_err(),
        HtmlError::DepthLimit,
    );
    let doc = Document::parse(&"<span>x</span>".repeat(1_025)).unwrap();
    assert_eq!(doc.select("span").unwrap_err(), HtmlError::MatchLimit);

    let text = "é".repeat(32_768);
    let doc = Document::parse(&format!("<p>{text}</p>")).unwrap();
    assert_eq!(doc.select("p").unwrap()[0].text().unwrap(), text);
    let doc = Document::parse(&format!("<p>{text}x</p>")).unwrap();
    assert_eq!(
        doc.select("p").unwrap()[0].text(),
        Err(HtmlError::TextLimit)
    );
}

#[test]
fn snapshot_round_trips_dom_values_and_rejects_bad_handles_or_blobs() {
    let source = r#"<!doctype html><main><article data-id="a&amp;b"><a href="/one">Prima <b>notizia</b></a></article><template><a href="/hidden">nascosta</a></template></main>"#;
    let bytes = scatto_html::snapshot::parse(source).unwrap();
    let view = scatto_html::snapshot::DocumentView::from_bytes(&bytes).unwrap();
    let links = view.select("main article > a[href]").unwrap();
    assert_eq!(links.len(), 1);
    assert!(view.contains_element(links[0]));
    assert_eq!(view.attribute(links[0], "HREF"), Some("/one"));
    assert_eq!(view.text(links[0]).unwrap(), "Prima notizia");
    assert!(view.select("template a").unwrap().is_empty());
    assert_eq!(view.text(u32::MAX), Err(HtmlError::InvalidNode));
    assert!(scatto_html::snapshot::DocumentView::from_bytes(b"not a snapshot").is_none());

    let article = view.select("article").unwrap()[0];
    assert_eq!(view.attribute(article, "data-id"), Some("a&b"));
    let mut malformed = bytes;
    let name_offset = 32 + article as usize * 36 + 12;
    malformed[name_offset..name_offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let view = scatto_html::snapshot::DocumentView::from_bytes(&malformed).unwrap();
    assert_eq!(view.text(article), Err(HtmlError::InvalidNode));
    assert_eq!(view.select("article"), Err(HtmlError::InvalidNode));
}
