use super::*;

const FILE: &str = r#"# German translation
msgid ""
msgstr ""
"Language: de\n"
"Content-Type: text/plain; charset=UTF-8\n"

# checked by Anna
#. kind item, entry sword
#: items.toml:3
#, fuzzy, icu-format
#| msgid "A sword"
msgctxt "item.sword.name"
msgid "Sword"
msgstr "Schw"
"ert"

msgctxt "text.quote"
msgid "Say \"hi\"\n"
msgstr ""

#~ msgctxt "item.old.name"
#~ msgid "Old"
#~ msgstr "Alt"
"#;

#[test]
fn entries_keep_comments_flags_and_previous_messages() {
    let file = parse_po(FILE).unwrap();
    assert_eq!(file.header("language"), Some("de"));
    assert_eq!(file.entries.len(), 4);
    let sword = &file.entries[1];
    assert_eq!(sword.comments, ["checked by Anna"]);
    assert_eq!(sword.extracted, ["kind item, entry sword"]);
    assert_eq!(sword.references, ["items.toml:3"]);
    assert_eq!(sword.flags, ["fuzzy", "icu-format"]);
    assert!(sword.fuzzy());
    assert_eq!(sword.previous_id.as_deref(), Some("A sword"));
    assert_eq!(sword.context.as_deref(), Some("item.sword.name"));
    assert_eq!(sword.id, "Sword");
    assert_eq!(sword.text, "Schwert");
    assert_eq!((sword.line, sword.text_line), (7, 14));
    let quote = &file.entries[2];
    assert_eq!(quote.id, "Say \"hi\"\n");
    assert!(quote.text.is_empty() && !quote.fuzzy());
    let old = &file.entries[3];
    assert!(old.obsolete);
    assert_eq!(old.text, "Alt");
}

#[test]
fn entries_without_blank_lines_between_them_split_at_the_next_keyword() {
    let file = parse_po(
        "msgctxt \"a\"\nmsgid \"x\"\nmsgstr \"1\"\nmsgctxt \"b\"\nmsgid \"x\"\nmsgstr \"2\"\n",
    )
    .unwrap();
    let keys: Vec<_> = file.entries.iter().map(|e| e.context.as_deref()).collect();
    assert_eq!(keys, [Some("a"), Some("b")]);
}

#[test]
fn gettext_plurals_are_marked() {
    let file = parse_po(
        "msgctxt \"a\"\nmsgid \"x\"\nmsgid_plural \"xs\"\nmsgstr[0] \"1\"\nmsgstr[1] \"2\"\n",
    )
    .unwrap();
    assert!(file.entries[0].gettext_plural);
}

#[test]
fn broken_files_report_their_line() {
    let truncated =
        parse_po("msgctxt \"a\"\nmsgid \"x\"\nmsgstr \"1\"\n\nmsgctxt \"b\"\nmsgid \"y\"\n")
            .unwrap_err();
    assert_eq!(truncated.line, 6);
    assert!(truncated.message.contains("truncated"), "{truncated:?}");
    assert_eq!(parse_po("msgid \"open\nmsgstr \"\"\n").unwrap_err().line, 1);
    assert_eq!(
        parse_po("msgid \"a\"\nmsgstr \"\\q\"\n").unwrap_err().line,
        2
    );
    assert_eq!(
        parse_po("msgid \"a\"\nmsgtext \"b\"\n").unwrap_err().line,
        2
    );
    assert_eq!(parse_po("\"stray\"\n").unwrap_err().line, 1);
}
