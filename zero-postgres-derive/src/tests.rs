use syn::{DeriveInput, parse_quote};

use super::{LabelCase, expand_pg_enum};

const ALL_CASES: [(&str, LabelCase); 8] = [
    ("lowercase", LabelCase::Lower),
    ("UPPERCASE", LabelCase::Upper),
    ("PascalCase", LabelCase::Pascal),
    ("camelCase", LabelCase::Camel),
    ("snake_case", LabelCase::Snake),
    ("SCREAMING_SNAKE_CASE", LabelCase::ScreamingSnake),
    ("kebab-case", LabelCase::Kebab),
    ("SCREAMING-KEBAB-CASE", LabelCase::ScreamingKebab),
];

fn labels_in_every_case(pascal_case: &str) -> [String; 8] {
    ALL_CASES.map(|(_, case)| case.apply(pascal_case))
}

fn error_of(input: DeriveInput) -> String {
    match expand_pg_enum(&input) {
        Ok(expanded) => format!("expanded to {expanded}"),
        Err(error) => error.to_string(),
    }
}

fn expanded(input: DeriveInput) -> String {
    match expand_pg_enum(&input) {
        Ok(expanded) => expanded.to_string(),
        Err(error) => format!("error: {error}"),
    }
}

#[test]
fn label_case_of_several_words() {
    assert_eq!(
        labels_in_every_case("InProgress"),
        [
            "inprogress",
            "INPROGRESS",
            "InProgress",
            "inProgress",
            "in_progress",
            "IN_PROGRESS",
            "in-progress",
            "IN-PROGRESS",
        ]
    );
}

#[test]
fn label_case_of_one_letter_and_nothing() {
    assert_eq!(
        labels_in_every_case("A"),
        ["a", "A", "A", "a", "a", "A", "a", "A"]
    );
    assert_eq!(
        labels_in_every_case("a"),
        ["a", "A", "a", "a", "a", "A", "a", "A"]
    );
    assert_eq!(labels_in_every_case(""), ["", "", "", "", "", "", "", ""]);
}

#[test]
fn label_case_splits_before_every_uppercase_letter() {
    assert_eq!(
        labels_in_every_case("HTTPServer"),
        [
            "httpserver",
            "HTTPSERVER",
            "HTTPServer",
            "hTTPServer",
            "h_t_t_p_server",
            "H_T_T_P_SERVER",
            "h-t-t-p-server",
            "H-T-T-P-SERVER",
        ]
    );
    assert_eq!(LabelCase::Snake.apply("AB"), "a_b");
    assert_eq!(LabelCase::Snake.apply("IOError"), "i_o_error");
}

#[test]
fn label_case_keeps_digits_and_underscores() {
    assert_eq!(
        labels_in_every_case("V2Final10"),
        [
            "v2final10",
            "V2FINAL10",
            "V2Final10",
            "v2Final10",
            "v2_final10",
            "V2_FINAL10",
            "v2-final10",
            "V2-FINAL10",
        ]
    );
    assert_eq!(LabelCase::Snake.apply("already_snake"), "already_snake");
    assert_eq!(LabelCase::Kebab.apply("already_snake"), "already_snake");
    assert_eq!(LabelCase::Snake.apply("Two_Words"), "two__words");
    assert_eq!(LabelCase::Camel.apply("_Leading"), "_Leading");
    assert_eq!(LabelCase::Snake.apply("_Leading"), "__leading");
}

#[test]
fn label_case_parses_only_the_exact_spelling() {
    for (spelling, case) in ALL_CASES {
        let parsed = LabelCase::parse(&parse_quote!(#spelling)).map(|parsed| parsed as u8);
        assert_eq!(parsed.ok(), Some(case as u8), "{spelling}");
    }
    for spelling in [
        "",
        "snake",
        "Snake_Case",
        "snake-case",
        "SNAKE_CASE",
        "lowerCase",
        "lower",
        "uppercase",
        "pascalcase",
        "CamelCase",
        "kebab_case",
        "SCREAMING_KEBAB_CASE",
        " snake_case",
        "snake_case ",
    ] {
        let Err(error) = LabelCase::parse(&parse_quote!(#spelling)) else {
            unreachable!("{spelling:?} is accepted");
        };
        assert!(error.to_string().starts_with("unknown case"), "{error}");
    }
}

#[test]
fn rejects_items_that_are_not_enums() {
    assert_eq!(
        error_of(parse_quote! {
            struct Mood {
                label: String,
            }
        }),
        "PgEnum only supports enums"
    );
    assert_eq!(
        error_of(parse_quote! {
            struct Mood;
        }),
        "PgEnum only supports enums"
    );
    assert_eq!(
        error_of(parse_quote! {
            union Mood {
                sad: u8,
                happy: u8,
            }
        }),
        "PgEnum only supports enums"
    );
}

#[test]
fn rejects_an_enum_without_variants() {
    assert_eq!(
        error_of(parse_quote! {
            enum Mood {}
        }),
        "PgEnum requires at least one variant"
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(name = "mood", strict = false)]
            enum Mood {}
        }),
        "PgEnum requires at least one variant"
    );
}

#[test]
fn rejects_generic_enums() {
    for input in [
        parse_quote! {
            enum Mood<T> {
                Sad,
                Other(T),
            }
        },
        parse_quote! {
            enum Mood<'a> {
                Sad,
                Other(&'a str),
            }
        },
        parse_quote! {
            enum Mood<const N: usize> {
                Sad,
            }
        },
    ] {
        assert_eq!(error_of(input), "PgEnum does not support generic enums");
    }
}

#[test]
fn rejects_variants_with_fields() {
    for input in [
        parse_quote! {
            enum Mood {
                Sad,
                Other(String),
            }
        },
        parse_quote! {
            enum Mood {
                Other { label: String },
                Sad,
            }
        },
        parse_quote! {
            enum Mood {
                Sad(),
            }
        },
        parse_quote! {
            enum Mood {
                Sad {},
            }
        },
    ] {
        assert_eq!(error_of(input), "PgEnum only supports unit variants");
    }
}

#[test]
fn rejects_variants_with_the_same_label() {
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(case = "lowercase")]
            enum Mood {
                Sad,
                SAD,
            }
        }),
        "duplicate enum label \"sad\""
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(case = "UPPERCASE")]
            enum Mood {
                Happy,
                Sad,
                happy,
            }
        }),
        "duplicate enum label \"HAPPY\""
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(case = "snake_case")]
            enum Mood {
                AB,
                a_b,
            }
        }),
        "duplicate enum label \"a_b\""
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(case = "camelCase")]
            enum Mood {
                Sad,
                sad,
            }
        }),
        "duplicate enum label \"sad\""
    );
}

#[test]
fn accepts_variants_that_differ_only_by_case_without_a_case() {
    for input in [
        parse_quote! {
            enum Mood {
                Sad,
                SAD,
                sad,
            }
        },
        parse_quote! {
            #[pg_enum(case = "PascalCase")]
            enum Mood {
                Sad,
                SAD,
                sad,
            }
        },
        parse_quote! {
            #[pg_enum(case = "kebab-case")]
            enum Mood {
                AB,
                Ab,
            }
        },
    ] {
        let expanded = expanded(input);
        assert!(!expanded.starts_with("error"), "{expanded}");
    }
}

#[test]
fn rejects_unknown_attribute_keys() {
    for input in [
        parse_quote! {
            #[pg_enum(rename = "mood")]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(name = "mood", rename_all = "snake_case")]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(Name = "mood")]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(name = "mood")]
            #[pg_enum(schema = "public")]
            enum Mood {
                Sad,
            }
        },
    ] {
        assert_eq!(
            error_of(input),
            "unknown pg_enum attribute; expected `name`, `case` or `strict`"
        );
    }
}

#[test]
fn rejects_a_key_given_twice() {
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(name = "mood", name = "mood")]
            enum Mood {
                Sad,
            }
        }),
        "duplicate `name`"
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(name = "mood")]
            #[pg_enum(case = "lowercase")]
            #[pg_enum(name = "feeling")]
            enum Mood {
                Sad,
            }
        }),
        "duplicate `name`"
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(case = "lowercase", name = "mood", case = "lowercase")]
            enum Mood {
                Sad,
            }
        }),
        "duplicate `case`"
    );
    assert_eq!(
        error_of(parse_quote! {
            #[pg_enum(strict = true)]
            #[pg_enum(strict = false)]
            enum Mood {
                Sad,
            }
        }),
        "duplicate `strict`"
    );
}

#[test]
fn rejects_values_of_the_wrong_kind() {
    for input in [
        parse_quote! {
            #[pg_enum(name = mood)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(name = 1)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(name)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(case = snake_case)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(case)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(strict = "false")]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(strict = 0)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(strict)]
            enum Mood {
                Sad,
            }
        },
        parse_quote! {
            #[pg_enum(name("mood"))]
            enum Mood {
                Sad,
            }
        },
    ] {
        let error = error_of(input);
        assert!(!error.starts_with("expanded to"), "{error}");
    }
    assert!(
        error_of(parse_quote! {
            #[pg_enum(case = "Title Case")]
            enum Mood {
                Sad,
            }
        })
        .starts_with("unknown case")
    );
}

#[test]
fn ignores_attributes_of_other_macros() {
    let expanded = expanded(parse_quote! {
        #[derive(Debug, Clone)]
        #[repr(u8)]
        #[serde(rename_all = "snake_case", name = "ignored")]
        #[doc = "pg_enum(name = 1)"]
        #[pg_enum(name = "mood")]
        enum Mood {
            #[default]
            Sad = 1,
            #[serde(rename = "glad")]
            Happy = 2,
        }
    });
    assert!(expanded.contains("\"mood\""), "{expanded}");
    assert!(expanded.contains("b\"Sad\""), "{expanded}");
    assert!(expanded.contains("b\"Happy\""), "{expanded}");
    assert!(!expanded.contains("glad"), "{expanded}");
    assert!(!expanded.contains("ignored"), "{expanded}");
}

#[test]
fn name_is_used_as_written_and_inferred_in_snake_case() {
    let explicit = expanded(parse_quote! {
        #[pg_enum(name = "My Mood", case = "UPPERCASE")]
        enum Mood {
            Sad,
        }
    });
    assert!(explicit.contains("\"My Mood\""), "{explicit}");
    assert!(explicit.contains("b\"SAD\""), "{explicit}");

    let inferred = expanded(parse_quote! {
        #[pg_enum(case = "UPPERCASE")]
        enum HTTPStatus {
            NotFound,
        }
    });
    assert!(inferred.contains("\"h_t_t_p_status\""), "{inferred}");
    assert!(inferred.contains("b\"NOTFOUND\""), "{inferred}");

    let raw = expanded(parse_quote! {
        enum r#Type {
            r#Final,
        }
    });
    assert!(raw.contains("\"type\""), "{raw}");
    assert!(raw.contains("b\"Final\""), "{raw}");
    assert!(!raw.contains("\"r#"), "{raw}");
}

#[test]
fn strict_false_alone_omits_the_registry_name_check() {
    let default = expanded(parse_quote! {
        #[pg_enum(name = "mood")]
        enum Mood {
            Sad,
        }
    });
    let strict = expanded(parse_quote! {
        #[pg_enum(name = "mood", strict = true)]
        enum Mood {
            Sad,
        }
    });
    let non_strict = expanded(parse_quote! {
        #[pg_enum(name = "mood")]
        #[pg_enum(strict = false)]
        enum Mood {
            Sad,
        }
    });
    assert_eq!(default, strict);
    assert_eq!(default.matches("is_named").count(), 2);
    assert_eq!(non_strict.matches("is_named").count(), 0);
    assert_eq!(non_strict.matches("oid_by_name").count(), 1);
}

#[test]
fn encoded_label_carries_its_byte_length() {
    let long_label = "L".repeat(300);
    let variant = syn::Ident::new(&long_label, proc_macro2::Span::call_site());
    let expanded = expanded(parse_quote! {
        enum Mood {
            #variant,
            Ok,
        }
    });
    assert!(
        expanded.contains(&format!("b\"\\0\\0\\x01,{long_label}\"")),
        "{expanded}"
    );
    assert!(expanded.contains("b\"\\0\\0\\0\\x02Ok\""), "{expanded}");
}
