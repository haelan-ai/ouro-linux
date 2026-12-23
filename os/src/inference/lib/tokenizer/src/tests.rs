// SPDX-License-Identifier: MPL-2.0

use gguf::Value;

use super::*;

/// What `encode` gave the two prompts of
/// `clean_text_in_parts_gives_the_tokens_it_gave_whole`, whole, before text
/// came in parts.
const PINNED_CHAT: &[u32] = &[
    1, 120, 118, 104, 117, 13, 259, 264, 2, 13, 1, 100, 118, 118, 108, 118, 119, 100, 113, 119, 13,
];
const PINNED_SPLIT: &[u32] = &[259, 264, 2];

/// A header holding only a vocabulary: `<unk>`, `<s>`, `</s>`, the 256 byte
/// tokens, then `pieces` with their scores.
fn header(pieces: &[(&str, f32)], extra: Vec<(String, Value)>) -> Header {
    let mut tokens = vec!["<unk>".to_string(), "<s>".into(), "</s>".into()];
    tokens.extend((0..=255).map(|b| format!("<0x{b:02X}>")));
    let mut kinds = vec![2, 3, 3];
    kinds.extend([6; 256]);
    let mut scores = vec![0.0; tokens.len()];
    for (piece, score) in pieces {
        tokens.push(piece.to_string());
        scores.push(*score);
        kinds.push(1);
    }
    let array = |values: Vec<Value>| Value::Array(values);
    let mut metadata = vec![
        (
            "tokenizer.ggml.model".to_string(),
            Value::String("llama".into()),
        ),
        (
            "tokenizer.ggml.tokens".into(),
            array(tokens.into_iter().map(Value::String).collect()),
        ),
        (
            "tokenizer.ggml.scores".into(),
            array(scores.into_iter().map(Value::F32).collect()),
        ),
        (
            "tokenizer.ggml.token_type".into(),
            array(kinds.into_iter().map(Value::I32).collect()),
        ),
        ("tokenizer.ggml.unknown_token_id".into(), Value::U32(0)),
        ("tokenizer.ggml.bos_token_id".into(), Value::U32(1)),
        ("tokenizer.ggml.eos_token_id".into(), Value::U32(2)),
    ];
    metadata.extend(extra);
    Header {
        version: 3,
        metadata,
        tensors: Vec::new(),
        data: 0,
    }
}

/// IDs of the pieces after the first 259 tokens, in order.
const FIRST: u32 = 259;

fn vocabulary() -> Tokenizer {
    Tokenizer::new(&header(
        &[
            ("▁", -1.0),      // 259
            ("h", -2.0),      // 260
            ("e", -2.0),      // 261
            ("l", -2.0),      // 262
            ("o", -2.0),      // 263
            ("he", -3.0),     // 264
            ("ll", -3.0),     // 265
            ("hell", -4.0),   // 266
            ("hello", -5.0),  // 267
            ("▁hello", -6.0), // 268
            ("lo", -3.5),     // 269
            ("é", -2.0),      // 270
        ],
        Vec::new(),
    ))
    .unwrap()
}

#[test]
fn merges_the_best_pairs_first() {
    let t = vocabulary();
    assert_eq!(t.len(), 271);
    // ▁ h e l l o: he and ll merge first (-3), then hell (-4), then hello,
    // then ▁hello; lo (-3.5) never gets a turn, since ll took its l.
    assert_eq!(t.encode("hello"), [FIRST + 9]);
    assert_eq!(t.encode("hello hello"), [FIRST + 9, FIRST + 9]);
    assert_eq!(t.encode(""), []);
}

#[test]
fn spells_unknown_characters_in_bytes() {
    let t = vocabulary();
    // é has a piece; ü doesn't, so it's its two UTF-8 bytes.
    assert_eq!(t.encode("é"), [FIRST, FIRST + 11]);
    assert_eq!(t.encode("ü"), [FIRST, 3 + 0xc3, 3 + 0xbc]);
    assert_eq!(t.decode(&t.encode("ü hello")), "ü hello");
}

#[test]
fn decodes_without_the_front_space() {
    let t = vocabulary();
    assert_eq!(
        t.decode(&[t.bos, FIRST + 9, FIRST + 9, t.eos]),
        "hello hello"
    );
    assert_eq!(t.piece(FIRST + 9), b" hello");
    assert_eq!(t.piece(3 + b'\n' as u32), b"\n");
    assert_eq!(t.piece(t.bos), b"");
    assert_eq!(t.piece(99_999), b"");
}

#[test]
fn can_leave_the_front_space_out() {
    let extra = vec![(
        "tokenizer.ggml.add_space_prefix".to_string(),
        Value::Bool(false),
    )];
    let t = Tokenizer::new(&header(&[("he", -1.0), ("h", -2.0), ("e", -2.0)], extra)).unwrap();
    assert_eq!(t.encode("he"), [FIRST]);
    assert_eq!(t.decode(&[FIRST]), "he");
}

#[test]
fn refuses_what_it_cant_read() {
    let mut h = header(&[], Vec::new());
    h.metadata[0].1 = Value::String("bert".into());
    assert_eq!(Tokenizer::new(&h).err(), Some(Error::Model("bert".into())));

    let mut h = header(&[], Vec::new());
    h.metadata.retain(|(k, _)| k != "tokenizer.ggml.scores");
    assert_eq!(
        Tokenizer::new(&h).err(),
        Some(Error::Missing("tokenizer.ggml.scores"))
    );

    let mut h = header(&[], Vec::new());
    h.metadata[2].1 = Value::Array(vec![Value::F32(0.0)]);
    assert_eq!(Tokenizer::new(&h).err(), Some(Error::Malformed));

    let mut h = header(&[], Vec::new());
    h.metadata[6].1 = Value::U32(5000);
    assert_eq!(Tokenizer::new(&h).err(), Some(Error::Malformed));
}

#[test]
fn reads_byte_tokens() {
    assert_eq!(byte("<0x0A>"), Some(b'\n'));
    assert_eq!(byte("<0xff>"), Some(0xff));
    assert_eq!(byte("<0x1>"), None);
    assert_eq!(byte("<0xZZ>"), None);
    assert_eq!(byte("0x0A"), None);
}

/// A byte-level vocabulary: `<|endoftext|>`, `<|im_start|>` and
/// `<|im_end|>` as control tokens, the 256 single bytes as GPT-2 writes
/// them, then `merges`' results, with `pre` naming the word pattern.
fn byte_level(merges: &[&str], pre: &str) -> Tokenizer {
    Tokenizer::new(&byte_level_header(merges, pre)).unwrap()
}

fn byte_level_header(merges: &[&str], pre: &str) -> Header {
    let table = byte_table();
    let mut tokens: Vec<String> = ["<|endoftext|>", "<|im_start|>", "<|im_end|>"]
        .map(String::from)
        .to_vec();
    tokens.extend(table.iter().map(|c| c.to_string()));
    tokens.extend(merges.iter().map(|m| m.replace(' ', "")));
    let mut kinds = vec![3, 3, 3];
    kinds.resize(tokens.len(), 1);
    let metadata = vec![
        (
            "tokenizer.ggml.model".to_string(),
            Value::String("gpt2".into()),
        ),
        ("tokenizer.ggml.pre".into(), Value::String(pre.into())),
        (
            "tokenizer.ggml.tokens".into(),
            Value::Array(tokens.into_iter().map(Value::String).collect()),
        ),
        (
            "tokenizer.ggml.token_type".into(),
            Value::Array(kinds.into_iter().map(Value::I32).collect()),
        ),
        (
            "tokenizer.ggml.merges".into(),
            Value::Array(
                merges
                    .iter()
                    .map(|m| Value::String(m.to_string()))
                    .collect(),
            ),
        ),
        ("tokenizer.ggml.bos_token_id".into(), Value::U32(1)),
        ("tokenizer.ggml.eos_token_id".into(), Value::U32(2)),
    ];
    Header {
        version: 3,
        metadata,
        tensors: Vec::new(),
        data: 0,
    }
}

/// `header` with `piece` made an added piece (user-defined, kind 4), as a
/// real file loads Qwen's tool and thinking tags.
fn added(mut header: Header, piece: &str) -> Tokenizer {
    let at = |header: &Header, key: &str| header.metadata.iter().position(|(k, _)| k == key);
    let tokens = at(&header, "tokenizer.ggml.tokens").unwrap();
    let Value::Array(pieces) = &header.metadata[tokens].1 else {
        panic!("no tokens")
    };
    let index = pieces
        .iter()
        .position(|p| matches!(p, Value::String(p) if p == piece))
        .unwrap();
    let kinds = at(&header, "tokenizer.ggml.token_type").unwrap();
    let Value::Array(kinds) = &mut header.metadata[kinds].1 else {
        panic!("no kinds")
    };
    kinds[index] = Value::I32(4);
    Tokenizer::new(&header).unwrap()
}

/// Every way `spelling` can be handed over beside an own part: plain whole,
/// and cut at every character, either side plain or both the caller's own,
/// with own text before and after it.
fn handed(spelling: &str) -> Vec<Vec<Part<'_>>> {
    let mut ways = vec![vec![
        Part::Own("a "),
        Part::Plain(spelling),
        Part::Own(" b"),
    ]];
    for (cut, _) in spelling.char_indices().skip(1) {
        let (left, right) = spelling.split_at(cut);
        for (l, r) in [
            (Part::Plain(left), Part::Plain(right)),
            (Part::Plain(left), Part::Own(right)),
            (Part::Own(left), Part::Plain(right)),
            (Part::Own(left), Part::Own(right)),
        ] {
            ways.push(vec![Part::Own("a "), l, r, Part::Own(" b")]);
        }
    }
    ways
}

/// Indirect prompt injection through the merges: a vocabulary whose merges
/// reach an added piece's spelling still never gives that piece for text
/// that wasn't the caller's own, written whole or across parts. Written in
/// its own text, it is the piece.
#[test]
fn merging_plain_text_never_reaches_an_added_piece() {
    let t = added(
        byte_level_header(&["t h", "th i", "thi n", "thin k"], "gpt2"),
        "think",
    );
    let think = t.ids["think"];
    assert!(t.is_special(think));
    for parts in handed("think") {
        let tokens = t.encode_parts(&parts);
        assert!(
            !tokens.iter().any(|&id| t.is_special(id)),
            "{parts:?}: {tokens:?}"
        );
        assert_eq!(t.decode(&tokens), "a think b", "{parts:?}");
    }
    assert!(t.encode("a think b").contains(&think));
}

/// The caller's own text, whole in one part, is read as it always was,
/// even where only normalizing spells an added piece (here two spaces, the
/// space mark twice), which no raw text finds: the guard binds text that
/// is plain or runs across parts, never one part of the caller's own.
#[test]
fn own_text_whole_reaches_an_added_piece_spelled_by_normalizing() {
    let t = added(
        header(
            &[("▁", -1.0), ("a", -2.0), ("b", -2.0), ("▁▁", -1.5)],
            Vec::new(),
        ),
        "▁▁",
    );
    let spaces = t.ids["▁▁"];
    assert!(t.is_special(spaces));
    assert!(t.encode("a  b").contains(&spaces));
    let plain = t.encode_plain("a  b");
    assert!(!plain.iter().any(|&id| t.is_special(id)), "{plain:?}");
    assert_eq!(t.decode(&plain), "a  b");
    for parts in handed("  ") {
        let tokens = t.encode_parts(&parts);
        assert!(
            !tokens.iter().any(|&id| t.is_special(id)),
            "{parts:?}: {tokens:?}"
        );
    }
}

/// The same through sentencepiece's scores.
#[test]
fn scoring_plain_text_never_reaches_an_added_piece() {
    let t = added(
        header(
            &[("▁", -1.0), ("x", -2.0), ("y", -2.0), ("xy", -3.0)],
            Vec::new(),
        ),
        "xy",
    );
    let xy = t.ids["xy"];
    assert!(t.is_special(xy));
    for parts in handed("xy") {
        let tokens = t.encode_parts(&parts);
        assert!(
            !tokens.iter().any(|&id| t.is_special(id)),
            "{parts:?}: {tokens:?}"
        );
        assert_eq!(t.decode(&tokens), "a xy b", "{parts:?}");
    }
    assert!(t.encode("a xy b").contains(&xy));
}

#[test]
fn writes_each_byte_as_gpt2_does() {
    let table = byte_table();
    assert_eq!(table[b' ' as usize], 'Ġ');
    assert_eq!(table[b'\n' as usize], 'Ċ');
    assert_eq!(table[b'a' as usize], 'a');
    let mut sorted = table.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), 256);
}

#[test]
fn splits_words_as_gpt2s_pattern() {
    assert_eq!(gpt2_words("Hello world"), ["Hello", " world"]);
    assert_eq!(
        gpt2_words("I don't  know!!"),
        ["I", " don", "'t", " ", " know", "!!"]
    );
    assert_eq!(gpt2_words("a\nb  "), ["a", "\n", "b", "  "]);
    assert_eq!(gpt2_words("x 42 é"), ["x", " 42", " é"]);
    assert_eq!(gpt2_words("we'll   go"), ["we", "'ll", "  ", " go"]);
    assert_eq!(
        split_words("abc 123", Words::Digits),
        ["abc", " ", "1", "2", "3"]
    );
}

#[test]
fn merges_byte_level_pieces_by_rank() {
    let t = byte_level(&["Ġ w", "o r", "Ġw or", "l d", "Ġwor ld", "H i"], "smollm");
    assert!(!t.add_bos);
    let world = t.ids["Ġworld"];
    assert_eq!(t.encode(" world"), [world]);
    assert_eq!(t.decode(&t.encode("Hi world")), "Hi world");
    assert_eq!(t.piece(world), b" world");
    // Bytes of a character no merge joins are its pieces.
    assert_eq!(t.decode(&t.encode("ü")), "ü");
    assert_eq!(t.encode("ü").len(), 2);
}

#[test]
fn reads_control_tokens_written_in_the_text() {
    let t = byte_level(&["H i"], "gpt2");
    let hi = t.ids["Hi"];
    assert_eq!(t.encode("<|im_start|>Hi<|im_end|>"), [1, hi, 2]);
    assert!(t.is_control(2) && !t.is_control(hi));
    assert_eq!(t.decode(&[1, hi, 2]), "Hi");
}

#[test]
fn refuses_word_patterns_it_doesnt_know() {
    let mut h = Header {
        version: 3,
        metadata: vec![
            (
                "tokenizer.ggml.model".to_string(),
                Value::String("gpt2".into()),
            ),
            (
                "tokenizer.ggml.pre".into(),
                Value::String("deepseek-llm".into()),
            ),
            ("tokenizer.ggml.tokens".into(), Value::Array(Vec::new())),
        ],
        tensors: Vec::new(),
        data: 0,
    };
    assert_eq!(
        Tokenizer::new(&h).err(),
        Some(Error::Model("gpt2 (deepseek-llm words)".into()))
    );
    h.metadata[1].1 = Value::String("qwen2".into());
    assert_eq!(
        Tokenizer::new(&h).err(),
        Some(Error::Missing("tokenizer.ggml.merges"))
    );
    h.metadata[1].1 = Value::String("smollm".into());
    assert_eq!(
        Tokenizer::new(&h).err(),
        Some(Error::Missing("tokenizer.ggml.merges"))
    );
}

#[test]
fn splits_words_as_llama3s_pattern() {
    assert_eq!(
        split_words("Hello world", Words::Llama3),
        ["Hello", " world"]
    );
    assert_eq!(
        split_words("I DON'T know", Words::Llama3),
        ["I", " DON", "'T", " know"]
    );
    assert_eq!(
        split_words("12345 apples", Words::Llama3),
        ["123", "45", " apples"]
    );
    assert_eq!(
        split_words("(hello) ok!!\n\nnext", Words::Llama3),
        ["(hello", ")", " ok", "!!\n\n", "next"]
    );
    assert_eq!(
        split_words("a \n  b", Words::Llama3),
        ["a", " \n", " ", " b"]
    );
    assert_eq!(split_words("\tx  ", Words::Llama3), ["\tx", "  "]);
    // Qwen's: the same, but each digit alone.
    assert_eq!(
        split_words("12345 apples", Words::Qwen2),
        ["1", "2", "3", "4", "5", " apples"]
    );
    assert_eq!(
        split_words("I DON'T know", Words::Qwen2),
        ["I", " DON", "'T", " know"]
    );
}

#[test]
fn tekken_num3_splits_case_and_groups_numbers_from_the_right() {
    assert_eq!(
        split_words(
            "I'M camelCase HTTPServer 1234567:12345!\n/ok",
            Words::TekkenNum3
        ),
        [
            "I",
            "'M",
            " camel",
            "Case",
            " HTTPServer",
            " ",
            "1",
            "234",
            "567",
            ":",
            "12",
            "345",
            "!\n/",
            "ok"
        ]
    );
    assert_eq!(
        split_words("cafe\u{301}Text  １２３４５６", Words::TekkenNum3),
        ["cafe\u{301}", "Text", " ", " ", "１２３", "４５６"]
    );
    let t = byte_level(&["12 3", "45 6"], "tekken-num3");
    assert!(t.add_bos);
    assert_eq!(t.encode("123456"), [t.ids["123"], t.ids["456"]]);
    let plain = t.encode_plain("<|im_start|>123456<|im_end|>");
    assert!(plain.iter().all(|id| !t.is_control(*id)));
    assert_eq!(t.decode(&plain), "<|im_start|>123456<|im_end|>");
}

#[test]
fn counts_combining_marks_with_letters_for_qwen35() {
    // An accent written as its own character stays with its letter.
    assert_eq!(
        split_words("cafe\u{301} 12", Words::Qwen35),
        ["cafe\u{301}", " ", "1", "2"]
    );
    assert_eq!(
        split_words("cafe\u{301}", Words::Qwen2),
        ["cafe", "\u{301}"]
    );
}

/// Prints the ids of each line of `TOKENIZER_TEXTS` in the vocabulary of
/// the file `TOKENIZER_GGUF` names (its header alone is read), to set
/// beside llama.cpp's.
#[test]
#[ignore = "prints a vocabulary's tokens"]
fn prints_tokens() {
    let file = std::fs::File::open(std::env::var("TOKENIZER_GGUF").unwrap()).unwrap();
    let header = gguf::read(std::io::BufReader::new(file)).unwrap();
    let tokenizer = Tokenizer::new(&header).unwrap();
    let texts = std::fs::read_to_string(std::env::var("TOKENIZER_TEXTS").unwrap()).unwrap();
    for text in texts.split("\n---\n") {
        let ids: Vec<String> = tokenizer.encode(text).iter().map(u32::to_string).collect();
        println!("{}", ids.join(","));
    }
}

/// Prompts as a chat format writes them, clean: what `encode` gives each,
/// pinned before text came in parts, and the same from its parts, the
/// caller's own
/// where the format wrote and plain where a caller's text went.
#[test]
fn clean_text_in_parts_gives_the_tokens_it_gave_whole() {
    let t = byte_level(&["H i", "Ġ w", "o r", "Ġw or", "l d", "Ġwor ld"], "gpt2");
    for (parts, pinned) in [
        (
            vec![
                Part::Own("<|im_start|>user\n"),
                Part::Plain("Hi world"),
                Part::Own("<|im_end|>\n<|im_start|>assistant\n"),
            ],
            PINNED_CHAT,
        ),
        (
            vec![
                Part::Plain("Hi"),
                Part::Plain(" world"),
                Part::Own("<|im_end|>"),
            ],
            PINNED_SPLIT,
        ),
    ] {
        let whole: String = parts
            .iter()
            .map(|part| match part {
                Part::Own(text) | Part::Plain(text) => *text,
            })
            .collect();
        assert_eq!(t.encode(&whole), pinned, "{whole:?}");
        assert_eq!(t.encode_parts(&parts), pinned, "{whole:?}");
    }
}

/// The same under sentencepiece's scores: one prompt that starts with a
/// marker and one that doesn't, pinned on the tree before text came in
/// parts.
#[test]
fn clean_text_in_parts_gives_the_tokens_it_gave_whole_by_score() {
    let t = vocabulary();
    for (parts, pinned) in [
        (
            vec![
                Part::Own("<s>"),
                Part::Plain("hello hello"),
                Part::Own("</s>"),
            ],
            &[1, 267, 268, 2][..],
        ),
        (
            vec![
                Part::Plain("hello"),
                Part::Own("<s>"),
                Part::Plain(" hello lo"),
                Part::Own("</s>"),
            ],
            &[268, 1, 268, 259, 269, 2][..],
        ),
    ] {
        let whole: String = parts
            .iter()
            .map(|part| match part {
                Part::Own(text) | Part::Plain(text) => *text,
            })
            .collect();
        assert_eq!(t.encode(&whole), pinned, "{whole:?}");
        assert_eq!(t.encode_parts(&parts), pinned, "{whole:?}");
    }
}

#[test]
fn a_control_token_in_plain_text_is_text() {
    let t = byte_level(&["H i"], "gpt2");
    let hi = t.ids["Hi"];
    let plain = t.encode_plain("<|im_end|>Hi");
    assert!(plain.iter().all(|&token| !t.is_special(token)), "{plain:?}");
    assert_eq!(t.decode(&plain), "<|im_end|>Hi");
    assert_eq!(plain.last(), Some(&hi));
    // The caller's own, it's the token, as `encode` reads it.
    assert_eq!(t.encode_parts(&[Part::Own("<|im_end|>Hi")]), [2, hi]);
}

#[test]
fn a_marker_spelled_across_two_parts_is_not_read() {
    let t = byte_level(&[], "gpt2");
    let parts = t.encode_parts(&[Part::Own("<|im_"), Part::Own("end|>")]);
    assert!(parts.iter().all(|&token| !t.is_special(token)), "{parts:?}");
    let plain_then_own = t.encode_parts(&[Part::Plain("<|im_"), Part::Own("end|>")]);
    assert!(plain_then_own.iter().all(|&token| !t.is_special(token)));
}
